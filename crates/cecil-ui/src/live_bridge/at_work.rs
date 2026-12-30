//! Which agents work on a video now, whichever app they run in.

use cecil_agent::crew::LivePresence;

use super::*;
use crate::state::WorkPlace;

/// How long an agent is still listed after its last call. It thinks between two calls, and one
/// that left does not say so.
const STAYS: Duration = Duration::from_secs(2 * 60);
/// How long a helper that is done stays in the timeline.
const LINGERS: Duration = Duration::from_secs(12);

/// An agent that works, or did a moment ago. Calls the app itself makes are no agent's.
fn is_here(agent: &LivePresence, now_ms: i64) -> bool {
    let stays = i64::try_from(STAYS.as_millis()).unwrap_or(i64::MAX);
    let lately = iso_ms(&agent.at).is_some_and(|at| now_ms - at < stays);
    agent.name != "Desktop" && (agent.running > 0 || lately)
}

/// The agents on `project`, or on any without one. Each keeps its place in the list while it is
/// here. Commands in a terminal are one row, and none once they answered.
pub(super) fn agents_on<'a>(
    live: &'a [LivePresence],
    project: Option<&str>,
    now_ms: i64,
) -> Vec<&'a LivePresence> {
    let mut commands = 0;
    let mut out: Vec<&LivePresence> = (live.iter())
        .filter(|agent| is_here(agent, now_ms))
        .filter(|agent| project.is_none_or(|id| agent.project_id.as_deref() == Some(id)))
        .filter(|agent| {
            let command = agent.kind == "cli";
            commands += usize::from(command && agent.running > 0);
            !command || (agent.running > 0 && commands == 1)
        })
        .collect();
    out.sort_by(|a, b| {
        let place = |agent: &LivePresence| (agent.agent_id.len(), agent.agent_id.clone());
        place(a).cmp(&place(b))
    });
    out
}

/// Whether an agent that is here works: it calls, or thinks between two calls. The app's own agents
/// say when they are done (`own_done`), so a call of theirs from before that counts no more.
pub(super) fn works(agent: &LivePresence, own_done: Option<i64>) -> bool {
    agent.running > 0 || own_done.is_none_or(|done| iso_ms(&agent.at) > Some(done))
}

/// When the app's own agents on a video were done last. `None` while one works, or without any.
pub(super) fn own_done(
    thread: Option<&cecil_agent::chat::ChatThread>,
    swarm: Option<&cecil_agent::swarm::SwarmSession>,
) -> Option<i64> {
    let workers = swarm.map_or(&[][..], |swarm| &swarm.workers);
    let at_it = thread.is_some_and(|thread| thread.state.is_alive())
        || workers.iter().any(|worker| worker.status.is_active());
    let ends = (workers
        .iter()
        .filter_map(|worker| worker.finished_at.as_deref()))
    .chain(thread.map(|thread| thread.updated_at.as_str()));
    ends.filter_map(iso_ms).max().filter(|_| !at_it)
}

/// The video of the agent that called last.
pub(super) fn agent_works_on(
    live: &[LivePresence],
    projects: &[ProjectMeta],
    now_ms: i64,
) -> Option<String> {
    let there = |id: &&str| projects.iter().any(|p| p.id == **id && !p.trashed);
    (live.iter().filter(|agent| is_here(agent, now_ms)))
        .max_by(|a, b| a.at.cmp(&b.at))
        .and_then(|agent| agent.project_id.as_deref())
        .filter(there)
        .map(str::to_string)
}

/// The rows of the agents on `project`, as the side panel shows them.
pub(super) fn crew_on(
    snap: &cecil_agent::crew::CrewSnapshot,
    project: Option<&str>,
    own_done: Option<i64>,
    places: &HashMap<String, WorkPlace>,
    now_ms: i64,
) -> Vec<CrewMember> {
    let mut crew: Vec<CrewMember> = Vec::new();
    let live_list = agents_on(&snap.live, project, now_ms);
    let newest = live_list.iter().max_by(|a, b| a.at.cmp(&b.at));
    let newest = newest.map(|agent| agent.agent_id.clone());
    for (index, presence) in live_list.iter().enumerate() {
        crew.push(CrewMember {
            working: works(presence, own_done),
            watched: newest.as_deref() == Some(presence.agent_id.as_str()),
            ..member_of(snap, presence, index, places)
        });
    }
    crew
}

/// The helpers that were done with `project` a moment ago. They stay at their part until their
/// last change was in view: most of them are done before they are there.
pub(super) fn leaving_on(
    snap: &cecil_agent::crew::CrewSnapshot,
    project: Option<&str>,
    places: &HashMap<String, WorkPlace>,
    now_ms: i64,
) -> Vec<CrewMember> {
    (snap.left.iter())
        .filter(|agent| agent.project_id.as_deref() == project && lingers(agent, now_ms))
        .map(|agent| CrewMember {
            working: true,
            ..member_of(snap, agent, 0, places)
        })
        .collect()
}

fn lingers(agent: &LivePresence, now_ms: i64) -> bool {
    let stays = i64::try_from(LINGERS.as_millis()).unwrap_or(i64::MAX);
    iso_ms(&agent.at).is_some_and(|at| now_ms - at < stays)
}

fn member_of(
    snap: &cecil_agent::crew::CrewSnapshot,
    presence: &LivePresence,
    index: usize,
    places: &HashMap<String, WorkPlace>,
) -> CrewMember {
    let busy = presence.running > 0;
    CrewMember {
        id: presence.agent_id.clone(),
        index,
        status: (presence.active_tool.as_deref().filter(|_| busy))
            .map(tool_words)
            .unwrap_or_else(|| "Thinking".to_string()),
        since_ms: iso_ms(&presence.at).filter(|_| busy),
        task_summary: presence
            .why
            .clone()
            .or_else(|| presence.focused_layer.clone())
            .unwrap_or_default(),
        next: (presence.next.clone())
            .filter(|_| !busy)
            .unwrap_or_default(),
        place: places.get(&presence.agent_id).cloned(),
        tool: presence.work.as_ref().map(|work| work.tool),
        why: presence.why.clone().unwrap_or_default(),
        saved_rev: (snap.calls.iter().rev())
            .filter(|call| call.agent_id == presence.agent_id)
            .find_map(|call| call.rev),
        last_call_ms: iso_ms(&presence.at).unwrap_or_default(),
        came_ms: (snap.members.iter())
            .find(|member| member.id == presence.agent_id)
            .and_then(|member| iso_ms(&member.started_at))
            .unwrap_or_default(),
        looks_at: (presence.time_seconds)
            .filter(|_| presence.active_tool.as_deref() == Some("look"))
            .map(|time_secs| crate::stage_follow::LookedAt {
                scene: presence.focused_scene.clone(),
                time_secs,
            }),
        app: agent_app_label(&presence.kind).to_string(),
        model: presence.model.clone().unwrap_or_default(),
        role: presence.role.clone().unwrap_or_default(),
        recent: recent_call_chips(&snap.calls, &presence.agent_id),
        ..CrewMember::default()
    }
}

/// When the first agent that rests now leaves the list, or a helper that is done the timeline.
/// `None` while there is none.
pub(super) fn next_leaves(snap: &cecil_agent::crew::CrewSnapshot, now_ms: i64) -> Option<Instant> {
    let after = |agent: &LivePresence, stays: Duration| {
        Some(iso_ms(&agent.at)? + i64::try_from(stays.as_millis()).ok()? - now_ms)
    };
    let rests = (snap.live.iter())
        .filter(|agent| agent.running == 0 && is_here(agent, now_ms))
        .filter_map(|agent| after(agent, STAYS));
    let done = (snap.left.iter())
        .filter(|agent| lingers(agent, now_ms))
        .filter_map(|agent| after(agent, LINGERS));
    let left = rests.chain(done).min()?;
    Some(Instant::now() + Duration::from_millis(u64::try_from(left).ok()? + 50))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_is_one_row_until_it_has_been_gone_for_a_while() {
        let agent = |id: &str, kind: &str, running: usize, at: &str| LivePresence {
            agent_id: id.into(),
            name: "Agent".into(),
            color_index: 0,
            color: String::new(),
            kind: kind.into(),
            project_id: Some("p1".into()),
            phase: "done".into(),
            active_tool: None,
            focused_scene: None,
            focused_layer: None,
            time_seconds: None,
            running,
            at: at.into(),
            why: None,
            next: None,
            model: None,
            role: None,
            work: None,
        };
        let live = [
            agent("a10", "codex", 0, "2026-12-29T10:04:00Z"),
            agent("c1", "cli", 1, "2026-12-29T10:03:59Z"),
            agent("c2", "cli", 1, "2026-12-29T10:03:58Z"),
            agent("c3", "cli", 0, "2026-12-29T10:03:57Z"),
            agent("a2", "claude-code", 0, "2026-12-29T10:03:00Z"),
            agent("a1", "claude-code", 0, "2026-12-29T09:00:00Z"),
        ];
        let ids = |at: &str| -> Vec<&str> {
            let here = agents_on(&live, Some("p1"), iso_ms(at).expect("a time"));
            here.iter().map(|agent| agent.agent_id.as_str()).collect()
        };
        assert_eq!(ids("2026-12-29T10:04:10Z"), ["a2", "c1", "a10"]);
        assert_eq!(ids("2026-12-29T10:05:30Z"), ["c1", "a10"]);
        // It thinks between two calls, unless it is the app's own agent and that one is done.
        assert!(works(&live[0], None) && works(&live[0], iso_ms("2026-12-29T10:03:00Z")));
        assert!(!works(&live[0], iso_ms("2026-12-29T10:04:01Z")));

        let snapshot =
            |live: &[LivePresence], left: &[LivePresence]| cecil_agent::crew::CrewSnapshot {
                rules: Default::default(),
                members: Vec::new(),
                locks: Vec::new(),
                live: live.to_vec(),
                activity: Vec::new(),
                calls: Vec::new(),
                left: left.to_vec(),
            };
        // While it calls, its card has the reason. What comes next is for the time between two calls.
        let next = |running: usize| {
            let mut said = agent("a1", "codex", running, "2026-12-29T10:04:00Z");
            said.next = Some("fix the title".into());
            let snap = snapshot(&[said], &[]);
            let now = iso_ms("2026-12-29T10:04:10Z").expect("a time");
            crew_on(&snap, Some("p1"), None, &HashMap::new(), now)[0]
                .next
                .clone()
        };
        assert_eq!((next(1), next(0)), (String::new(), "fix the title".into()));

        // Home leads to the video while the agent thinks, unless it is in the trash.
        let mut videos = vec![ProjectMeta {
            id: "p1".into(),
            ..ProjectMeta::default()
        }];
        let now = iso_ms("2026-12-29T10:05:00Z").expect("a time");
        assert_eq!(
            agent_works_on(&live[..1], &videos, now).as_deref(),
            Some("p1")
        );
        assert!(next_leaves(&snapshot(&live[..1], &[]), now).is_some());
        assert_eq!(next_leaves(&snapshot(&live[5..], &[]), now), None);
        // A helper that is done is no row, but the timeline keeps it for a moment.
        let done = snapshot(&[], &live[..1]);
        let lingers = |at: &str| {
            let now = iso_ms(at).expect("a time");
            assert!(crew_on(&done, Some("p1"), None, &HashMap::new(), now).is_empty());
            leaving_on(&done, Some("p1"), &HashMap::new(), now).len()
        };
        assert_eq!(lingers("2026-12-29T10:04:09Z"), 1);
        assert_eq!(lingers("2026-12-29T10:04:13Z"), 0);
        videos[0].trashed = true;
        assert_eq!(agent_works_on(&live[..1], &videos, now), None);
    }
}
