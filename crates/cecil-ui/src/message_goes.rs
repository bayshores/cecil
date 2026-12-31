//! Who a message goes to: the helper at work on the part it is about, else the agent that leads.

use crate::state::{AppState, PointedTimelineItem, WorkPlace};

/// A look at one moment is about this many seconds around it.
const AROUND: f64 = 0.5;

/// A part of the video: its scene, first and last second.
pub(crate) type Part = (String, f64, f64);

/// The part in the shown scene that a spot, a stretch or picked clips are about. The moment under
/// the playhead alone says nothing: every message has one.
pub(crate) fn part_of(
    state: &AppState,
    spot: bool,
    range: Option<(f64, f64)>,
    items: &[PointedTimelineItem],
) -> Option<Part> {
    let scene = state.scenes.get(state.active_scene_index)?.id.clone();
    if let Some((from, to)) = range {
        return Some((scene, from, to));
    }
    if spot {
        return Some((scene, state.playhead_secs, state.playhead_secs));
    }
    if let Some(shot) = items.iter().find(|item| item.is_shot) {
        let shot = state.storyboard.iter().find(|one| one.id == shot.id)?;
        return Some((shot.id.clone(), 0.0, shot.duration_secs));
    }
    let layers = (state.layers.iter()).filter(|l| items.iter().any(|item| item.id == l.id));
    layers.fold(None, |part: Option<Part>, layer| {
        let (from, to) = (layer.start_secs, layer.end_secs);
        Some(match part {
            Some((scene, a, b)) => (scene, from.min(a), to.max(b)),
            None => (scene.clone(), from, to),
        })
    })
}

/// The helper at work on `part`; of several, the one whose own part fits it best.
pub(crate) fn helper_on(state: &AppState, part: &Part) -> Option<String> {
    let (scene, from, to) = part;
    let length = state.project.duration_secs;
    let covers = |place: &&WorkPlace| {
        let around = if place.start_secs == place.end_secs {
            AROUND
        } else {
            0.0
        };
        // Work on something that is there all the time is on no shot.
        let whole = state.scenes.len() < 2 && place.end_secs - place.start_secs >= length - 0.05;
        place.scene_id == *scene
            && !whole
            && place.start_secs - around <= *to
            && place.end_secs + around >= *from
    };
    let off = |place: &WorkPlace| (place.start_secs - from).abs() + (place.end_secs - to).abs();
    (state.crew.iter())
        .filter(|agent| agent.helper && agent.working)
        .filter_map(|agent| Some((agent, agent.place.as_ref().filter(covers)?)))
        .min_by(|(_, a), (_, b)| off(a).total_cmp(&off(b)))
        .map(|(agent, _)| agent.id.clone())
}

#[cfg(test)]
mod tests {
    use cecil_agent::call_work::Tool;

    use super::*;
    use crate::state::{CrewMember, SceneSummary};

    #[test]
    fn a_message_about_a_shot_goes_to_its_helper_and_any_other_to_the_leader() {
        let agent = |id: &str, helper: bool, part: Option<(f64, f64)>| CrewMember {
            id: id.into(),
            helper,
            working: true,
            place: part.map(|(start_secs, end_secs)| WorkPlace {
                tool: Tool::Brush,
                scene_id: "s".into(),
                start_secs,
                end_secs,
            }),
            ..CrewMember::default()
        };
        let mut state = AppState {
            crew: vec![
                agent("leads", false, Some((0.0, 4.0))),
                agent("wide", true, Some((0.0, 8.0))),
                agent("title", true, Some((1.0, 3.0))),
                agent("looks", true, Some((9.0, 9.0))),
                agent("lost", true, None),
                agent("everywhere", true, Some((0.0, 12.0))),
            ],
            ..AppState::demo_populated()
        };
        state.scenes = vec![SceneSummary {
            id: "s".into(),
            name: String::new(),
            duration_secs: 12.0,
            empty: false,
        }];
        (state.active_scene_index, state.project.duration_secs) = (0, 12.0);
        let mut spot = |at: f64| {
            state.playhead_secs = at;
            helper_on(&state, &part_of(&state, true, None, &[])?)
        };
        assert_eq!(spot(2.0).as_deref(), Some("title"), "the closest fit");
        assert_eq!(spot(6.0).as_deref(), Some("wide"));
        assert_eq!(spot(9.4).as_deref(), Some("looks"));
        assert_eq!(spot(11.0), None, "nobody has a shot there");
        assert_eq!(part_of(&state, false, None, &[]), None);
        let stretch = part_of(&state, false, Some((1.2, 2.8)), &[]).expect("a part");
        assert_eq!(helper_on(&state, &stretch).as_deref(), Some("title"));
        state.crew.retain(|agent| agent.id != "title");
        state.crew[1].working = false;
        assert_eq!(helper_on(&state, &stretch), None, "it is done");
    }
}
