//! Where the one agent at work takes the big picture, and when it stays the person's.

use cecil_agent::change_pictures::changed_moments;
use cecil_agent::timeline_edit::layer_time_span;
use cecil_schema::{Document, LayerType};
use serde::{Deserialize, Serialize};

use crate::state::AppState;

/// The moment an agent looks at: the scene as it named it, and the second in it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LookedAt {
    pub scene: Option<String>,
    pub time_secs: f64,
}

/// Where the big picture goes.
#[derive(Clone, Debug, PartialEq)]
pub struct FollowMove {
    pub scene_index: usize,
    pub time_secs: f64,
    /// The layer a save changed.
    pub layer_id: Option<String>,
    /// The scene's place in the version before, when the change can be seen there.
    pub was: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Follows,
    /// It is the person's: what the agent does now is passed over.
    Stays,
    /// The person answers or writes about what they see. The move comes after that.
    Waits,
}

fn stage(state: &AppState, writes: bool) -> Stage {
    let points = state.pointed_spot.is_some()
        || state.pointed_range.is_some()
        || !state.pointed_items.is_empty();
    if writes || points || state.question_waits() || !state.stage_shows_video() {
        return Stage::Waits;
    }
    // With several agents at work the video stands still: nobody could follow them all.
    let several = state.crew.iter().filter(|agent| agent.working).count() > 1;
    if !state.follow_agent || state.playing || state.own_look || several {
        Stage::Stays
    } else {
        Stage::Follows
    }
}

/// The move for what the agent did since the last one: a save, else a look. `before` is the
/// version shown until now; `writes` says that a message is being written.
pub fn follow_move(
    state: &mut AppState,
    before: Option<&Document>,
    doc: &Document,
    writes: bool,
) -> Option<FollowMove> {
    let stage = stage(state, writes);
    if stage == Stage::Waits {
        return None;
    }
    let looks_at = (state.crew.iter())
        .find(|agent| agent.working)
        .and_then(|agent| agent.looks_at.clone());
    let looked = looks_at.is_some() && looks_at != state.followed_look;
    state.followed_look.clone_from(&looks_at);
    let video = &mut state.video;
    let newest = (video.activity_turns.iter())
        .find(|turn| turn.can_revert && !turn.changed_layer_ids.is_empty())
        .filter(|turn| turn.after_rev > video.followed_rev);
    if let Some(turn) = newest {
        video.followed_rev = turn.after_rev;
        if stage == Stage::Follows {
            return saved_move(&turn.changed_layer_ids, before, doc);
        }
    }
    let look = looks_at.filter(|_| looked && stage == Stage::Follows)?;
    looked_move(&look, doc)
}

/// The moment a save changed, else the middle of what it made.
fn saved_move(changed: &[String], before: Option<&Document>, doc: &Document) -> Option<FollowMove> {
    let seen = before.filter(|before| before.id == doc.id);
    let seen = seen.and_then(|before| changed_moments(before, doc).into_iter().next());
    if let Some((was, moment)) = seen {
        let scene = doc.scenes.get(moment.scene_index)?;
        let on_screen = |id: &&String| {
            let layer = scene.layers.iter().find(|layer| layer.id == **id);
            layer.is_some_and(|layer| {
                let (start, end) = layer_time_span(layer, scene.duration);
                (start..=end).contains(&moment.time_secs)
            })
        };
        return Some(FollowMove {
            scene_index: moment.scene_index,
            time_secs: moment.time_secs,
            layer_id: changed.iter().rev().find(on_screen).cloned(),
            was: Some(was),
        });
    }
    changed.iter().rev().find_map(|id| {
        doc.scenes.iter().enumerate().find_map(|(at, scene)| {
            let layer = (scene.layers.iter())
                .find(|layer| &layer.id == id && layer.layer_type != LayerType::Audio)?;
            let (start, end) = layer_time_span(layer, scene.duration);
            Some(FollowMove {
                scene_index: at,
                time_secs: ((start + end) / 2.0).clamp(0.0, scene.duration.max(0.0)),
                layer_id: Some(id.clone()),
                was: None,
            })
        })
    })
}

/// `None` when the agent named no scene and there are several: a guess would show the wrong one.
fn looked_move(look: &LookedAt, doc: &Document) -> Option<FollowMove> {
    let scene_index = match &look.scene {
        Some(name) => doc.scenes.iter().enumerate().position(|(at, scene)| {
            let code = format!("s{}", at + 1);
            scene.id == *name
                || [&code, scene.name.trim()]
                    .iter()
                    .any(|n| n.eq_ignore_ascii_case(name))
        })?,
        None => (doc.scenes.len() == 1).then_some(0)?,
    };
    let length = doc.scenes[scene_index].duration;
    Some(FollowMove {
        scene_index,
        time_secs: look.time_secs.clamp(0.0, length.max(0.0)),
        layer_id: None,
        was: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{ActivityTurn, CrewMember};

    fn turn(after_rev: u64) -> ActivityTurn {
        ActivityTurn {
            id: format!("T{after_rev}"),
            number: 1,
            summary: String::new(),
            state: Default::default(),
            by_person: false,
            at_ms: None,
            can_undo: false,
            calls: Vec::new(),
            can_revert: true,
            changed_layer_ids: vec!["l-title".into()],
            after_rev,
            looked: Vec::new(),
        }
    }

    fn agent(looks_at: Option<(Option<&str>, f64)>) -> CrewMember {
        CrewMember {
            working: true,
            looks_at: looks_at.map(|(scene, time_secs)| LookedAt {
                scene: scene.map(str::to_string),
                time_secs,
            }),
            ..Default::default()
        }
    }

    /// Two scenes of 6 s; the second has a title from 2 to 6 s.
    fn film() -> Document {
        let mut doc = cecil_schema::create_document();
        let scene = |id: &str| {
            let mut scene = cecil_schema::create_scene_with_id(id);
            scene.duration = 6.0;
            scene
        };
        let mut second = scene("s-b");
        let mut title = cecil_schema::create_layer_with_id(LayerType::Text, "l-title");
        (title.text, title.media_start) = ("Paper".into(), 2.0);
        second.layers.push(title);
        doc.scenes = vec![scene("s-a"), second];
        doc
    }

    fn state() -> AppState {
        let mut state = AppState::demo_populated();
        state.stage_mode = crate::state::StageMode::Live;
        (state.decision, state.needs_items) = (None, Vec::new());
        state.playing = false;
        state.follow_agent = true;
        (state.crew, state.activity_turns) = (vec![agent(None)], vec![turn(5)]);
        state.followed_rev = 5;
        state
    }

    #[test]
    fn the_picture_goes_to_what_the_agent_changed_and_looks_at() {
        let (mut state, before) = (state(), film());
        let mut doc = before.clone();
        doc.scenes[1].layers[0].text = "Boats".into();
        // The same turn changed another word before, which is gone by then.
        let mut early = cecil_schema::create_layer_with_id(LayerType::Text, "l-early");
        early.media_duration = 1.0;
        doc.scenes[1].layers.push(early.clone());
        let mut before = before;
        before.scenes[1].layers.push(early);
        state.activity_turns = vec![turn(6)];
        state.activity_turns[0]
            .changed_layer_ids
            .push("l-early".into());
        let moved = follow_move(&mut state, Some(&before), &doc, false).expect("a save");
        assert_eq!((moved.scene_index, moved.was), (1, Some(1)));
        assert!(moved.time_secs > 2.0, "not the first frame of the title");
        assert_eq!(moved.layer_id.as_deref(), Some("l-title"));
        assert_eq!(
            follow_move(&mut state, Some(&doc), &doc, false),
            None,
            "once"
        );

        for (scene, place) in [("s2", Some(1)), ("s-a", Some(0)), ("gone", None)] {
            state.crew = vec![agent(Some((Some(scene), 1.5)))];
            let moved = follow_move(&mut state, Some(&doc), &doc, false);
            assert_eq!(
                moved.map(|m| (m.scene_index, m.time_secs)),
                place.map(|at| (at, 1.5))
            );
            assert_eq!(
                follow_move(&mut state, Some(&doc), &doc, false),
                None,
                "once"
            );
        }
        state.crew = vec![agent(Some((None, 1.5)))];
        assert_eq!(
            follow_move(&mut state, None, &doc, false),
            None,
            "which scene?"
        );
    }

    #[test]
    fn the_picture_stays_with_the_person() {
        let doc = film();
        let looks = || agent(Some((Some("s1"), 1.0)));
        let stays: [fn(&mut AppState); 4] = [
            |state| state.playing = true,
            |state| state.own_look = true,
            |state| state.follow_agent = false,
            |state| state.crew.push(agent(None)),
        ];
        for take in stays {
            let mut state = state();
            state.crew = vec![looks()];
            state.activity_turns = vec![turn(6)];
            take(&mut state);
            assert_eq!(follow_move(&mut state, None, &doc, false), None);
            assert_eq!(state.followed_rev, 6, "an old change never takes it later");
        }
        // While they write, the move waits.
        let mut state = state();
        state.activity_turns = vec![turn(6)];
        assert_eq!(follow_move(&mut state, None, &doc, true), None);
        assert!(follow_move(&mut state, None, &doc, false).is_some());
    }
}
