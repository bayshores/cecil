//! What the person says to an agent while its turn runs, and how its app is told.

use serde_json::json;
use tokio::sync::mpsc;

/// What the person says while a turn runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveWord {
    Message(String),
    /// End this helper; the agent itself goes on.
    StopHelper(String),
}

impl LiveWord {
    /// The message, for an app that has no way to end one helper.
    pub fn message(self) -> Option<String> {
        match self {
            Self::Message(text) => Some(text),
            Self::StopHelper(_) => None,
        }
    }
}

/// What the person says while a turn runs. A turn that can take it reads it from here.
pub type MessageReceiver = mpsc::UnboundedReceiver<LiveWord>;

/// The next live message, or never when this step takes none.
pub(crate) async fn next_message(messages: &mut Option<&mut MessageReceiver>) -> Option<String> {
    let Some(rx) = messages else {
        return std::future::pending().await;
    };
    loop {
        if let Some(message) = rx.recv().await?.message() {
            return Some(message);
        }
    }
}

/// The turn is over: the messages that came too late for it.
pub fn missed(messages: &mut MessageReceiver) -> Vec<String> {
    messages.close();
    std::iter::from_fn(|| messages.try_recv().ok())
        .filter_map(LiveWord::message)
        .collect()
}

/// One message for `claude -p --input-format stream-json`: the line to write and its id.
pub(crate) fn claude_input_line(text: &str) -> (String, String) {
    let id = uuid::Uuid::new_v4().to_string();
    let message = json!({
        "type": "user",
        "uuid": id,
        "message": { "role": "user", "content": [{ "type": "text", "text": text }] },
    });
    (format!("{message}\n"), id)
}

/// The line that ends one helper of a running `claude -p --input-format stream-json`.
pub(crate) fn claude_stop_line(helper: &str) -> String {
    let message = json!({
        "type": "control_request",
        "request_id": uuid::Uuid::new_v4().to_string(),
        "request": { "subtype": "stop_task", "task_id": helper },
    });
    format!("{message}\n")
}
