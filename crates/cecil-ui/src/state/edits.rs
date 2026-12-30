//! The agent's edits, as the chat shows them.

use serde::{Deserialize, Serialize};

/// Single tool call inside Drawer -> `Activity`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolCallItem {
    pub id: String,
    pub agent_index: usize,
    pub summary: String,
    pub tool_name: String,
    pub detail: String,
    pub duration_label: String,
    pub can_see: bool,
    pub can_undo: bool,
    pub inspected_frames: Vec<InspectedFrame>,
}

/// Inspected frame tile shown inline inside `Activity` when `See` is opened.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InspectedFrame {
    pub label: String,
    pub time_secs: f64,
    pub note: String,
    /// The scene the frame was rendered from (the timeline marks frames of the shown scene).
    #[serde(default)]
    pub scene_id: String,
}

/// Whether an edit still stands in the video.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum EditState {
    #[default]
    Made,
    Undone,
    /// The agent only looked at the video.
    Looked,
}

/// Chronological edit turn grouping tool calls inside `Activity`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ActivityTurn {
    pub id: String,
    pub number: u32,
    /// What it was for, in the agent's own words, or how much it changed.
    pub summary: String,
    pub state: EditState,
    /// The person changed something on the timeline, not the agent.
    pub by_person: bool,
    /// When it was saved last, in Unix milliseconds: its place in the chat.
    pub at_ms: Option<i64>,
    pub can_undo: bool,
    pub calls: Vec<ToolCallItem>,
    /// The turn changed the video and is not undone: the person may revert it, newest or not.
    #[serde(default)]
    pub can_revert: bool,
    /// Layers the turn's saves added or changed.
    #[serde(default)]
    pub changed_layer_ids: Vec<String>,
    /// The version the turn's last save made (0 when it saved nothing).
    #[serde(default)]
    pub after_rev: u64,
    /// Frames the agent rendered to look at during the turn.
    #[serde(default)]
    pub looked: Vec<InspectedFrame>,
}

impl ActivityTurn {
    /// The turn saved something. A turn that only looked at the video is not an edit.
    pub fn edited(&self) -> bool {
        self.after_rev > 0 || !self.calls.is_empty()
    }
}
