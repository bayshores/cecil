//! Side chats: questions about the open video next to the main chat. Their agent only looks.

use cecil_agent::chat::AgentChoice;

use super::chat::{AgentStart, start_agent_run};
use super::*;

/// What a person does in a side chat.
#[derive(Clone, Debug, PartialEq)]
pub enum SideChatCommand {
    /// Ask in this side chat, or in a new one (`None`) that gets this agent.
    Send {
        chat: Option<String>,
        text: String,
        agent: Option<AgentChoice>,
    },
    /// Stop the answer.
    Stop { chat: String },
    /// Give the side chat its own agent, model and effort.
    SwitchAgent { chat: String, agent: AgentChoice },
}

pub(super) async fn run(ctx: &mut CommandCtx<'_>, command: SideChatCommand) {
    match command {
        SideChatCommand::Send { chat, text, agent } => {
            Box::pin(send(ctx, chat, &text, agent)).await;
        }
        SideChatCommand::Stop { chat } => stop(ctx, &chat).await,
        SideChatCommand::SwitchAgent { chat, agent } => switch(ctx, &chat, agent).await,
    }
}

/// Sends the person's question in the side chat `chat_id`, or in a new one.
async fn send(
    ctx: &mut CommandCtx<'_>,
    chat_id: Option<String>,
    text: &str,
    agent: Option<AgentChoice>,
) {
    if let Err(why) = ask(ctx, chat_id, text.trim(), agent).await {
        ctx.sync().await;
        ctx.fail(why);
        return;
    }
    ctx.sync().await;
}

async fn ask(
    ctx: &mut CommandCtx<'_>,
    chat_id: Option<String>,
    text: &str,
    agent: Option<AgentChoice>,
) -> Result<(), String> {
    if text.is_empty() {
        return Ok(());
    }
    let service = ctx.service;
    let sides = service.side_chats();
    let project = service.current_project().read();
    let project = project.ok_or("Create or open a video before you ask about it.")?;
    let chat_id = match chat_id {
        Some(id) => id,
        None => {
            let app = service.dashboard_state().settings().agents.app;
            let app = ProviderKind::parse(&app).unwrap_or(ProviderKind::ClaudeCode);
            let app = agent.as_ref().map_or(app, |agent| agent.app);
            let made = sides.create_side_chat(service, app, &project).await;
            let made = made.and_then(|chat| {
                if let Some(agent) = agent {
                    sides.set_side_agent(service, &chat.id, agent)?;
                }
                Ok(chat.id)
            });
            made.map_err(|e| format!("Could not start a side chat: {e}"))?
        }
    };
    // An app that cannot listen while it answers is stopped, and starts again with both questions.
    let heard = sides.tell_running_agent(&chat_id, text);
    if !heard {
        let stopped = sides.cancel_run(service, &chat_id);
        stopped.map_err(|e| format!("Could not stop the answer: {e}"))?;
    }
    let saved = sides.append_user_message(service, &chat_id, text);
    saved.map_err(|e| format!("Could not save the question: {e}"))?;
    if heard {
        return Ok(());
    }
    let thread = sides.load_thread(&chat_id).ok().flatten();
    let thread = thread.ok_or("That side chat is gone.")?;
    match start_agent_run(service, ctx.rt, &thread, text, ctx.queue, ctx.notify).await? {
        AgentStart::Started(_) | AgentStart::Outside(_) => Ok(()),
        AgentStart::Missing(label) => Err(format!("{label} is not set up on this Mac.")),
        AgentStart::Off => Err("Agents are switched off, so nobody can answer.".to_string()),
    }
}

/// Stops the answer in a side chat. The main chat's agent works on.
async fn stop(ctx: &mut CommandCtx<'_>, chat_id: &str) {
    if let Err(err) = ctx.service.side_chats().cancel_run(ctx.service, chat_id) {
        ctx.fail(format!("Could not stop the answer: {err}"));
    }
    ctx.sync().await;
}

/// Gives a side chat an agent of its own. The main chat keeps its one.
async fn switch(ctx: &mut CommandCtx<'_>, chat_id: &str, agent: AgentChoice) {
    let sides = ctx.service.side_chats();
    if let Err(err) = sides.set_side_agent(ctx.service, chat_id, agent) {
        ctx.fail(format!("Could not switch the side chat's agent: {err}"));
    }
    ctx.sync().await;
}

/// The side chats of the open video for the window, newest first.
pub(super) fn views(service: &AgentService, state: &AgentState, project_id: &str) -> Vec<SideChat> {
    let settings = service.dashboard_state().settings();
    let chats = service.side_chats().side_chats(state).unwrap_or_default();
    let view = |thread: cecil_agent::chat::ChatThread| SideChat {
        messages: project_chat_messages(
            Some(&thread),
            &AgentState::default(),
            &[],
            project_id,
            false,
        ),
        working: thread.state.is_alive(),
        error: thread.error.clone(),
        agent: thread.side_agent(&settings.agents),
        id: thread.id,
    };
    chats.into_iter().map(view).collect()
}
