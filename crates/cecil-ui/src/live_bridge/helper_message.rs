//! A message about a part that a helper works on goes to that helper.

use cecil_agent::helpers::HelperNews;

use super::chat::{Outgoing, give_back, queue, with_frame_tag};
use super::*;

/// A message for helper `agent`, and what it points at.
#[derive(Clone, Debug, PartialEq)]
pub struct HelperMessage {
    pub agent: String,
    pub text: String,
    pub frame_time: Option<f64>,
    pub range: Option<(f64, f64)>,
    pub spot: Option<(i64, i64)>,
}

/// Gives `note` to its helper. One that ended meanwhile leaves it to the agent that leads, like
/// any other note.
pub(super) async fn tell(ctx: &mut CommandCtx<'_>, note: &HelperMessage) {
    let message = Outgoing {
        text: &note.text,
        frame_time: note.frame_time,
        range: note.range,
        spot: note.spot,
        ..Outgoing::default()
    };
    let Some(pid) = ctx.service.current_project().read() else {
        return queue(ctx, message).await;
    };
    let input = json!({
        "text": message.text.trim(),
        "time": message.frame_time,
        "range": message.range.map(|(start, end)| [start, end]),
        "point": message.spot.map(|(x, y)| json!({ "x": x, "y": y })),
        "author": "You",
        "comment": true,
    });
    match ctx.service.tell_helper(&pid, &note.agent, input).await {
        Ok(None) => queue(ctx, message).await,
        Ok(Some(saved)) if saved.ok => {
            if let Err(why) = keep_in_chat(ctx.service, &pid, &message).await {
                ctx.fail(why);
            }
            ctx.state.mark_storage_dirty();
            ctx.sync().await;
        }
        Ok(Some(refused)) => give_back(ctx, message.text, refused.text.into()).await,
        Err(why) => {
            let why = format!("Could not send that: {why}");
            give_back(ctx, message.text, why.into()).await;
        }
    }
}

async fn keep_in_chat(
    service: &AgentService,
    project: &str,
    message: &Outgoing<'_>,
) -> Result<(), String> {
    let failed = |why: cecil_agent::AgentError| format!("Could not save chat message: {why}");
    let chat = service.chat();
    let thread = chat.thread_for_project(service, project).await;
    let Some(thread) = thread.map_err(failed)? else {
        return Ok(());
    };
    let words = with_frame_tag(message.text.trim(), message.frame_time, message.range);
    chat.append_user_message_at_rev(service, &thread.id, &words, None)
        .map_err(failed)?;
    Ok(())
}

/// `pass_on` beside the turn that goes on, when `event` says that a helper ended.
pub(super) fn after(
    event: &ChatStreamEvent,
    rt: &tokio::runtime::Handle,
    service: &AgentService,
    project: Option<&str>,
    thread: &str,
) {
    let ChatStreamEvent::Helper(HelperNews::Ended { .. }) = event else {
        return;
    };
    let Some(project) = project.map(str::to_string) else {
        return;
    };
    let (service, thread) = (service.clone(), thread.to_string());
    rt.spawn(async move {
        if let Err(why) = pass_on(&service, &project, &thread).await {
            eprintln!("cecil: a note for a helper did not move on: {why}");
        }
    });
}

/// The turn is over: what its helpers did not read, for the next one.
pub(super) async fn left(
    service: &AgentService,
    project: Option<&str>,
) -> Result<Vec<String>, cecil_agent::AgentError> {
    match project {
        Some(project) => service.take_unread_of_helpers(project).await,
        None => Ok(Vec::new()),
    }
}

/// A helper ended. What it did not read goes to the agent that leads at once: that one may only
/// wait for the others and not call cecil for a long time. One that hears nothing while it works
/// gets it with its next call or turn.
async fn pass_on(
    service: &AgentService,
    project: &str,
    thread: &str,
) -> Result<(), cecil_agent::AgentError> {
    let unread = service.unread_of_helpers(project).await?;
    if !unread.is_empty() && (service.chat()).tell_running_agent(thread, &unread.join("\n\n")) {
        service.take_unread_of_helpers(project).await?;
    }
    Ok(())
}
