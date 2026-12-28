//! Edits the person makes on the timeline, undo and redo.

use super::*;

/// Brings back the edit the last undo removed.
pub(super) async fn redo(ctx: &mut CommandCtx<'_>) {
    let Some(pid) = ctx.service.current_project().read() else {
        ctx.fail("No open project to redo.".to_string());
        return;
    };
    match ask_engine(
        ctx.service,
        ToolVerb::History,
        json!({ "action": "redo", "project": pid }),
        Some(pid.clone()),
    )
    .await
    {
        Ok(_) => {
            ctx.sync().await;
            ctx.say("Okay, I put that change back in.".to_string());
        }
        Err(err) => {
            ctx.fail(format!("Could not redo: {err}"));
        }
    }
}

/// Takes back the last edit, or one turn the person reviewed.
pub(super) async fn undo(ctx: &mut CommandCtx<'_>, turn_id: Option<String>) {
    let Some(pid) = ctx.service.current_project().read() else {
        ctx.fail("No open project to undo.".to_string());
        return;
    };
    let mut input = json!({ "action": "undo", "project": pid });
    if let Some(turn_id) = turn_id {
        input["turn"] = json!(turn_id);
    }
    match ask_engine(ctx.service, ToolVerb::History, input, Some(pid.clone())).await {
        Ok(_) => {
            ctx.sync().await;
            ctx.say("Okay, I took that change back.".to_string());
        }
        Err(err) => {
            ctx.fail(format!("Could not undo: {err}"));
        }
    }
}

pub(super) async fn edit(ctx: &mut CommandCtx<'_>, op: cecil_agent::timeline_edit::TimelineEditOp) {
    let Some(pid) = ctx.service.current_project().read() else {
        ctx.fail("Open a video first to edit the timeline.".to_string());
        return;
    };
    match cecil_agent::timeline_edit::commit_timeline_edit(ctx.service, &pid, &op).await {
        Ok(committed) => {
            ctx.sync().await;
            if !committed.summary.is_empty() && committed.summary != "No change." {
                ctx.say(committed.summary);
            }
        }
        Err(err) => {
            // The window already moved the clip: it shows the saved timeline again.
            ctx.sync().await;
            ctx.fail(err.to_string());
        }
    }
}
