//! Waiting questions, approvals, and dismissed cards for the side panel and notifications.

use super::*;

/// A project's waiting questions as read from its agent-state file of this size and modified time.
#[derive(Clone, Debug)]
pub(super) struct CachedElsewhereNeeds {
    len: u64,
    modified: Option<SystemTime>,
    needs: Vec<NeedsItem>,
}

/// The waiting questions in an agent-state file, reading only its `stops` and `tries`.
pub(super) fn needs_in_file(path: &Path, project_id: &str) -> Vec<NeedsItem> {
    #[derive(Default, Deserialize)]
    struct QuestionsOnly {
        #[serde(default)]
        stops: Vec<Value>,
        #[serde(default)]
        tries: Value,
    }
    let parsed: QuestionsOnly = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let state = AgentState {
        stops: parsed.stops,
        extra: BTreeMap::from([("tries".to_string(), parsed.tries)]),
        ..AgentState::default()
    };
    waiting_questions(project_id, &state)
}

impl BridgeRuntimeState {
    /// The questions waiting in another project, read again only when its agent-state file
    /// changed.
    pub(super) fn elsewhere_needs(&mut self, path: &Path, project_id: &str) -> Vec<NeedsItem> {
        let Ok(meta) = std::fs::metadata(path) else {
            return Vec::new();
        };
        let (len, modified) = (meta.len(), meta.modified().ok());
        if let Some(hit) = self.elsewhere_needs.get(project_id)
            && hit.len == len
            && hit.modified == modified
        {
            return hit.needs.clone();
        }
        let needs = needs_in_file(path, project_id);
        if self.elsewhere_needs.len() >= MAX_ELSEWHERE_ENTRIES {
            self.elsewhere_needs.clear();
        }
        self.elsewhere_needs.insert(
            project_id.to_string(),
            CachedElsewhereNeeds {
                len,
                modified,
                needs: needs.clone(),
            },
        );
        needs
    }

    pub(super) fn dismissed_needs(&mut self, data_dir: &Path) -> &[crate::state::DecisionTarget] {
        self.dismissed_needs
            .get_or_insert_with(|| read_dismissed_needs(data_dir))
    }

    pub(super) fn record_dismissed_need(
        &mut self,
        data_dir: &Path,
        target: crate::state::DecisionTarget,
    ) -> Result<(), String> {
        let updated = save_dismissed_need(data_dir, &target)?;
        self.dismissed_needs = Some(updated);
        Ok(())
    }
}

pub(super) fn project_needs_items(
    service: &AgentService,
    project_id: &str,
    agent_state: &AgentState,
) -> Vec<NeedsItem> {
    let mut out = pending_approvals(service, Some(project_id));
    out.extend(waiting_questions(project_id, agent_state));
    out
}

/// The permissions agents wait for, in one project or in all (kept in memory by the engine).
pub(super) fn pending_approvals(
    service: &AgentService,
    project_id: Option<&str>,
) -> Vec<NeedsItem> {
    service
        .dashboard_state()
        .approvals(project_id)
        .into_iter()
        .filter(|a| a.status == "pending")
        .filter_map(|a| Some((a.project_id.clone()?, a)))
        .map(|(project_id, a)| NeedsItem {
            label: approval_question(&a),
            id: a.id,
            detail: String::new(),
            kind: "approval".to_string(),
            project_id,
            elsewhere: false,
            options: Vec::new(),
        })
        .collect()
}

/// Edits an agent was stopped from making, in the open project.
pub(super) fn notes_needs(project_id: &str, notes_view: &NotesView) -> Vec<NeedsItem> {
    let item = |id: &str, label: &str, kind: &str, detail: &str| NeedsItem {
        id: id.to_string(),
        label: label.to_string(),
        detail: detail.to_string(),
        kind: kind.to_string(),
        project_id: project_id.to_string(),
        elsewhere: false,
        options: Vec::new(),
    };
    let stopped = notes_view.stopped.iter();
    stopped
        .map(|edit| item(&edit.id, &edit.summary, "stopped", "Stopped"))
        .collect()
}

pub(super) fn value_id(item: &Value) -> &str {
    item.get("id").and_then(Value::as_str).unwrap_or("")
}

pub(super) fn notes_stop_ask(stop: &Value) -> &str {
    stop.get("reason")
        .or_else(|| stop.get("question"))
        .and_then(Value::as_str)
        .unwrap_or("Checkpoint review requested")
}

/// The stop and the rounds of options one project waits on.
pub(super) fn waiting_questions(project_id: &str, agent_state: &AgentState) -> Vec<NeedsItem> {
    let item = |id: String, label: String, detail: String, kind: &str| NeedsItem {
        id,
        label,
        detail,
        kind: kind.to_string(),
        project_id: project_id.to_string(),
        elsewhere: false,
        options: Vec::new(),
    };
    let mut out = Vec::new();
    if let Some(stop) = waiting_stop(agent_state) {
        let detail = format!("Checkpoint: {}", stop.kind.as_str());
        match stop.kind.as_str() {
            "rough" => {
                let asked = super::board_screen::ROUGH_WORDS.1.to_string();
                out.push(item(stop.id, asked, detail, "rough"));
            }
            "board" => out.push(item(stop.id, stop.question, detail, "board")),
            _ => out.push(item(stop.id, stop.question, detail, "stop")),
        }
    } else if let Some(stop) = open_notes_stop(agent_state) {
        out.push(item(
            value_id(stop).to_string(),
            notes_stop_ask(stop).to_string(),
            "Checkpoint".to_string(),
            "stop",
        ));
    }
    if let Some(look) = super::board_screen::look_question(project_id, agent_state) {
        let detail = look.context_detail.unwrap_or_default();
        out.push(item(look.target.item_id, look.question, detail, "look"));
    }
    if let Some(asked) = super::material::question(project_id, agent_state) {
        out.push(item(
            asked.target.item_id,
            asked.question,
            String::new(),
            "material",
        ));
    }
    for round in list_tries(agent_state)
        .into_iter()
        .filter(|r| r.get("status").and_then(Value::as_str) == Some("waiting"))
    {
        let text = |key: &str, or: &str| {
            round
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or(or)
                .to_string()
        };
        let options = round
            .get("options")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|option| {
                option
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("Option")
                    .to_string()
            })
            .collect();
        out.push(NeedsItem {
            options,
            ..item(
                value_id(&round).to_string(),
                text("question", "Pick a direction"),
                "Waiting for your pick".to_string(),
                &text("kind", "try"),
            )
        });
    }
    out
}
