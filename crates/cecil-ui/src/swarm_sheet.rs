//! The words and events of a team that an older cecil started. Its rows in the chat panel are in
//! `panel_team.rs`.

use cecil_agent::swarm::{SwarmRolePreset, SwarmWorkerStatus};

use crate::model_switch::normalize_provider_key;
use crate::state::AppState;

/// What the rows of an old team ask for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SwarmEvent {
    ToggleExpandWorker(String),
    DismissFinished,
}

/// How a member of an old team ended, in a word.
pub fn worker_status_word(status: SwarmWorkerStatus) -> &'static str {
    match status {
        SwarmWorkerStatus::Done => "Done",
        SwarmWorkerStatus::Failed => "Failed",
        SwarmWorkerStatus::Stopped => "Stopped",
    }
}

/// Short readable role label for a role wire id or worker.
pub fn role_display_label(role: &str) -> String {
    let mut chars = role.trim().chars();
    match chars.next() {
        None => "Agent".to_string(),
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
    }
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
