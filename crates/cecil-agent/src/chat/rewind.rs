//! Going back in a chat to a message the person sent.

use super::*;

impl ChatManager {
    /// Rewind a chat thread back to right before `message_id`, removing that user message and
    /// every later message. Cancels any active run, clears the provider session so the next turn
    /// starts fresh, and returns the removed user message so its text can be restored into the box.
    pub fn rewind_to_message(
        &self,
        svc: &AgentService,
        chat_id: &str,
        message_id: &str,
    ) -> Result<ChatMessage, AgentError> {
        let _ = self.cancel_run(svc, chat_id);
        let (thread, removed) = self.change_thread(chat_id, |thread| {
            let Some(idx) = thread.messages.iter().position(|m| m.id == message_id) else {
                return Err(AgentError::InvalidInput(format!(
                    "Message \"{message_id}\" was not found in this chat."
                )));
            };
            if thread.messages[idx].role != ChatRole::User
                || thread.messages[idx].terminal.is_some()
            {
                return Err(AgentError::InvalidInput(
                    "Can only rewind to one of your own notes.".to_string(),
                ));
            }
            let removed = thread.messages[idx].clone();
            // What was said in a terminal is not taken back there, so it stays here too.
            let mut later = thread.messages.split_off(idx);
            later.retain(|m| m.terminal.is_some());
            thread.messages.append(&mut later);
            thread.queued.clear();
            thread.session = None;
            thread.state = ChatRunState::Idle;
            thread.active_tool = None;
            thread.live_tools.clear();
            thread.run_started_at_ms = None;
            thread.streaming_words.clear();
            thread.error = None;
            thread.last_reply = None;
            Ok((Keep::Saved, removed))
        })?;
        self.emit_chat_event(svc, &thread, None);
        Ok(removed)
    }
}
