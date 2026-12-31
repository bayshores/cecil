//! What was said to an agent in a terminal, in the chat of the video (`terminal_chat`).

use super::*;

/// Where a message was written, when that was not in cecil.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FromTerminal {
    pub app: ProviderKind,
    /// The agent app's own name for the conversation.
    pub session: String,
    /// The message's name in that conversation.
    pub line: String,
}

/// A message that is not in the chat yet.
#[derive(Debug, Clone)]
pub(crate) struct TerminalMessage {
    pub role: ChatRole,
    pub at: i64,
    pub text: String,
    pub from: FromTerminal,
}

fn ms_of(message: &ChatMessage) -> i64 {
    let at = DateTime::parse_from_rfc3339(&message.at);
    at.map_or(i64::MIN, |at| at.timestamp_millis())
}

impl ChatThread {
    /// When the newest message of a conversation in a terminal was written.
    pub(crate) fn last_from(&self, session: &str) -> Option<i64> {
        let mut newest = self.messages.iter().rev();
        newest
            .find(|m| (m.terminal.as_ref()).is_some_and(|from| from.session == session))
            .map(ms_of)
    }

    /// Puts a message where its time is. `false` when it is there already.
    fn add_terminal_message(&mut self, message: TerminalMessage) -> bool {
        let known = (self.messages.iter()).any(|m| m.terminal.as_ref() == Some(&message.from));
        let Some(at) = DateTime::from_timestamp_millis(message.at).filter(|_| !known) else {
            return false;
        };
        let place = (self.messages.iter()).rposition(|m| ms_of(m) <= message.at);
        let mut added = self.new_message(message.role, &message.text);
        added.at = at.to_rfc3339();
        added.terminal = Some(message.from);
        self.messages.insert(place.map_or(0, |at| at + 1), added);
        true
    }
}

impl ChatManager {
    /// Adds what was said in a terminal to the chat of `project_id`, and makes that chat when the
    /// video has none.
    pub(crate) async fn add_from_terminal(
        &self,
        svc: &AgentService,
        project_id: &str,
        messages: Vec<TerminalMessage>,
    ) -> Result<(), AgentError> {
        let Some(app) = messages.first().map(|message| message.from.app) else {
            return Ok(());
        };
        let chat = match self.thread_for_project(svc, project_id).await? {
            Some(chat) => chat,
            None => {
                let chosen = ProviderKind::parse(&svc.dashboard_state().settings().agents.app);
                let app = chosen.unwrap_or(app);
                self.create_thread(svc, app, Some(project_id)).await?
            }
        };
        let (chat, added) = self.change_thread(&chat.id, |thread| {
            let before = thread.next_message;
            for message in messages {
                thread.add_terminal_message(message);
            }
            let added = thread.next_message > before;
            let keep = if added { Keep::Beside } else { Keep::Unchanged };
            Ok((keep, added))
        })?;
        if added {
            self.emit_chat_event(svc, &chat, None);
        }
        Ok(())
    }
}
