//! The agents at work on the open video, as the app shows them.

use serde::{Deserialize, Serialize};

/// What an agent asked another model to do for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Asked {
    Watch,
    Listen,
}

/// Active agent session. Its card shows for one agent too; the multi-agent controls (watch,
/// pause, stop) only appear when `crew.len() >= 2`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CrewMember {
    /// What it is called, such as the model that watches for another.
    #[serde(default)]
    pub name: String,
    /// What it waits for another model to do.
    #[serde(default)]
    pub asks: Option<Asked>,
    pub id: String,
    pub index: usize,
    pub status: String,
    pub working: bool,
    pub watched: bool,
    pub task_summary: String,
    /// The app the agent runs in ("Claude Code", "Codex"); empty when it did not say.
    #[serde(default)]
    pub app: String,
    /// Optional model identifier reported by the agent (`CECIL_AGENT_MODEL`).
    #[serde(default)]
    pub model: String,
    /// Optional role label reported by the agent (`CECIL_AGENT_ROLE`).
    #[serde(default)]
    pub role: String,
    /// While it thinks between two calls: its own words for what it does next.
    #[serde(default)]
    pub next: String,
    /// The part of the open video its last call names; `None` when it names none.
    #[serde(default)]
    pub place: Option<WorkPlace>,
    /// Why it made its last call, in its own words.
    #[serde(default)]
    pub why: String,
    /// Another agent started it, and it still works: it can be stopped alone.
    #[serde(default)]
    pub helper: bool,
    /// A helper that ended before its job was done.
    #[serde(default)]
    pub cut_off: bool,
    /// What the person wrote to it, until one of its calls brought it the words.
    #[serde(default)]
    pub note: Option<String>,
    /// It started helpers that still work.
    #[serde(default)]
    pub leads: bool,
    /// The kind of its last call that was a job, also when it named no part.
    #[serde(default)]
    pub tool: Option<cecil_agent::call_work::Tool>,
    /// When it came, in Unix milliseconds.
    #[serde(default)]
    pub came_ms: i64,
    /// The version of the video its last edit made.
    #[serde(default)]
    pub saved_rev: Option<u64>,
    /// When its last call began or ended, in Unix milliseconds.
    #[serde(default)]
    pub last_call_ms: i64,
    /// The moment its look shows, until its next call.
    #[serde(default)]
    pub looks_at: Option<crate::stage_follow::LookedAt>,
    /// Since when its call runs, in Unix milliseconds. `None` between two calls.
    #[serde(default)]
    pub since_ms: Option<i64>,
    /// Its recent finished calls, newest first (at most `CREW_RECENT_SHOWN`).
    #[serde(default)]
    pub recent: Vec<CrewCallChip>,
}

/// What an agent works on: the kind of job, and the part of a scene in seconds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkPlace {
    pub tool: cecil_agent::call_work::Tool,
    pub scene_id: String,
    pub start_secs: f64,
    pub end_secs: f64,
}

/// Recent calls shown on an agent's card.
pub const CREW_RECENT_SHOWN: usize = 4;

/// One recent call on an agent's card: the tool, whether it worked, and the agent's reason.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrewCallChip {
    pub verb: String,
    pub ok: bool,
    #[serde(default)]
    pub why: String,
}
