//! A team of agents on one video: who is on it when "/swarm" starts one, and the words and
//! events of the team at work. Its rows in the chat panel are in `panel_team.rs`.

use cecil_agent::providers::ProviderKind;
use cecil_agent::swarm::{
    SwarmRolePreset, SwarmWorkerSpec, SwarmWorkerStatus, default_roster_for_providers,
};

use crate::model_switch::normalize_provider_key;
use crate::state::AppState;

/// What the rows of a team at work ask for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SwarmEvent {
    ToggleExpandWorker(String),
    SetSteerTarget(Option<String>),
    PauseWorker(String),
    StopWorker(String),
    StopAll,
    DismissFinished,
}

/// Plain human-readable word for a swarm worker status (zero circle dots).
pub fn worker_status_word(status: SwarmWorkerStatus) -> &'static str {
    match status {
        SwarmWorkerStatus::Queued => "Queued",
        SwarmWorkerStatus::Running => "Working",
        SwarmWorkerStatus::Paused => "Paused",
        SwarmWorkerStatus::Done => "Done",
        SwarmWorkerStatus::Failed => "Failed",
        SwarmWorkerStatus::Stopped => "Stopped",
    }
}

/// Count of currently active workers in the project's swarm session.
pub fn active_swarm_count(state: &AppState) -> usize {
    state
        .swarm_session
        .as_ref()
        .map(|s| s.workers.iter().filter(|w| w.status.is_active()).count())
        .unwrap_or(0)
}

/// The team's name on the composer's button while it works.
pub fn swarm_pill_summary(state: &AppState) -> String {
    format!("{} agents", active_swarm_count(state))
}

/// The team "/swarm" starts: Director, Motion and Sound, each on the agent `app` with the model
/// and effort picked for it.
pub fn team_for(state: &AppState, app: &str) -> Vec<SwarmWorkerSpec> {
    let key = normalize_provider_key(app);
    let provider = ProviderKind::parse(key).unwrap_or(ProviderKind::ClaudeCode);
    let mut team = default_roster_for_providers(&[provider]);
    for worker in &mut team {
        worker.model = state.settings.agent_models.get(key).cloned();
        worker.effort = state.settings.agent_efforts.get(key).cloned();
    }
    team
}

/// Short readable role label for a role wire id or worker.
pub fn role_display_label(role: &str) -> String {
    SwarmRolePreset::parse(role)
        .map(|p| p.label().to_string())
        .unwrap_or_else(|| {
            let mut chars = role.trim().chars();
            match chars.next() {
                None => "Agent".to_string(),
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            }
        })
}

/// Short 2-to-4 word description shown inside the Role dropdown list.
pub(crate) fn role_short_hint(role: SwarmRolePreset) -> &'static str {
    match role {
        SwarmRolePreset::Director => "Pacing and story",
        SwarmRolePreset::Motion => "Visuals and type",
        SwarmRolePreset::Sound => "Music and SFX",
        SwarmRolePreset::Critic => "Checks and notes",
        SwarmRolePreset::Research => "Refs and media",
    }
}

pub(crate) fn model_display_name(
    state: &AppState,
    provider_key: &str,
    model_id: Option<&str>,
) -> String {
    let key = normalize_provider_key(provider_key);
    let Some(id) = model_id.filter(|m| !m.trim().is_empty()) else {
        return "Default".to_string();
    };
    state
        .agent_model_lists
        .get(key)
        .and_then(|list| list.models.iter().find(|m| m.id == id))
        .map(|m| m.name.clone())
        .unwrap_or_else(|| id.to_string())
}

/// Resolves the role label of the active steer target if one is selected and still active.
pub fn active_steer_target_label(state: &AppState) -> Option<String> {
    let target_id = state.swarm_steer_target.as_deref()?;
    let session = state.swarm_session.as_ref()?;
    let worker = session
        .workers
        .iter()
        .find(|w| w.spec.id == target_id && w.status.is_active())?;
    Some(role_display_label(&worker.spec.role))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_words_are_plain_and_em_dash_free() {
        for status in [
            SwarmWorkerStatus::Queued,
            SwarmWorkerStatus::Running,
            SwarmWorkerStatus::Paused,
            SwarmWorkerStatus::Done,
            SwarmWorkerStatus::Failed,
            SwarmWorkerStatus::Stopped,
        ] {
            let word = worker_status_word(status);
            assert!(!word.is_empty());
            assert!(!word.contains('\u{2014}'));
        }
    }
}
