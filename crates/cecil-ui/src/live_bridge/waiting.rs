//! The messages that wait for the agent's turn to end: send, take out, edit and move them.

use super::chat::{Outgoing, give_back, send_chat_message_live};
use super::*;

/// Sends a waiting message now.
pub(super) async fn send_queued_now(ctx: &mut CommandCtx<'_>, queued_id: String) {
    let Some(pid) = ctx.service.current_project().read() else {
        return;
    };
    let thread = match ctx
        .service
        .chat()
        .thread_for_project(ctx.service, &pid)
        .await
    {
        Ok(Some(t)) => t,
        Ok(None) => return,
        Err(err) => {
            let text = format!("Could not send queued message: {err}");
            ctx.fail(text);
            return;
        }
    };
    let claim = match ctx.service.chat().claim_queued(&thread.id, &queued_id) {
        Ok(Some(claim)) => claim,
        // It was sent or taken out already, the queue sends it now, or the window's own row had
        // no engine id yet.
        Ok(None) => {
            ctx.sync().await;
            ctx.fail("The waiting messages had changed, so nothing was sent.".to_string());
            return;
        }
        Err(err) => {
            ctx.fail(format!("Could not send queued message: {err}"));
            return;
        }
    };
    let item = claim.item().clone();
    let message = Outgoing {
        steer: thread.state.is_alive() || ctx.service.chat().is_running(&thread.id),
        ..Outgoing::queued(&item, claim)
    };
    let sent =
        send_chat_message_live(ctx.service, ctx.rt, &pid, message, ctx.queue, ctx.notify).await;
    let flash = match sent {
        Ok((flash, start)) => {
            ctx.state.note_agent_start(&pid, &start);
            ctx.state.mark_storage_dirty();
            LiveEvent::StatusFlash(flash)
        }
        Err(err) => LiveEvent::ErrorFlash(err.why),
    };
    ctx.sync().await;
    ctx.tell(flash);
}

/// Takes a waiting message out without sending it.
pub(super) async fn remove_queued(ctx: &mut CommandCtx<'_>, queued_id: String) {
    let Some(pid) = ctx.service.current_project().read() else {
        return;
    };
    let chat = ctx.service.chat();
    let taken = match chat.thread_for_project(ctx.service, &pid).await {
        Ok(Some(thread)) => chat.remove_queued(ctx.service, &thread.id, &queued_id),
        Ok(None) => Ok(None),
        Err(err) => Err(err),
    };
    // After a failure too: the window already took the row away, and a message that still waits
    // comes back.
    ctx.sync().await;
    match taken {
        Ok(Some(_)) => {}
        Ok(None) => ctx.fail("That message no longer waits.".to_string()),
        Err(err) => ctx.fail(format!("Could not take the message out: {err}")),
    }
}

/// Holds a waiting message while the person edits it.
pub(super) async fn hold_queued(ctx: &mut CommandCtx<'_>, queued_id: &str) {
    // Only one is edited at a time.
    ctx.state.held_message = None;
    let Some(pid) = ctx.service.current_project().read() else {
        return;
    };
    let chat = ctx.service.chat();
    let held = match chat.thread_for_project(ctx.service, &pid).await {
        Ok(Some(thread)) => chat.claim_queued(&thread.id, queued_id),
        Ok(None) => Ok(None),
        Err(err) => Err(err),
    };
    match held {
        Ok(Some(claim)) => ctx.state.held_message = Some(claim),
        Ok(None) => {
            ctx.sync().await;
            ctx.fail("That message no longer waits.".to_string());
        }
        Err(err) => ctx.fail(format!("Could not edit the message: {err}")),
    }
}

/// Ends the edit of the held message, with its new words or as it was. An agent that finished
/// meanwhile gets the next message now.
pub(super) async fn release_queued(ctx: &mut CommandCtx<'_>, text: Option<String>) {
    let Some(claim) = ctx.state.held_message.take() else {
        if let Some(text) = text {
            let why = "That message no longer waits.".to_string();
            give_back(ctx, &text, why.into()).await;
        }
        return;
    };
    let chat_id = claim.chat_id().to_string();
    if let Some(text) = text {
        let saved = ctx.service.chat().edit_queued(ctx.service, claim, &text);
        if let Err(err) = saved {
            let why = format!("Could not save the message: {err}");
            give_back(ctx, &text, why.into()).await;
            return;
        }
    } else {
        drop(claim);
    }
    send_next_queued(ctx.service, ctx.rt, &chat_id, ctx.queue, ctx.notify).await;
    ctx.sync().await;
}

/// Moves a waiting message to another place in the line.
pub(super) async fn move_queued(ctx: &mut CommandCtx<'_>, queued_id: &str, to: usize) {
    let Some(pid) = ctx.service.current_project().read() else {
        return;
    };
    let chat = ctx.service.chat();
    let moved = match chat.thread_for_project(ctx.service, &pid).await {
        Ok(Some(thread)) => chat.move_queued(ctx.service, &thread.id, queued_id, to),
        Ok(None) => Ok(()),
        Err(err) => Err(err),
    };
    ctx.sync().await;
    if let Err(err) = moved {
        ctx.fail(format!("Could not move the message: {err}"));
    }
}

/// Sends the message that waits longest, when the chat's last turn ended well and none runs.
pub(super) async fn send_next_queued(
    service: &AgentService,
    rt: &tokio::runtime::Handle,
    chat_id: &str,
    queue: &Arc<Mutex<VecDeque<LiveEvent>>>,
    notify: &broadcast::Sender<()>,
) {
    let chat = service.chat();
    if !chat.is_running(chat_id)
        && let Ok(Some(thread)) = chat.load_thread(chat_id)
        && let Some(pid) = &thread.project_id
        && thread.state == ChatRunState::Ended
        && let Ok(Some(claim)) = chat.claim_next_queued(chat_id)
    {
        let item = claim.item().clone();
        let next = Outgoing::queued(&item, claim);
        let sent = send_chat_message_live(service, rt, pid, next, queue, notify).await;
        if let Err(err) = sent {
            push_event(queue, notify, LiveEvent::ErrorFlash(err.why));
        }
    }
}

/// The waiting messages of a chat for the window, the next one first.
pub(super) fn views(thread: Option<&cecil_agent::chat::ChatThread>) -> Vec<QueuedChatItem> {
    let queued = thread.map_or(&[][..], |thread| &thread.queued);
    let view = |q: &QueuedMessage| QueuedChatItem {
        id: q.id.clone(),
        text: q.text.clone(),
        frame_time_secs: q.frame_time_secs(),
    };
    queued.iter().map(view).collect()
}
