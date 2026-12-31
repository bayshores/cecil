//! The part of the open video an agent's last call works on, from the names in the call.

use std::collections::{HashMap, HashSet};

use cecil_agent::call_work::CallWork;
use cecil_agent::crew::LivePresence;
use cecil_agent::timeline_edit::layer_time_span;
use cecil_schema::{Document, Layer, Scene};
use cecil_store::AgentCodes;

use crate::state::WorkPlace;

/// Where each agent worked last, by agent.
#[derive(Default)]
pub(super) struct Places {
    project: String,
    known: HashMap<String, WorkPlace>,
}

impl Places {
    /// The places of the agents on `project`, by agent. One whose call names no part (a search in
    /// the library, a look at the whole video) stays where it was. One of `leaders` goes back to
    /// the message box instead: it looks after the others there.
    pub(super) fn follow<'a>(
        &mut self,
        agents: impl Iterator<Item = &'a LivePresence>,
        leaders: &HashSet<String>,
        project: &str,
        doc: &Document,
        codes: &AgentCodes,
    ) -> HashMap<String, WorkPlace> {
        if self.project != project {
            *self = Self {
                project: project.to_string(),
                known: HashMap::new(),
            };
        }
        self.known = agents
            .filter(|agent| agent.project_id.as_deref() == Some(project))
            .filter_map(|agent| {
                let work = agent.work.as_ref()?;
                let leads = leaders.contains(&agent.agent_id);
                let last = self.known.get(&agent.agent_id).filter(|_| !leads);
                let place = stays_or_goes(last, place_of(work, doc, codes), work.tool)?;
                Some((agent.agent_id.clone(), place))
            })
            .collect();
        self.known.clone()
    }
}

/// A look at one moment of the part it works on is still that part.
fn stays_or_goes(
    last: Option<&WorkPlace>,
    now: Option<WorkPlace>,
    tool: cecil_agent::call_work::Tool,
) -> Option<WorkPlace> {
    let stays = |last: &WorkPlace| {
        now.as_ref().is_none_or(|now| {
            now.scene_id == last.scene_id
                && now.start_secs == now.end_secs
                && now.start_secs >= last.start_secs
                && now.end_secs <= last.end_secs
        })
    };
    match last.filter(|last| stays(last)) {
        Some(last) => Some(WorkPlace {
            tool,
            ..last.clone()
        }),
        None => now,
    }
}

/// `None` when the call names nothing that is in the video: nobody guesses where that is.
fn place_of(work: &CallWork, doc: &Document, codes: &AgentCodes) -> Option<WorkPlace> {
    let is = |id: &str, name: &str, said: &str| {
        id == said
            || codes.by_id.get(id).is_some_and(|code| code == said)
            || (!name.trim().is_empty() && name.trim().eq_ignore_ascii_case(said.trim()))
    };
    let named = work.scene.as_deref();
    let scenes = || {
        (doc.scenes.iter())
            .filter(|scene| named.is_none_or(|said| is(&scene.id, &scene.name, said)))
    };
    let span = |scene: &Scene, layer: &Layer| {
        let (start, end) = layer_time_span(layer, scene.duration);
        (scene.id.clone(), start, end.min(scene.duration))
    };
    let layer = work.layers.iter().find_map(|said| {
        scenes().find_map(|scene| {
            let mut layers = scene.layers.iter();
            let layer = layers.find(|layer| is(&layer.id, &layer.name, said))?;
            Some(span(scene, layer))
        })
    });
    let one_scene = || (named.is_some() || doc.scenes.len() == 1).then(|| scenes().next())?;
    let moment = || {
        let (scene, at) = (one_scene()?, work.time?);
        (at <= scene.duration).then(|| (scene.id.clone(), at, at))
    };
    // A scene of several is a part of the video; the only one is all of it.
    let whole = || {
        let scene = one_scene().filter(|_| named.is_some() && doc.scenes.len() > 1)?;
        Some((scene.id.clone(), 0.0, scene.duration))
    };
    let (scene_id, start_secs, end_secs) = layer.or_else(moment).or_else(whole)?;
    Some(WorkPlace {
        tool: work.tool,
        scene_id,
        start_secs,
        end_secs,
    })
}

#[cfg(test)]
mod tests {
    use cecil_agent::call_work::Tool;
    use cecil_schema::{LayerType, create_layer_with_id, create_scene_with_id};

    use super::*;

    #[test]
    fn a_name_a_code_or_a_second_leads_to_the_part_and_nothing_else_does() {
        let mut doc = cecil_schema::create_document();
        let mut scene = create_scene_with_id("s-a");
        scene.duration = 8.0;
        let mut title = create_layer_with_id(LayerType::Text, "l-title");
        (title.name, title.media_start, title.media_duration) = ("Title".into(), 2.0, 3.0);
        scene.layers.push(title);
        doc.scenes = vec![scene];
        let mut codes = AgentCodes::default();
        codes.by_id.insert("l-title".into(), "L1".into());
        let place = |doc: &Document, layer: Option<&str>, scene: Option<&str>, time| {
            let work = CallWork {
                tool: Tool::Brush,
                layers: layer.into_iter().map(str::to_string).collect(),
                scene: scene.map(str::to_string),
                time,
            };
            let place = place_of(&work, doc, &codes)?;
            assert_eq!(place.tool, Tool::Brush);
            Some((place.scene_id, place.start_secs, place.end_secs))
        };
        let title = Some(("s-a".to_string(), 2.0, 5.0));
        for said in ["Title", "title", "L1", "l-title"] {
            assert_eq!(place(&doc, Some(said), None, None), title, "{said}");
        }
        let moment = place(&doc, None, None, Some(6.0));
        assert_eq!(moment, Some(("s-a".into(), 6.0, 6.0)));
        assert_eq!(place(&doc, Some("gone"), None, None), None);
        assert_eq!(place(&doc, None, None, Some(60.0)), None);
        assert_eq!(place(&doc, None, None, None), None);

        let mut second = create_scene_with_id("s-b");
        (second.name, second.duration) = ("Rain".into(), 4.0);
        doc.scenes.push(second);
        let rain = place(&doc, None, Some("rain"), None);
        assert_eq!(rain, Some(("s-b".into(), 0.0, 4.0)));
        assert_eq!(place(&doc, None, None, Some(1.0)), None, "which scene?");
    }
    #[test]
    fn an_agent_with_helpers_goes_back_to_the_message_box() {
        let (doc, codes) = (cecil_schema::create_document(), AgentCodes::default());
        let at = WorkPlace {
            tool: Tool::Hammer,
            scene_id: "s-a".into(),
            start_secs: 2.0,
            end_secs: 5.0,
        };
        let looks = |leaders: &HashSet<String>| {
            let mut places = Places {
                project: "p1".into(),
                known: HashMap::from([("a1".to_string(), at.clone())]),
            };
            let agent: LivePresence = serde_json::from_value(serde_json::json!({
                "agentId": "a1", "name": "Agent", "colorIndex": 0, "color": "", "kind": "cli",
                "projectId": "p1", "phase": "start", "running": 1, "at": "",
                "work": { "tool": Tool::Magnifier },
            }))
            .expect("a presence");
            places
                .follow([&agent].into_iter(), leaders, "p1", &doc, &codes)
                .len()
        };
        assert_eq!(looks(&HashSet::new()), 1);
        assert_eq!(looks(&HashSet::from(["a1".to_string()])), 0);
    }

    #[test]
    fn a_call_that_names_no_part_leaves_the_agent_where_it_is() {
        let at = |start_secs, end_secs| WorkPlace {
            tool: Tool::Hammer,
            scene_id: "s-a".into(),
            start_secs,
            end_secs,
        };
        let last = at(2.0, 5.0);
        let goes = |now| {
            let place = stays_or_goes(Some(&last), now, Tool::Magnifier)?;
            Some((place.tool, place.start_secs, place.end_secs))
        };
        let stays = Some((Tool::Magnifier, 2.0, 5.0));
        assert_eq!(goes(None), stays);
        assert_eq!(goes(Some(at(3.0, 3.0))), stays);
        assert_eq!(goes(Some(at(6.0, 6.0))), Some((Tool::Hammer, 6.0, 6.0)));
        assert_eq!(goes(Some(at(2.0, 4.0))), Some((Tool::Hammer, 2.0, 4.0)));
        assert_eq!(stays_or_goes(None, None, Tool::Hammer), None);
    }
}
