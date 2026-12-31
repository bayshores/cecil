//! The chat with the agent: sending, steering, queueing, rewinding, and the agent's turn.

use cecil_agent::chat::AgentChoice;
use cecil_agent::helpers;

use super::*;

/// Stops the agent's turn on the open video.
pub(super) async fn stop_agent(ctx: &mut CommandCtx<'_>) {
    let mut stopped_any = false;
    if let Some(pid) = ctx.service.current_project().read()
        && let Ok(Some(thread)) = ctx
            .service
            .chat()
            .thread_for_project(ctx.service, &pid)
            .await
        && let Ok(cancelled) = ctx.service.chat().cancel_run(ctx.service, &thread.id)
    {
        stopped_any = cancelled;
    }
    ctx.sync().await;
    let msg = if stopped_any {
        "Stopped the active agent turn.".to_string()
    } else {
        "No active agent turn is running.".to_string()
    };
    ctx.say(msg);
}

/// Stops one helper of an agent; what it changed before stays.
pub(super) async fn stop_helper(ctx: &mut CommandCtx<'_>, agent: &str) {
    let stopped = ctx.service.stop_helper(agent);
    ctx.sync().await;
    ctx.say(match stopped {
        true => "Stopped that helper.".to_string(),
        false => "That helper was already done.".to_string(),
    });
}

/// Switches the agent app, model or effort of the open video's chat.
pub(super) async fn switch_model(
    ctx: &mut CommandCtx<'_>,
    provider: String,
    model: Option<String>,
    effort: Option<String>,
    reset_session: bool,
    stop_active: bool,
) {
    let Some(new_provider) = ProviderKind::parse(&provider) else {
        ctx.fail(format!("Unknown agent app: {provider}."));
        return;
    };
    let app_key = new_provider.as_str().to_string();
    let mut next = ctx.service.dashboard_state().settings();
    next.agents.app = app_key.clone();
    match model.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
        Some(m) => {
            next.agents.models.insert(app_key.clone(), m.to_string());
        }
        None => {
            next.agents.models.remove(&app_key);
        }
    }
    match effort.as_deref().map(str::trim).filter(|e| !e.is_empty()) {
        Some(e) => {
            next.agents.efforts.insert(app_key.clone(), e.to_string());
        }
        None => {
            next.agents.efforts.remove(&app_key);
        }
    }
    if let Err(err) = ctx.service.dashboard_state().replace_settings(next).await {
        ctx.fail(format!("Could not save model settings: {err}"));
        return;
    }
    if let Some(pid) = ctx.service.current_project().read()
        && let Ok(Some(thread)) = ctx
            .service
            .chat()
            .thread_for_project(ctx.service, &pid)
            .await
    {
        if stop_active {
            let _ = ctx.service.chat().cancel_run(ctx.service, &thread.id);
        }
        let model_word = model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .unwrap_or("Default");
        let effort_word = effort
            .as_deref()
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .map(|e| format!(", {e}"))
            .unwrap_or_default();
        let note = if reset_session || thread.app != new_provider {
            format!(
                "Switched to {} ({model_word}{effort_word}) in a fresh session.",
                new_provider.label()
            )
        } else {
            format!(
                "Switched to {} ({model_word}{effort_word}).",
                new_provider.label()
            )
        };
        if let Err(err) = ctx.service.chat().switch_thread_provider_or_session(
            ctx.service,
            &thread.id,
            new_provider,
            reset_session,
            Some(&note),
        ) {
            ctx.fail(format!("Could not switch chat model: {err}"));
            return;
        }
    }
    ctx.sync().await;
    ctx.say(format!("Switched to {}.", new_provider.label()));
}

/// Sends the person's message, or gives its words back when it cannot be sent.
pub(super) async fn send(ctx: &mut CommandCtx<'_>, message: Outgoing<'_>) {
    let text = message.text.trim();
    if text.is_empty() {
        return;
    }
    let Some(pid) = ctx.service.current_project().read() else {
        let why = "Create or open a video before sending a message.".to_string();
        give_back(ctx, text, why.into()).await;
        return;
    };
    let message = Outgoing { text, ..message };
    match send_chat_message_live(ctx.service, ctx.rt, &pid, message, ctx.queue, ctx.notify).await {
        Ok((flash, start)) => {
            ctx.state.note_agent_start(&pid, &start);
            ctx.state.mark_storage_dirty();
            ctx.sync().await;
            ctx.say(flash);
        }
        Err(err) => give_back(ctx, text, err).await,
    }
}

/// Keeps the person's message for after the agent's turn, or sends it when no agent works.
pub(super) async fn queue(ctx: &mut CommandCtx<'_>, message: Outgoing<'_>) {
    let text = message.text.trim();
    if text.is_empty() {
        return;
    }
    let Some(pid) = ctx.service.current_project().read() else {
        let why = "Create or open a video before queueing a message.".to_string();
        give_back(ctx, text, why.into()).await;
        return;
    };
    let message = Outgoing { text, ..message };
    match queue_chat_message_live(ctx.service, ctx.rt, &pid, message, ctx.queue, ctx.notify).await {
        Ok((flash, maybe_start)) => {
            if let Some(start) = maybe_start {
                ctx.state.note_agent_start(&pid, &start);
            }
            ctx.state.mark_storage_dirty();
            ctx.sync().await;
            ctx.say(flash);
        }
        Err(err) => give_back(ctx, text, err).await,
    }
}

/// Starts the agent app again on the open video's last message, after it was not found.
pub(super) async fn retry_agent(ctx: &mut CommandCtx<'_>) {
    let Some(pid) = ctx.service.current_project().read() else {
        return;
    };
    let thread = ctx
        .service
        .chat()
        .thread_for_project(ctx.service, &pid)
        .await
        .ok()
        .flatten();
    let last_message = thread.as_ref().and_then(|t| {
        t.messages
            .iter()
            .rev()
            .find(|m| m.role == ChatRole::User && m.terminal.is_none())
            .map(|m| m.text.clone())
    });
    let (Some(thread), Some(note)) = (thread, last_message) else {
        ctx.state.agent_missing.remove(&pid);
        ctx.sync().await;
        return;
    };
    match Box::pin(start_agent_run(
        ctx.service,
        ctx.rt,
        &thread,
        &note,
        ctx.queue,
        ctx.notify,
    ))
    .await
    {
        Ok(start) => {
            ctx.state.note_agent_start(&pid, &start);
            ctx.sync().await;
            let flash = match start {
                AgentStart::Started(label) => format!("Sent to {label}."),
                AgentStart::Missing(label) => format!("{label} is still not found."),
                AgentStart::Outside(label) => outside::gets_it(&label),
                AgentStart::Off => "External agents are off.".to_string(),
            };
            ctx.say(flash);
        }
        Err(err) => ctx.fail(err),
    }
}

/// Puts the person's answer in the video's chat, and starts the agent again when its turn had
/// ended with the question still open: nobody would read the answer otherwise. `heard`: an agent
/// waits in a call and gets the answer there.
pub(super) async fn tell_answer(
    ctx: &mut CommandCtx<'_>,
    question: &DecisionTarget,
    said: &str,
    heard: bool,
) -> Result<(), String> {
    let project_id = question.project_id.as_str();
    let chat = ctx.service.chat();
    let found = chat.thread_for_project(ctx.service, project_id).await;
    let Some(thread) = found.map_err(|e| format!("Could not load chat thread: {e}"))? else {
        // An agent from outside asked, and reads the answer itself.
        return Ok(());
    };
    chat.append_user_message_at_rev(ctx.service, &thread.id, said, None)
        .map_err(|e| format!("Could not save chat message: {e}"))?;
    if heard || super::decisions::asked_from_outside(ctx.service, &thread, question).await {
        return Ok(());
    }
    let words = cecil_agent::turn_words::answered_message(said);
    if thread.state.is_alive() || chat.is_running(&thread.id) {
        // It may be writing its last words: what it does not hear any more starts its next turn.
        chat.tell_running_agent(&thread.id, &words);
        return Ok(());
    }
    let started = start_agent_run(ctx.service, ctx.rt, &thread, &words, ctx.queue, ctx.notify);
    let start = Box::pin(started).await?;
    ctx.state.note_agent_start(project_id, &start);
    Ok(())
}

/// Puts words the person typed while `question` waits in the video's chat, and gives them to the
/// agent. The question stays open: only the agent can tell an answer from a question back.
pub(super) async fn write_back(ctx: &mut CommandCtx<'_>, question: &DecisionTarget, said: &str) {
    let sent = give_words(ctx, question, said).await;
    ctx.sync().await;
    if let Err(why) = sent {
        ctx.fail(why);
    }
}

async fn give_words(
    ctx: &mut CommandCtx<'_>,
    question: &DecisionTarget,
    said: &str,
) -> Result<(), String> {
    let (service, project) = (ctx.service, question.project_id.as_str());
    let id = question.item_id.as_str();
    let failed = |e: cecil_agent::AgentError| format!("Could not send that: {e}");
    let chat = service.chat();
    let found = chat.thread_for_project(service, project).await;
    let thread = found.map_err(failed)?;
    if let Some(thread) = &thread {
        chat.append_user_message_at_rev(service, &thread.id, said, None)
            .map_err(failed)?;
    }
    let state = service.agent_state().read(project).await;
    let words =
        cecil_agent::stop_wait::wrote_message(&state.map_err(|e| failed(e.into()))?, id, said);
    let mut waits_in_call = super::decisions::agent_hears(service, project);
    if let Some(thread) = &thread {
        waits_in_call |= super::decisions::asked_from_outside(service, thread, question).await;
    }
    if let Some(thread) = thread.filter(|_| !waits_in_call) {
        let alive = thread.state.is_alive() || chat.is_running(&thread.id);
        if !alive {
            let started = start_agent_run(service, ctx.rt, &thread, &words, ctx.queue, ctx.notify);
            let start = Box::pin(started).await?;
            ctx.state.note_agent_start(project, &start);
            return Ok(());
        }
        if chat.tell_running_agent(&thread.id, &words) {
            return Ok(());
        }
    }
    // An agent in a call, one from outside, or one that hears nothing before its next call.
    let told = cecil_agent::stop_wait::person_wrote(service, project, id, said);
    told.await.map_err(failed)
}

/// Lets the agents that a restart of the app cut off go on, and opens the video they work on.
pub(super) async fn carry_on_after_restart(ctx: &mut CommandCtx<'_>) {
    let now = now_epoch_ms() as i64;
    for thread in ctx.service.chat().take_cut_off(now) {
        let Some(pid) = thread.project_id.clone() else {
            continue;
        };
        let words = cecil_agent::turn_words::CARRY_ON;
        let started = start_agent_run(ctx.service, ctx.rt, &thread, words, ctx.queue, ctx.notify);
        match Box::pin(started).await {
            Ok(start) => {
                ctx.state.note_agent_start(&pid, &start);
                ctx.tell(LiveEvent::OpenVideo(pid));
            }
            Err(why) => ctx.fail(why),
        }
    }
}

/// A message of the person, and what it points at.
#[derive(Default)]
pub(super) struct Outgoing<'a> {
    pub(super) text: &'a str,
    pub(super) frame_time: Option<f64>,
    pub(super) range: Option<(f64, f64)>,
    pub(super) spot: Option<(i64, i64)>,
    /// For the turn that runs now, not after it.
    pub(super) steer: bool,
    /// The pause of the camera from before this moment ends once the message is saved.
    pub(super) go_on: Option<Instant>,
    /// The right to send it, when it waited in the chat's queue. It leaves the queue only once it
    /// is saved in the chat, so a message that could not be sent still waits there. The right ends
    /// with that save: the turn it starts may take the next message at once.
    pub(super) claim: Option<QueuedClaim>,
}

impl<'a> Outgoing<'a> {
    pub(super) fn queued(item: &'a QueuedMessage, claim: QueuedClaim) -> Self {
        Self {
            text: &item.text,
            frame_time: item.frame_time_secs(),
            range: item.range_secs(),
            spot: item.spot,
            steer: false,
            go_on: None,
            claim: Some(claim),
        }
    }
}

/// How many helpers an agent may lead with these settings.
fn helpers_beside(settings: &cecil_schema::DashboardSettings) -> u8 {
    helpers::beside_leader(settings.compute.max_helper_agents)
}

/// Why a message did not reach the agent.
pub(super) struct Unsent {
    pub(super) why: String,
    /// The chat has the message all the same, so its words are not lost.
    pub(super) saved: bool,
}

impl From<String> for Unsent {
    fn from(why: String) -> Self {
        Self { why, saved: false }
    }
}

/// Tells the person why a new message was not sent, and gives its words back. The sync comes
/// first: it drops the row or the bubble the window showed before the engine had answered.
pub(super) async fn give_back(ctx: &mut CommandCtx<'_>, text: &str, unsent: Unsent) {
    ctx.sync().await;
    if !unsent.saved {
        ctx.tell(LiveEvent::MessageBack(text.to_string()));
    }
    ctx.fail(unsent.why);
}

pub(super) async fn send_chat_message_live(
    service: &AgentService,
    rt: &tokio::runtime::Handle,
    project_id: &str,
    message: Outgoing<'_>,
    queue: &Arc<Mutex<VecDeque<LiveEvent>>>,
    notify: &broadcast::Sender<()>,
) -> Result<(String, AgentStart), Unsent> {
    let Outgoing {
        text,
        frame_time,
        range,
        spot,
        steer,
        go_on,
        claim,
    } = message;
    // A pointed range starts where the message's time is.
    let frame_time = range.map(|(start, _)| start).or(frame_time);
    // A spot clicked on the frame: the message points at that 1x1 area of the scene.
    let area = spot.map(|(x, y)| json!({ "x": x, "y": y, "width": 1, "height": 1 }));
    // 1. If pinned to a frame timestamp, persist as a real frame-pinned note + store comment.
    let mut note_id: Option<String> = None;
    if let Some(t) = frame_time {
        let mut note = json!({
            "action": "add",
            "project": project_id,
            "text": helpers::without_swarm(text),
            "time": t,
            "author": "You",
            "comment": true,
        });
        if let Some((start, end)) = range {
            note["range"] = json!([start, end]);
        }
        if let (Some(area), Some((x, y))) = (&area, spot) {
            note["area"] = area.clone();
            note["point"] = json!({ "x": x, "y": y });
        }
        let added = ask_engine(service, ToolVerb::Notes, note, Some(project_id.to_string()))
            .await
            .map_err(|e| format!("Could not save your message: {e}"))?;
        note_id = added
            .data
            .get("note")
            .and_then(|n| n.get("id"))
            .and_then(Value::as_str)
            .map(ToString::to_string);
    }

    // 2. Ensure a persisted ChatThread exists for this project.
    let settings = service.dashboard_state().settings();
    let provider = ProviderKind::parse(&settings.agents.app).unwrap_or(ProviderKind::ClaudeCode);
    let mut thread = match service.chat().thread_for_project(service, project_id).await {
        Ok(Some(existing)) => existing,
        Ok(None) => service
            .chat()
            .create_thread(service, provider, Some(project_id))
            .await
            .map_err(|e| format!("Could not create chat thread: {e}"))?,
        Err(err) => return Err(format!("Could not load chat thread: {err}").into()),
    };

    let display_text = with_frame_tag(text, frame_time, range);
    let app = thread.routing.target_provider.unwrap_or(provider);
    let for_agent = helpers::told_agent(&display_text, helpers_beside(&settings));

    // Steering hands the message to the working agent, which keeps its place. An app that cannot
    // listen mid-turn is stopped, and its chat starts again with the message.
    let heard = steer && service.chat().tell_running_agent(&thread.id, &for_agent);
    let mut stopped = false;
    if steer && !heard {
        stopped = matches!(service.chat().cancel_run(service, &thread.id), Ok(true));
        if let Ok(Some(fresh)) = service.chat().load_thread(&thread.id) {
            thread = fresh;
        }
    }

    let project_rev = service
        .store()
        .get_project_readonly(project_id)
        .await
        .ok()
        .flatten()
        .map(|entry| entry.revision);
    let chat = service.chat();
    match claim {
        Some(claim) => chat.send_queued(service, claim, &display_text, project_rev),
        None => chat.append_user_message_at_rev(service, &thread.id, &display_text, project_rev),
    }
    .map_err(|e| format!("Could not save chat message: {e}"))?;

    // One outside the app that works on this video gets it, and no second agent starts beside it.
    let outside = outside::agent_on(service, &thread, project_id);

    // 3. Enqueue an inbox message so any connected external MCP/CLI agent sees it immediately.
    let inbox_text = match spot {
        Some((x, y)) => format!("{display_text} (pinned at {x},{y} on the frame)"),
        None => display_text.clone(),
    };
    let told = service
        .agent_state()
        .update(project_id, |st| {
            cecil_agent::nobody::person_is_here(st);
            let id = format!("M{}", st.inbox.len() + 1);
            // noteId lets the agent's next call mark the message as being worked on.
            let mut entry = json!({
                "id": id,
                "from": "You",
                "text": inbox_text,
                "time": frame_time,
                "range": range.map(|(start, end)| json!([start, end])),
                "area": area,
                "noteId": note_id,
            });
            if steer {
                entry["steer"] = json!(true);
            }
            if outside.is_some() {
                entry[outside::WAITS] = json!(true);
            }
            st.inbox.push(entry);
        })
        .await;
    if steer {
        service.person_spoke(project_id);
    }
    // The message ends the paused take. A camera that went on before it would film more of what the
    // person does not want.
    if let Some(sent) = go_on.filter(|_| told.is_ok())
        && let Err(error) = service.go_on_after(project_id, sent).await
    {
        push_event(queue, notify, LiveEvent::ErrorFlash(error.to_string()));
    }

    if heard {
        let label = app.label();
        let flash = format!("{label} has your message and is still working.");
        return Ok((flash, AgentStart::Started(label.to_string())));
    }

    // 4. Start the agent app's turn on this message, when it can run here.
    let prompt = if stopped {
        cecil_agent::turn_words::restart_message(&for_agent)
    } else {
        for_agent
    };
    let start = match outside {
        Some(label) if told.is_ok() => {
            outside::answer_if_unread(service, rt, project_id, queue, notify);
            AgentStart::Outside(label)
        }
        _ => start_agent_run(service, rt, &thread, &prompt, queue, notify)
            .await
            .map_err(|why| Unsent { why, saved: true })?,
    };
    let flash = match (&start, frame_time, steer) {
        (AgentStart::Started(_), _, true) => {
            "Stopping what I'm doing to read this now.".to_string()
        }
        (AgentStart::Started(label), _, false) => format!("Sent to {label}."),
        (AgentStart::Outside(label), _, _) => outside::gets_it(label),
        (AgentStart::Missing(label), _, _) => format!("{label} is not set up on this Mac."),
        (AgentStart::Off, _, true) => "Message saved for Agent.".to_string(),
        (AgentStart::Off, Some(t), false) => format!("Message saved at {}.", format_moment(t)),
        (AgentStart::Off, None, false) => "Message saved for Agent.".to_string(),
    };
    Ok((flash, start))
}

/// Queue a prompt to run automatically once the chat agent's turn finishes. Without such a turn it
/// goes right away: only the end of a turn sends the queue, so behind anyone else at work (a team,
/// an agent of another app) it would wait for good.
async fn queue_chat_message_live(
    service: &AgentService,
    rt: &tokio::runtime::Handle,
    project_id: &str,
    message: Outgoing<'_>,
    queue: &Arc<Mutex<VecDeque<LiveEvent>>>,
    notify: &broadcast::Sender<()>,
) -> Result<(String, Option<AgentStart>), Unsent> {
    let settings = service.dashboard_state().settings();
    let provider = ProviderKind::parse(&settings.agents.app).unwrap_or(ProviderKind::ClaudeCode);
    let thread = match service.chat().thread_for_project(service, project_id).await {
        Ok(Some(existing)) => existing,
        Ok(None) => service
            .chat()
            .create_thread(service, provider, Some(project_id))
            .await
            .map_err(|e| format!("Could not create chat thread: {e}"))?,
        Err(err) => return Err(format!("Could not load chat thread: {err}").into()),
    };
    let has_turn = thread.state.is_alive() || service.chat().is_running(&thread.id);
    if !has_turn {
        let (flash, start) =
            send_chat_message_live(service, rt, project_id, message, queue, notify).await?;
        return Ok((flash, Some(start)));
    }
    service
        .chat()
        .enqueue_message(
            service,
            &thread.id,
            message.text,
            message.frame_time,
            message.range,
            message.spot,
        )
        .map_err(|e| format!("Could not queue message: {e}"))?;
    Ok((
        "I'll read this once I finish what I'm doing.".to_string(),
        None,
    ))
}

/// What happened to the agent app when a message was sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum AgentStart {
    /// A turn runs in the agent app (its name).
    Started(String),
    /// The agent app (its name) was not found on this Mac, so nothing works on the message yet.
    Missing(String),
    /// An agent outside the app (its name) works on the video, and gets the message with its next call.
    Outside(String),
    /// Outside agents are switched off: an agent connected to cecil reads the message itself.
    Off,
}

/// Starts a background turn of the chosen agent app on `prompt`, streaming into the chat. A side
/// chat runs its own agent, which only looks.
/// The app is looked up across the login shell's PATH and common tool folders, because an app
/// opened from Finder gets only `/usr/bin:/bin:/usr/sbin:/sbin`.
pub(super) fn start_agent_run<'a>(
    service: &'a AgentService,
    rt: &'a tokio::runtime::Handle,
    thread: &'a cecil_agent::chat::ChatThread,
    prompt: &'a str,
    queue: &'a Arc<Mutex<VecDeque<LiveEvent>>>,
    notify: &'a broadcast::Sender<()>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<AgentStart, String>> + Send + 'a>> {
    Box::pin(async move {
        if service.config().no_outside || cecil_platform::is_outside_blocked() {
            return Ok(AgentStart::Off);
        }
        let settings = service.dashboard_state().settings();
        let side_chat = thread.side.is_some();
        let (chats, chosen) = if side_chat {
            (service.side_chats(), thread.side_agent(&settings.agents))
        } else {
            let provider = ProviderKind::parse(&settings.agents.app);
            let app = thread.routing.target_provider.or(provider);
            let app = app.unwrap_or(ProviderKind::ClaudeCode);
            let chosen = AgentChoice {
                app,
                model: settings.agents.models.get(app.as_str()).cloned(),
                effort: settings.agents.efforts.get(app.as_str()).cloned(),
            };
            (service.chat(), chosen)
        };
        let target_provider = chosen.app;
        let agent_env = service.ready_probe().effective_env().await;
        let Some(program) = cecil_agent::ready::find_provider(target_provider, &agent_env) else {
            return Ok(AgentStart::Missing(target_provider.label().to_string()));
        };
        // An agent without a session remembers nothing.
        let prompt_owned = if side_chat {
            let project = thread.project_id.as_deref().unwrap_or_default();
            let main = service.chat().thread_for_project(service, project).await;
            let main = main.map_err(|e| format!("Could not read the main chat: {e}"))?;
            chats
                .side_prompt(&thread.id, target_provider, main.as_ref(), prompt)
                .map_err(|e| format!("Could not save the side chat: {e}"))?
        } else {
            // The saved chat, not `thread`: a message that was just sent is in it.
            let saved = chats.load_thread(&thread.id).ok().flatten();
            saved
                .and_then(|saved| cecil_agent::chat::with_conversation(&saved, prompt))
                .unwrap_or_else(|| prompt.to_string())
        };
        let session = match chats.load_thread(&thread.id) {
            Ok(Some(saved)) if side_chat => saved.session,
            _ => thread.session.clone(),
        };
        let (run_id, cancel_rx) = chats
            .start_run_tracked(service, &thread.id)
            .map_err(|e| format!("Could not start agent turn: {e}"))?;
        let mut messages = chats.open_messages(&thread.id, run_id, target_provider);

        let chat_dir = chats.thread_folder(&thread.id);
        let work_dir = chat_dir.join("work");
        let cecil_bin = std::env::current_exe()
            .ok()
            .and_then(|p| p.to_str().map(ToString::to_string))
            .unwrap_or_else(|| "cecil".to_string());
        let model_cache = ModelCache::load(&ModelCache::path_in(&service.config().data_dir));
        let saved_model = chosen.model.as_deref();
        let launch = model_cache.launch(target_provider, saved_model, chosen.effort.as_deref());
        let watches_video =
            model_cache.watches_video(target_provider, launch.model.as_deref(), saved_model);

        let config = ProviderConfig {
            kind: target_provider,
            program,
            cwd: work_dir,
            folder: chat_dir,
            mcp: McpServerSpec {
                command: cecil_bin,
                args: agent_mcp_args(&service.config().data_dir, agent_env.get("HOME")),
                env: std::collections::BTreeMap::new(),
            },
            session,
            // The chosen model and effort while the app still lists them; otherwise its own.
            model: launch.model,
            effort: launch.effort,
            tools: match settings.agents.tools {
                cecil_schema::AgentTools::Read => ProviderToolsMode::Read,
                cecil_schema::AgentTools::Cecil => ProviderToolsMode::CecilOnly,
            },
            stream: true,
            watches_video,
            side_chat,
            helpers: match side_chat {
                true => 0,
                false => helpers_beside(&settings),
            },
            given: None,
            env_overrides: agent_process_env(&service.config().data_dir, &agent_env),
        };

        let svc_bg = service.clone();
        let rt_bg = rt.clone();
        let (queue_bg, notify_bg) = (Arc::clone(queue), notify.clone());
        let thread_id = thread.id.clone();
        let usage_project = thread.project_id.clone();
        let chats = Arc::clone(chats);
        rt.spawn(async move {
            let mut ended_cleanly = false;
            let outcome = run_provider_turn(
                &config,
                &prompt_owned,
                |ev| {
                    (svc_bg.usage()).from_run(config.kind, usage_project.as_deref(), &ev);
                    let is_ok_end = matches!(ev, ChatStreamEvent::End { ok: true, .. });
                    if let Ok(applied) =
                        chats.apply_provider_event_for_run(&svc_bg, &thread_id, run_id, &ev)
                        && applied
                        && is_ok_end
                    {
                        ended_cleanly = true;
                    }
                    helper_message::after(
                        &ev,
                        &rt_bg,
                        &svc_bg,
                        usage_project.as_deref(),
                        &thread_id,
                    );
                },
                cancel_rx,
                &mut messages,
            )
            .await;
            svc_bg.helpers_ended(&thread_id);
            match outcome {
                Ok(result) => {
                    // Guard against providers that exit cleanly without emitting an End event.
                    if result.ok
                        && !result.cancelled
                        && !ended_cleanly
                        && chats.is_active_run(&thread_id, run_id)
                        && let Ok(Some(_)) = chats.finish_run_for_run(
                            &svc_bg,
                            &thread_id,
                            run_id,
                            true,
                            (!result.text.is_empty()).then_some(result.text.as_str()),
                            None,
                        )
                    {
                        ended_cleanly = true;
                    }
                    if result.cancelled {
                        ended_cleanly = false;
                    }
                }
                Err(err) => {
                    ended_cleanly = false;
                    let _ = chats.finish_run_for_run(
                        &svc_bg,
                        &thread_id,
                        run_id,
                        false,
                        None,
                        Some(&err.to_string()),
                    );
                }
            }
            // A message that arrived just as the turn ended was not read: it gets the next turn.
            let mut missed = cecil_agent::live_words::missed(&mut messages);
            if ended_cleanly && !chats.is_running(&thread_id) {
                match helper_message::left(&svc_bg, usage_project.as_deref()).await {
                    Ok(unread) => missed.extend(unread),
                    Err(why) => {
                        push_event(
                            &queue_bg,
                            &notify_bg,
                            LiveEvent::ErrorFlash(why.to_string()),
                        );
                    }
                }
            }
            if ended_cleanly
                && !missed.is_empty()
                && !chats.is_running(&thread_id)
                && let Ok(Some(thread)) = chats.load_thread(&thread_id)
            {
                let missed = missed.join("\n\n");
                let again =
                    start_agent_run(&svc_bg, &rt_bg, &thread, &missed, &queue_bg, &notify_bg).await;
                if let Err(why) = again {
                    push_event(&queue_bg, &notify_bg, LiveEvent::ErrorFlash(why));
                }
                return;
            }
            // Auto-drain the next queued prompt only after a clean, uncancelled completion.
            if ended_cleanly && !side_chat {
                waiting::send_next_queued(&svc_bg, &rt_bg, &thread_id, &queue_bg, &notify_bg).await;
            }
        });
        Ok(AgentStart::Started(target_provider.label().to_string()))
    })
}

/// `text` with the moment or stretch of the video it is about in front.
pub(crate) fn with_frame_tag(
    text: &str,
    frame_time: Option<f64>,
    range: Option<(f64, f64)>,
) -> String {
    match (range, frame_time) {
        (Some((start, end)), _) => format!("[from {start:.1} to {end:.1} s] {text}"),
        (None, Some(t)) => format!("[{}] {text}", format_moment(t)),
        (None, None) => text.to_string(),
    }
}

/// Removes a leading frame timestamp or range tag added when a note was pinned.
fn strip_frame_tag(text: &str) -> String {
    if let Some(rest) = text.strip_prefix("[from ")
        && let Some((_, tail)) = rest.split_once(" s] ")
    {
        return tail.to_string();
    }
    if let Some(rest) = text.strip_prefix('[')
        && let Some((tag, tail)) = rest.split_once("] ")
        && !tag.is_empty()
        && tag
            .chars()
            .all(|c| c.is_ascii_digit() || c == ':' || c == '.')
    {
        return tail.to_string();
    }
    text.to_string()
}

pub(super) async fn rewind(
    ctx: &mut CommandCtx<'_>,
    message_id: &str,
    scope: crate::state::RewindScope,
) {
    use crate::state::RewindScope;

    let Some(pid) = ctx.service.current_project().read() else {
        ctx.fail("No open project to rewind.".to_string());
        return;
    };
    let thread = match ctx
        .service
        .chat()
        .thread_for_project(ctx.service, &pid)
        .await
    {
        Ok(Some(thread)) => thread,
        Ok(None) => {
            ctx.fail("No chat history to rewind.".to_string());
            return;
        }
        Err(err) => {
            ctx.fail(format!("Could not load chat history: {err}"));
            return;
        }
    };
    let Some(target_msg) = thread.messages.iter().find(|m| m.id == message_id).cloned() else {
        ctx.fail("That message isn't in this chat anymore.".to_string());
        return;
    };
    if target_msg.role != ChatRole::User || target_msg.terminal.is_some() {
        ctx.fail("You can only go back to a message you wrote.".to_string());
        return;
    }

    let _ = ctx.service.chat().cancel_run(ctx.service, &thread.id);

    let restore_video = matches!(scope, RewindScope::VideoAndChat | RewindScope::VideoOnly);
    let rewind_chat = matches!(scope, RewindScope::VideoAndChat | RewindScope::ChatOnly);

    if restore_video {
        let Some(target_rev) = target_msg.project_rev else {
            ctx.fail("No version of the video is saved for that older message.".to_string());
            return;
        };
        let current_rev = ctx
            .service
            .store()
            .get_project_readonly(&pid)
            .await
            .ok()
            .flatten()
            .map(|e| e.revision);
        if current_rev != Some(target_rev)
            && let Err(err) = ask_engine(
                ctx.service,
                ToolVerb::History,
                json!({ "action": "restore", "project": pid, "rev": target_rev }),
                Some(pid.clone()),
            )
            .await
        {
            ctx.fail(format!("Could not restore video: {err}"));
            return;
        }
    }

    let mut draft_to_restore: Option<String> = None;
    if rewind_chat {
        match ctx
            .service
            .chat()
            .rewind_to_message(ctx.service, &thread.id, message_id)
        {
            Ok(removed) => {
                draft_to_restore = Some(strip_frame_tag(&removed.text));
                let _ = ctx
                    .service
                    .agent_state()
                    .update(&pid, |st| st.inbox.clear())
                    .await;
            }
            Err(err) => {
                ctx.fail(format!("Could not rewind chat: {err}"));
                return;
            }
        }
    }

    ctx.sync().await;
    if let Some(draft) = draft_to_restore {
        ctx.tell(LiveEvent::RestoreDraft(draft));
    }
    let flash = match scope {
        RewindScope::VideoAndChat => "Rewound video and chat.",
        RewindScope::VideoOnly => "Restored video to that point.",
        RewindScope::ChatOnly => "Rewound chat.",
    };
    ctx.say(flash.to_string());
}

#[cfg(test)]
mod tests {
    use super::super::tests::TempDir;
    use super::*;

    #[tokio::test]
    async fn rewind_chat_live_supports_chat_only_video_only_and_video_and_chat() {
        use crate::state::RewindScope;
        let temp = TempDir::new("rewind-live");
        let service =
            AgentService::open(cecil_agent::ServiceConfig::new(&temp.path)).expect("open service");
        let mut bridge_state = BridgeRuntimeState::new();
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let (notify, _) = broadcast::channel(16);
        let rt = tokio::runtime::Handle::current();

        let created = service
            .call(
                ToolVerb::Project,
                json!({ "action": "create", "name": "Rewind Test", "width": 1920, "height": 1080 }),
                desktop_caller(None),
            )
            .await
            .expect("create project");
        let pid = created.data["project"].as_str().unwrap().to_string();
        let rev1 = service
            .store()
            .get_project_readonly(&pid)
            .await
            .unwrap()
            .unwrap()
            .revision;
        let thread = service
            .chat()
            .create_thread(&service, ProviderKind::ClaudeCode, Some(&pid))
            .await
            .expect("create thread");
        let m1 = service
            .chat()
            .append_user_message_at_rev(&service, &thread.id, "[0:05] First note", Some(rev1))
            .expect("m1");
        service
            .chat()
            .append_agent_message(&service, &thread.id, "Reply 1", None, None, Vec::new())
            .expect("a1");

        // Make an edit so the project moves to rev2.
        service
            .call(
                ToolVerb::Edit,
                json!({
                    "project": pid,
                    "ops": [{ "op": "update_project", "properties": { "name": "Renamed v2" } }]
                }),
                desktop_caller(Some(pid.clone())),
            )
            .await
            .expect("edit project");
        let rev2 = service
            .store()
            .get_project_readonly(&pid)
            .await
            .unwrap()
            .unwrap()
            .revision;
        assert_ne!(rev1, rev2);

        let m2 = service
            .chat()
            .append_user_message_at_rev(&service, &thread.id, "Second note", Some(rev2))
            .expect("m2");

        // 1. ChatOnly: truncates chat at m2, keeps project name "Renamed v2", restores draft.
        rewind(
            &mut CommandCtx {
                service: &service,
                rt: &rt,
                state: &mut bridge_state,
                queue: &queue,
                notify: &notify,
            },
            &m2.id,
            RewindScope::ChatOnly,
        )
        .await;
        let doc = service
            .store()
            .get_project_readonly(&pid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(doc.document.name, "Renamed v2");
        let reloaded = service.chat().load_thread(&thread.id).unwrap().unwrap();
        assert_eq!(reloaded.messages.len(), 2);
        let events: Vec<LiveEvent> = queue.lock().unwrap().drain(..).collect();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, LiveEvent::RestoreDraft(t) if t == "Second note"))
        );

        // 2. VideoOnly: restores video to rev1, keeps m1 + a1 in chat.
        rewind(
            &mut CommandCtx {
                service: &service,
                rt: &rt,
                state: &mut bridge_state,
                queue: &queue,
                notify: &notify,
            },
            &m1.id,
            RewindScope::VideoOnly,
        )
        .await;
        let doc = service
            .store()
            .get_project_readonly(&pid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(doc.document.name, "Rewind Test");
        let reloaded = service.chat().load_thread(&thread.id).unwrap().unwrap();
        assert_eq!(reloaded.messages.len(), 2);

        // 3. Edit again, then VideoAndChat back to m1: restores video AND truncates chat + strips tag.
        service
            .call(
                ToolVerb::Edit,
                json!({
                    "project": pid,
                    "ops": [{ "op": "update_project", "properties": { "name": "Renamed v3" } }]
                }),
                desktop_caller(Some(pid.clone())),
            )
            .await
            .expect("edit project again");
        queue.lock().unwrap().clear();
        rewind(
            &mut CommandCtx {
                service: &service,
                rt: &rt,
                state: &mut bridge_state,
                queue: &queue,
                notify: &notify,
            },
            &m1.id,
            RewindScope::VideoAndChat,
        )
        .await;
        let doc = service
            .store()
            .get_project_readonly(&pid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(doc.document.name, "Rewind Test");
        let reloaded = service.chat().load_thread(&thread.id).unwrap().unwrap();
        assert!(reloaded.messages.is_empty());
        let events: Vec<LiveEvent> = queue.lock().unwrap().drain(..).collect();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, LiveEvent::RestoreDraft(t) if t == "First note"))
        );
    }

    #[tokio::test]
    async fn queue_steer_promote_and_remove_live_commands_work_end_to_end() {
        let temp = TempDir::new("queue-steer-live");
        let mut cfg = cecil_agent::ServiceConfig::new(&temp.path);
        cfg.no_outside = true;
        let service = AgentService::open(cfg).expect("open service");
        let mut bridge_state = BridgeRuntimeState::new();
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let (notify, _) = broadcast::channel(16);
        let rt = tokio::runtime::Handle::current();

        let created = service
            .call(
                ToolVerb::Project,
                json!({ "action": "create", "name": "Queue Test", "width": 1920, "height": 1080 }),
                desktop_caller(None),
            )
            .await
            .expect("create project");
        let pid = created.data["project"].as_str().unwrap().to_string();
        let thread = service
            .chat()
            .create_thread(&service, ProviderKind::ClaudeCode, Some(&pid))
            .await
            .expect("create thread");

        // Start an active run so QueueChat holds prompts instead of sending immediately.
        let _run0 = service
            .chat()
            .start_run_tracked(&service, &thread.id)
            .expect("start run 1");

        handle_ui_command(
            &service,
            &rt,
            UiCommand::QueueChat {
                text: "tighten intro pacing".to_string(),
                frame_time: Some(2.0),
                range: None,
                spot: None,
            },
            &mut bridge_state,
            &queue,
            &notify,
        )
        .await;
        handle_ui_command(
            &service,
            &rt,
            UiCommand::QueueChat {
                text: "boost bass on drop".to_string(),
                frame_time: None,
                range: None,
                spot: None,
            },
            &mut bridge_state,
            &queue,
            &notify,
        )
        .await;

        let (snap, _) = build_workspace_snapshot(&service).await;
        assert_eq!(snap.queued_messages.len(), 2);
        assert_eq!(snap.queued_messages[0].text, "tighten intro pacing");
        assert_eq!(snap.queued_messages[0].frame_time_secs, Some(2.0));
        assert_eq!(snap.queued_messages[1].text, "boost bass on drop");
        // Queued prompts must not leak into agent_state.inbox while waiting.
        let agent_st = service.agent_state().read(&pid).await.unwrap();
        assert!(agent_st.inbox.is_empty());

        // The second one goes first, gets other words, and goes back.
        let second_id = snap.queued_messages[1].id.clone();
        let edits = [
            UiCommand::MoveQueuedChat {
                queued_id: second_id.clone(),
                to: 0,
            },
            UiCommand::HoldQueuedChat {
                queued_id: second_id.clone(),
            },
            UiCommand::ReleaseQueuedChat {
                text: Some("more bass on the drop".to_string()),
            },
        ];
        for edit in edits {
            handle_ui_command(&service, &rt, edit, &mut bridge_state, &queue, &notify).await;
        }
        let (edited, _) = build_workspace_snapshot(&service).await;
        assert_eq!(edited.queued_messages[0].text, "more bass on the drop");
        assert_eq!(edited.queued_messages[1].text, "tighten intro pacing");

        // Remove the second queued prompt.
        handle_ui_command(
            &service,
            &rt,
            UiCommand::RemoveQueuedChat {
                queued_id: second_id,
            },
            &mut bridge_state,
            &queue,
            &notify,
        )
        .await;
        let (snap_after_remove, _) = build_workspace_snapshot(&service).await;
        assert_eq!(snap_after_remove.queued_messages.len(), 1);

        // An agent that can listen mid-turn gets the message and keeps running.
        let (run_live, mut cancel_live) = service
            .chat()
            .start_run_tracked(&service, &thread.id)
            .expect("start live run");
        let mut notes = service
            .chat()
            .open_messages(&thread.id, run_live, ProviderKind::Agy);
        handle_ui_command(
            &service,
            &rt,
            UiCommand::SteerChat {
                text: "warmer light".to_string(),
                frame_time: None,
                range: None,
                spot: None,
                go_on: None,
            },
            &mut bridge_state,
            &queue,
            &notify,
        )
        .await;
        assert_eq!(
            notes
                .try_recv()
                .ok()
                .and_then(|word| word.message())
                .as_deref(),
            Some("warmer light")
        );
        assert!(!*cancel_live.borrow_and_update());
        assert!(service.chat().is_active_run(&thread.id, run_live));
        // A message for another app is not handed to this one.
        assert!(
            !service
                .chat()
                .tell_running_agent(&thread.id, "@codex take over")
        );
        let (_run1, mut cancel1) = service
            .chat()
            .start_run_tracked(&service, &thread.id)
            .expect("start run without an ear");

        // Steer immediately cancels run 1, appends to chat + inbox with steer=true, and keeps queue intact.
        handle_ui_command(
            &service,
            &rt,
            UiCommand::SteerChat {
                text: "use high contrast black and white".to_string(),
                frame_time: None,
                range: None,
                spot: None,
                go_on: None,
            },
            &mut bridge_state,
            &queue,
            &notify,
        )
        .await;
        assert!(*cancel1.borrow_and_update());
        let agent_st = service.agent_state().read(&pid).await.unwrap();
        assert_eq!(agent_st.inbox.len(), 2);
        assert_eq!(agent_st.inbox[1]["steer"], json!(true));
        let (snap_after_steer, _) = build_workspace_snapshot(&service).await;
        assert_eq!(snap_after_steer.queued_messages.len(), 1);
        assert!(
            snap_after_steer
                .chat_messages
                .iter()
                .any(|m| m.text.contains("high contrast black and white"))
        );

        // Promote the remaining queued prompt immediately.
        let first_id = snap_after_steer.queued_messages[0].id.clone();
        handle_ui_command(
            &service,
            &rt,
            UiCommand::SendQueuedChatNow {
                queued_id: first_id,
            },
            &mut bridge_state,
            &queue,
            &notify,
        )
        .await;
        let (snap_after_promote, _) = build_workspace_snapshot(&service).await;
        assert!(snap_after_promote.queued_messages.is_empty());
        assert!(
            snap_after_promote
                .chat_messages
                .iter()
                .any(|m| m.text.contains("tighten intro pacing"))
        );

        // QueueChat when idle falls through and sends immediately so nothing gets stranded.
        handle_ui_command(
            &service,
            &rt,
            UiCommand::QueueChat {
                text: "export preview".to_string(),
                frame_time: None,
                range: None,
                spot: None,
            },
            &mut bridge_state,
            &queue,
            &notify,
        )
        .await;
        let (snap_idle, _) = build_workspace_snapshot(&service).await;
        assert!(snap_idle.queued_messages.is_empty());
        assert!(
            snap_idle
                .chat_messages
                .iter()
                .any(|m| m.text.contains("export preview"))
        );
    }
}
