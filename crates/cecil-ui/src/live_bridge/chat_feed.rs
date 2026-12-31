//! The chat's feed: the messages, each with the steps taken after it.

use cecil_agent::crew::CrewCall;

use super::*;

/// The project's finished calls after `after_ms` and up to `until_ms`, oldest first. A refused edit
/// saved nothing: once the same agent tried again, it is left out.
pub(super) fn call_steps(
    calls: &[CrewCall],
    project_id: &str,
    after_ms: Option<i64>,
    until_ms: Option<i64>,
) -> Vec<WorkStep> {
    let on_project = |c: &&CrewCall| c.project_id.as_deref() == Some(project_id);
    let edits = |c: &&CrewCall| on_project(c) && c.verb == "edit";
    let tried_again = |at: usize| {
        let mut later = calls[at + 1..].iter().filter(edits);
        later.any(|c| c.agent_id == calls[at].agent_id)
    };
    (calls.iter().enumerate())
        .filter(|(_, c)| on_project(c))
        .filter(|(at, c)| c.ok || c.verb != "edit" || !tried_again(*at))
        .map(|(_, c)| call_step(c))
        .filter(|s| {
            let at = s.at_ms.unwrap_or(0);
            after_ms.is_none_or(|a| at >= a) && until_ms.is_none_or(|u| at <= u)
        })
        .collect()
}

/// A cecil call that was saved with the chat, once cecil's own record of it (`calls`, the newest
/// of every agent since the app started) is gone.
fn forgotten_cecil_step(
    call: &cecil_agent::chat::ToolCallSummary,
    calls: &[CrewCall],
) -> Option<WorkStep> {
    let verb = cecil_verb(&call.name)?;
    let at_ms = iso_ms(call.finished_at.as_deref()?)?;
    let oldest = calls.first().and_then(|kept| iso_ms(&kept.at));
    oldest
        .is_none_or(|oldest| at_ms < oldest)
        .then(|| WorkStep {
            summary: tool_words(verb),
            done: true,
            detail: call.summary.clone().unwrap_or_default(),
            failed: call.status == "failed",
            at_ms: Some(at_ms),
            ..Default::default()
        })
}

/// The chat's messages with their steps, the words on their way, and the notes pinned on a frame.
pub(super) fn project_chat_messages(
    thread: Option<&cecil_agent::chat::ChatThread>,
    agent_state: &AgentState,
    calls: &[CrewCall],
    project_id: &str,
    can_change: bool,
) -> Vec<ChatMessage> {
    let mut out = Vec::new();
    let questions = cecil_agent::quick_questions::asked(agent_state);
    if let Some(t) = thread {
        for (i, m) in t.messages.iter().enumerate() {
            let is_user = m.role == ChatRole::User;
            // Agent apps start a reply after a step with empty lines.
            let words = m.text.trim();
            let said = match is_user {
                true => quick_answers::said_as(&questions, words, can_change),
                false => quick_answers::Said::Typed,
            };
            let (text, answers) = match said {
                quick_answers::Said::Typed => (words.to_string(), None),
                quick_answers::Said::Answer(answer, asked) => (answer, Some(asked)),
                quick_answers::Said::Gone => continue,
            };
            let sender = if is_user {
                "You".to_string()
            } else {
                m.agent_name
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "Agent".to_string())
            };
            // A message has the steps taken after it, up to the next one. The newest of a running
            // turn has none yet: the live list under the feed shows them.
            let until_ms = match t.messages.get(i + 1) {
                Some(next) => iso_ms(&next.at),
                None if m.terminal.is_some() => Some(i64::MAX),
                None if t.state.is_alive() => None,
                None => iso_ms(&t.updated_at),
            };
            let mut work_steps = Vec::new();
            if let Some(until) = until_ms {
                work_steps = call_steps(calls, project_id, iso_ms(&m.at), Some(until));
                work_steps.extend(m.tool_calls.iter().filter_map(|call| {
                    provider_step(call).or_else(|| forgotten_cecil_step(call, calls))
                }));
                work_steps.sort_by_key(|s| s.at_ms.unwrap_or(0));
            }
            out.push(ChatMessage {
                id: m.id.clone(),
                sender,
                is_user,
                text,
                timestamp_label: format_iso_hhmm(&m.at),
                at_ms: iso_ms(&m.at),
                frame_time_secs: None,
                is_about_frame: false,
                earlier_steps: until_ms.map_or(0, |_| m.earlier_calls as usize),
                work_steps,
                project_rev: m.project_rev,
                answers,
                terminal: (m.terminal.as_ref()).map(|from| from.app.label().to_string()),
            });
        }
        if t.state.is_alive() && !t.streaming_words.trim().is_empty() {
            out.push(ChatMessage {
                id: "streaming".to_string(),
                sender: "Agent".to_string(),
                is_user: false,
                text: t.streaming_words.trim().to_string(),
                timestamp_label: "Now".to_string(),
                at_ms: None,
                frame_time_secs: None,
                is_about_frame: false,
                // The live step list under the feed shows the running call.
                work_steps: Vec::new(),
                earlier_steps: 0,
                project_rev: None,
                answers: None,
                terminal: None,
            });
        }
    }

    // Merge frame-pinned notes that are not already represented in the chat thread.
    for note in &agent_state.notes {
        let Some(frame_time) = note.get("time").and_then(Value::as_f64) else {
            continue;
        };
        let id = note
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("note")
            .to_string();
        let text = note
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let author = note
            .get("author")
            .and_then(Value::as_str)
            .unwrap_or("You")
            .to_string();
        let created = note.get("createdAt").and_then(Value::as_str).unwrap_or("");
        let tagged = format!("[{}] {}", format_moment(frame_time), text);
        if let Some(existing) = out.iter_mut().find(|m| m.text == tagged) {
            existing.frame_time_secs = Some(frame_time);
            existing.is_about_frame = true;
            existing.text = text;
            continue;
        }
        out.push(ChatMessage {
            id: format!("note-{id}"),
            sender: author.clone(),
            is_user: author.eq_ignore_ascii_case("you"),
            text,
            timestamp_label: format_iso_hhmm(created),
            at_ms: iso_ms(created),
            frame_time_secs: Some(frame_time),
            is_about_frame: true,
            work_steps: Vec::new(),
            earlier_steps: 0,
            project_rev: None,
            answers: None,
            terminal: None,
        });
    }

    out
}
