//! The person's two switches in cecil: Ask or Auto (`cecil_schema::ApprovalMode`), and the three
//! stops of a new video on or off (`cecil_schema::ThreeStops`). Turning Auto on, or the stops off,
//! also lets go on what already waits in the project they look at and that switch covers: its
//! ideas, its checkpoint, a question about a new look, its approvals. Other projects keep waiting until their agent asks again.

use cecil_schema::{ApprovalMode, ApprovalPolicy, DashboardSettings, ThreeStops};
use cecil_store::{ApprovalAnswer, ApprovalRecord, StoreError, VIA_AUTO};
use serde_json::json;

use crate::AgentService;
use crate::types::AgentError;

/// What a switch let go on.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Released {
    /// The ideas that waited for a pick ("T1").
    pub ideas: Option<String>,
    /// The checkpoint that waited ("C3").
    pub stop: Option<String>,
    /// The question about a new look that waited ("C4").
    pub look: Option<String>,
    /// The approvals, each with the result of the call it ran.
    pub approvals: Vec<ApprovalRecord>,
}

/// Saves the mode the person picked. With Auto and a project, then lets go on what waits in that
/// project and Auto mode covers. The mode is saved before anything runs; the returned future ends
/// when the released calls have answered (an export only starts its job).
pub async fn set_approval_mode(
    svc: &AgentService,
    mode: ApprovalMode,
    project_id: Option<&str>,
) -> Result<Released, AgentError> {
    let dashboard = svc.dashboard_state();
    if dashboard.settings().approval_mode != mode {
        dashboard
            .change_settings(|settings| settings.approval_mode = mode)
            .await?;
    }
    match project_id.filter(|_| mode == ApprovalMode::Auto) {
        Some(project_id) => release_waiting(svc, project_id).await,
        None => Ok(Released::default()),
    }
}

/// Saves whether the agent waits at the three stops (ideas, storyboard, rough cut), as the person
/// picked it. Off with a project, then lets go on the one that waits in that project. What went on
/// this way is recorded as let through by the switch, never as approved.
pub async fn set_three_stops(
    svc: &AgentService,
    stops: ThreeStops,
    project_id: Option<&str>,
) -> Result<Released, AgentError> {
    let dashboard = svc.dashboard_state();
    if dashboard.settings().three_stops != stops {
        dashboard
            .change_settings(|settings| settings.three_stops = stops)
            .await?;
    }
    match project_id.filter(|_| stops == ThreeStops::Off) {
        Some(project_id) => release_waiting(svc, project_id).await,
        None => Ok(Released::default()),
    }
}

/// What status says of the person's switches; nothing while cecil asks as usual.
pub(crate) fn mode_line(settings: &DashboardSettings) -> Option<String> {
    let stops_on = settings.three_stops == ThreeStops::On;
    let auto = "mode: auto (the person's setting): decide yourself and go on to the final render; deleting a video, overwriting a file and share links still ask";
    match (settings.is_auto(), stops_on) {
        (true, true) => Some(format!(
            "{auto}, and the ideas, the storyboard and the rough cut still wait for the person."
        )),
        (true, false) => Some(format!("{auto}. The three stops are off.")),
        (false, false) => Some(
            "the three stops are off (the person's setting): the ideas, the storyboard and the rough cut go on without them; say in your last message that nobody looked."
                .to_string(),
        ),
        (false, true) => None,
    }
}

/// Lets go on what waits in the project and a switch covers now; nothing while the mode is Ask
/// and the three stops are on.
pub async fn release_waiting(svc: &AgentService, project_id: &str) -> Result<Released, AgentError> {
    let dashboard = svc.dashboard_state();
    let mut released = Released::default();
    let settings = dashboard.settings();
    if !settings.is_auto() && settings.three_stops == ThreeStops::On {
        return Ok(released);
    }
    released.ideas = release_ideas(svc, project_id, &settings).await?;
    released.stop = release_stop(svc, project_id).await?;
    released.look = release_look(svc, project_id, &settings).await?;
    // A held project or a stop that still waits refuses every call: its approvals keep waiting.
    let state = svc.agent_state().read(project_id).await?;
    if dashboard.hold().on || crate::stops::waiting_stop(&state).is_some() {
        return Ok(released);
    }
    released.approvals = release_approvals(svc, project_id).await?;
    Ok(released)
}

/// Lets the ideas that wait for a pick go on when the three stops are off, and returns their id.
async fn release_ideas(
    svc: &AgentService,
    project_id: &str,
    settings: &DashboardSettings,
) -> Result<Option<String>, AgentError> {
    let state = svc.agent_state().read(project_id).await?;
    if settings.three_stops == ThreeStops::On
        || !crate::ideas_stop::latest(&state).is_some_and(crate::ideas_stop::waits)
    {
        return Ok(None);
    }
    let Some(entry) = svc.store().get_project_readonly(project_id).await? else {
        return Ok(None);
    };
    let release = |state: &mut _| crate::ideas_stop::release(state, settings, &entry.document);
    let id = svc.agent_state().update(project_id, release).await?;
    if let Some(id) = &id {
        svc.emit_event(json!({ "type": "try_picked", "projectId": project_id, "id": id }));
    }
    Ok(id)
}

/// Lets the question about a new look go on when the three stops are off, and returns its id.
async fn release_look(
    svc: &AgentService,
    project_id: &str,
    settings: &DashboardSettings,
) -> Result<Option<String>, AgentError> {
    let state = svc.agent_state().read(project_id).await?;
    if settings.three_stops == ThreeStops::On || crate::new_look::waiting(&state).is_none() {
        return Ok(None);
    }
    let Some(entry) = svc.store().get_project_readonly(project_id).await? else {
        return Ok(None);
    };
    let release = |state: &mut _| crate::new_look::release(state, settings, &entry.document);
    let id = svc.agent_state().update(project_id, release).await?;
    if let Some(id) = &id {
        svc.emit_event(json!({
            "type": "stop_answered", "projectId": project_id, "id": id, "approved": false,
            "by": crate::stops::BY_SWITCH,
        }));
    }
    Ok(id)
}

/// Lets the waiting checkpoint go on when a switch covers it, and returns its id.
async fn release_stop(svc: &AgentService, project_id: &str) -> Result<Option<String>, AgentError> {
    let state = svc.agent_state().read(project_id).await?;
    if crate::stops::waiting_stop(&state).is_none() {
        return Ok(None);
    }
    let Some(entry) = svc.store().get_project_readonly(project_id).await? else {
        return Ok(None);
    };
    let settings = svc.dashboard_state().settings();
    let work = crate::stops::work_print(&entry.document);
    let (doc, rev) = (Some(entry.document.as_ref()), entry.revision);
    let settled = svc
        .agent_state()
        .update(project_id, |state| {
            crate::stops::settle_waiting(state, &settings, doc, rev, Some(&work))
        })
        .await?;
    let allowed = settled.filter(|round| round["status"] == "allowed");
    let Some(round) = allowed else {
        return Ok(None);
    };
    let id = round["id"].as_str().unwrap_or("").to_string();
    svc.emit_event(json!({
        "type": "stop_answered", "projectId": project_id, "id": id, "approved": false,
        "by": round["allowedBy"],
    }));
    Ok(Some(id))
}

/// Allows and runs each waiting approval of the project whose every kind may go on now. An error
/// means the answer could not be saved: that approval still waits.
async fn release_approvals(
    svc: &AgentService,
    project_id: &str,
) -> Result<Vec<ApprovalRecord>, AgentError> {
    let dashboard = svc.dashboard_state();
    let settings = dashboard.settings();
    let covered = |entry: &ApprovalRecord| {
        let kinds = entry.all_kinds();
        entry.status == "pending"
            && (kinds.iter()).all(|kind| settings.policy_for(kind) == ApprovalPolicy::Allow)
            && kinds.iter().any(|kind| settings.allowed_by_auto(kind))
    };
    let mut released = Vec::new();
    for waiting in dashboard.approvals(Some(project_id)) {
        if !covered(&waiting) {
            continue;
        }
        let answer = ApprovalAnswer {
            decision: "allow".to_string(),
            always: false,
            note: String::new(),
            via: VIA_AUTO.to_string(),
            words: String::new(),
        };
        let run = |entry| crate::approvals::run_approved(svc, entry);
        let allowed = match dashboard.answer_approval(&waiting.id, answer, run).await {
            Ok(allowed) => allowed,
            // Refused when it was answered, or the mode changed back, a moment ago: it is left as
            // is.
            Err(StoreError::Coded { status, .. }) if status < 500 => continue,
            Err(error) => return Err(error.into()),
        };
        crate::approvals::tell_agent(svc, &allowed).await;
        let event = json!({
            "type": "approval_allowed", "projectId": project_id, "approval": allowed,
        });
        crate::notes::emit_project_event(svc, project_id, event).await;
        released.push(allowed);
    }
    Ok(released)
}
