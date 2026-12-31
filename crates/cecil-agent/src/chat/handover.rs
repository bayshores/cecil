//! What an agent that remembers nothing gets of the chat so far: after a switch to another agent
//! app, after a rewind, or after a session was lost. One that remembers gets only what was said to
//! another agent in a terminal meanwhile.

use super::{ChatMessage, ChatRole, ChatThread, truncate_utf8};

/// The most text handed over, about 6,000 tokens.
const HANDOVER_BYTES: usize = 24_000;
/// The most of one message, so that a long one does not push all others out.
const ONE_MESSAGE_BYTES: usize = 4_000;

/// `prompt` with the conversation so far in front, for a chat without a session. With one it is
/// what was said in a terminal since the agent's last words. `None` when there is nothing to tell.
///
/// The first request always goes along, then the newest messages that fit. A message at the end
/// that `prompt` already holds is the one being sent now, and is not said twice.
pub fn with_conversation(thread: &ChatThread, prompt: &str) -> Option<String> {
    if thread.session.is_some() {
        let own = |m: &ChatMessage| m.role == ChatRole::Agent && m.terminal.is_none();
        let since = thread.messages.iter().rposition(own).map_or(0, |at| at + 1);
        let there = thread.messages[since..].iter();
        let there: Vec<_> = there.filter(|m| m.terminal.is_some()).cloned().collect();
        let said = so_far(&there, HANDOVER_BYTES)?;
        return Some(format!(
            "Since your last answer the person worked on this video with another agent, in a \
             terminal. This was said there, oldest first:\n\n{said}\n\nCheck the project's \
             current state before you change anything. Now:\n\n{prompt}"
        ));
    }
    let mut messages = &thread.messages[..];
    while let Some((last, earlier)) = messages.split_last()
        && last.role == ChatRole::User
        && prompt.contains(last.text.trim())
    {
        messages = earlier;
    }
    let said = so_far(messages, HANDOVER_BYTES)?;
    Some(format!(
        "You take over this chat and have not seen it before. This was said so far, oldest \
         first:\n\n{said}\n\nCheck the project's current state before you change anything, and do \
         not ask again what is answered above. Now:\n\n{prompt}"
    ))
}

/// The first of `messages` and the newest ones that fit in `most` bytes, oldest first. `None` when
/// nothing was said.
pub(super) fn so_far(messages: &[ChatMessage], most: usize) -> Option<String> {
    let said: Vec<&ChatMessage> = messages
        .iter()
        .filter(|m| m.role != ChatRole::System && !m.text.trim().is_empty())
        .collect();
    let (first, later) = said.split_first()?;
    let first = line(first);
    let mut room = most.saturating_sub(first.len());
    let mut newest: Vec<String> = Vec::new();
    for message in later.iter().rev() {
        let line = line(message);
        if line.len() > room {
            break;
        }
        room -= line.len();
        newest.push(line);
    }
    let left_out = later.len() - newest.len();
    let gap = (left_out > 0).then(|| format!("({left_out} messages in between are left out.)"));
    let lines: Vec<String> = std::iter::once(first)
        .chain(gap)
        .chain(newest.into_iter().rev())
        .collect();
    Some(lines.join("\n\n"))
}

fn line(message: &ChatMessage) -> String {
    let who = match message.role {
        ChatRole::User => "Person",
        ChatRole::Agent | ChatRole::System => "Agent",
    };
    let text = message.text.trim();
    let kept = truncate_utf8(text, ONE_MESSAGE_BYTES);
    let cut = if kept.len() < text.len() {
        " [...]"
    } else {
        ""
    };
    format!("{who}: {kept}{cut}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::ChatManager;
    use crate::providers::ProviderKind;
    use crate::types::ServiceConfig;

    #[tokio::test]
    async fn an_agent_without_a_session_gets_the_first_request_and_the_newest_messages() {
        let dir = std::env::temp_dir().join(format!("cecil-handover-{}", uuid::Uuid::new_v4()));
        let svc = crate::AgentService::open(ServiceConfig::new(&dir)).expect("open service");
        let chats = ChatManager::new(&dir);
        let created = chats.create_thread(&svc, ProviderKind::ClaudeCode, None);
        let mut thread = created.await.expect("a chat");
        thread.add_message(ChatRole::User, "Make a bell film");
        assert_eq!(with_conversation(&thread, "Make a bell film"), None);

        thread.add_message(ChatRole::Agent, "It rings at dawn.");
        thread.add_message(ChatRole::System, "Switched to Codex.");
        thread.add_message(ChatRole::User, "Make it blue");
        let asked = with_conversation(&thread, "[0:02] Make it blue").expect("a handover");
        assert!(asked.contains("Person: Make a bell film\n\nAgent: It rings at dawn."));
        assert!(!asked.contains("Switched to"), "{asked}");
        assert_eq!(asked.matches("Make it blue").count(), 1, "{asked}");
        assert!(asked.ends_with("[0:02] Make it blue"));

        for n in 0..20 {
            thread.add_message(ChatRole::Agent, &format!("step {n} {}", "x".repeat(5_000)));
        }
        let long = with_conversation(&thread, "Go on").expect("a handover");
        assert!(long.len() < HANDOVER_BYTES + 1_000, "{}", long.len());
        assert!(long.contains("Make a bell film") && long.contains("step 19 "));
        assert!(!long.contains("step 3 ") && long.contains("are left out"));

        thread.session = Some("kept".to_string());
        assert_eq!(with_conversation(&thread, "Go on"), None);
        thread.add_message(ChatRole::User, "Louder in the terminal");
        let there = thread.messages.last_mut().expect("just added");
        there.terminal = Some(crate::chat::FromTerminal {
            app: ProviderKind::Codex,
            session: "t1".into(),
            line: "l1".into(),
        });
        thread.add_message(ChatRole::User, "Go on");
        let told = with_conversation(&thread, "Go on").expect("what was said there");
        assert!(told.contains("Person: Louder in the terminal") && !told.contains("step 19"));
        assert!(told.ends_with("Now:\n\nGo on"));
        thread.add_message(ChatRole::Agent, "Done.");
        assert_eq!(with_conversation(&thread, "More"), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
