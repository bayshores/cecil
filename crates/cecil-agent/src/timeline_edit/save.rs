//! Saving what the person changed: one step of undo in the project and the agent state.

use cecil_store::{AgentState, ProjectEntry, UpdateProjectOptions, current_turn};
use chrono::Utc;
use serde_json::json;

use super::*;
use crate::refs::assign_codes;
use crate::{AgentError, AgentService};

/// Applies `op`, saves a new project revision atomically, and records an isolated undoable turn
/// in `AgentState` so `Cmd+Z` / `Cmd+Shift+Z` and agent reads stay in sync.
pub async fn commit_timeline_edit(
    svc: &AgentService,
    project_id: &str,
    op: &TimelineEditOp,
) -> Result<CommittedTimelineEdit, AgentError> {
    let entry = svc
        .store()
        .get_project(project_id)
        .await?
        .ok_or_else(|| AgentError::NotFound(format!("Project \"{project_id}\" not found.")))?;
    let outcome = apply_timeline_edit(&entry.document, op).map_err(AgentError::InvalidInput)?;
    let new_rev = save_step(
        svc,
        project_id,
        &entry,
        outcome.document,
        &outcome.summary,
        |_, _, _| {},
    )
    .await?;

    Ok(CommittedTimelineEdit {
        rev: new_rev,
        summary: outcome.summary,
        select_layer_ids: outcome.select_layer_ids,
        select_shot_ids: outcome.select_shot_ids,
    })
}

/// Saves what the person changed as one step of undo, and returns the new revision. `also` writes
/// what else the change means, in the same write of the agent state.
pub(crate) async fn save_step(
    svc: &AgentService,
    project_id: &str,
    entry: &ProjectEntry,
    document: Document,
    summary: &str,
    also: impl FnOnce(&mut AgentState, &Document, u64),
) -> Result<u64, AgentError> {
    let state = svc.agent_state().read(project_id).await?;
    let updated = svc
        .store()
        .update_project(
            project_id,
            document,
            entry.revision,
            UpdateProjectOptions::with_ops_merge(),
        )
        .await?;
    let new_rev = updated.entry.revision;
    let new_codes = assign_codes(&state.codes, &updated.entry.document, &Default::default());
    let now_ms = Utc::now().timestamp_millis();

    svc.agent_state()
        .update(project_id, |draft| {
            draft.codes = new_codes;
            // Isolate each user timeline edit in its own turn so Cmd+Z undoes one action at a time.
            draft.turn_break = Some(true);
            let turn = current_turn(draft, now_ms);
            turn.calls = turn.calls.max(1);
            turn.edits.push(json!({
                "before": entry.revision,
                "after": new_rev,
                "ops": 1,
                "at": Utc::now().to_rfc3339(),
                "source": "user_timeline",
                "summary": summary,
            }));
            draft.turn_break = Some(true);
            also(draft, &updated.entry.document, new_rev);
        })
        .await?;
    Ok(new_rev)
}
