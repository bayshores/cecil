//! What the person says to an agent while its turn runs, and how its app is told.

use serde_json::json;
use tokio::sync::mpsc;

/// What the person says while a turn runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveWord {
    Note(String),
    /// End this helper; the agent itself goes on.
    StopHelper(String),
}

impl LiveWord {
    /// The note, for an app that has no way to end one helper.
    pub fn note(self) -> Option<String> {
        match self {
            Self::Note(text) => Some(text),
            Self::StopHelper(_) => None,
        }
    }
}

/// What the person says while a turn runs. A turn that can take it reads it from here.
pub type NoteReceiver = mpsc::UnboundedReceiver<LiveWord>;

/// The next live note, or never when this step takes none.
pub(crate) async fn next_note(notes: &mut Option<&mut NoteReceiver>) -> Option<String> {
    let Some(rx) = notes else {
        return std::future::pending().await;
    };
    loop {
        if let Some(note) = rx.recv().await?.note() {
            return Some(note);
        }
    }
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
