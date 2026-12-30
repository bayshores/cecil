//! Multi-agent crew registry, the parts of a video each agent changed lately,
//! live presence snapshots (using cecil's 10 non-purple palette colors), and resume state recovery.

mod calls;
pub use calls::{CrewCall, call_result_line};

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use cecil_store::{ensure_private_dir, write_atomic};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::AgentService;
use crate::call_work::CallWork;
use crate::types::AgentError;

/// How long (ms) after its agent's last call a changed part stays marked with that agent.
const PART_QUIET_MS: i64 = 90_000;

/// Maximum number of marked parts, and of agents with a last call, kept in memory.
const MAX_TOUCHED_PARTS: usize = 500;

/// Maximum number of crew activity log entries kept.
const MAX_ACTIVITY_KEPT: usize = 400;

/// Maximum number of live presence entries retained per server run.
const MAX_PRESENCE_KEPT: usize = 64;

/// Maximum number of building marks retained per project.
const MAX_BUILDING_MARKS: usize = 200;

/// Helpers kept after they are done, for the app to show their last change.
const MAX_LEFT: usize = 8;

/// Recent calls kept in memory for the app's crew view, across all agents (oldest dropped first).
const MAX_RECENT_CALLS: usize = 48;

/// Longest `why` kept for a call, in letters.
const WHY_LIMIT: usize = 80;

/// cecil's 10 non-purple palette colors.
pub const CREW_PALETTE: [&str; 10] = [
    "#0E7490", "#1D4ED8", "#0F766E", "#15803D", "#B45309", "#C2410C", "#BE123C", "#4D7C0F",
    "#475569", "#854D0E",
];

/// Canonical fallback agent name following cecil's person-facing naming rule:
/// `"Agent"`, `"Agent 1"`, `"Agent 2"`, ...
pub fn fallback_agent_name(index: usize) -> String {
    if index == 0 {
        "Agent".to_string()
    } else {
        format!("Agent {index}")
    }
}

/// Return the palette color hex for `color_index` modulo 10.
pub const fn palette_color(color_index: usize) -> &'static str {
    CREW_PALETTE[color_index % CREW_PALETTE.len()]
}

fn scene_without_layers(scene: &Value) -> String {
    let Some(obj) = scene.as_object() else {
        return String::new();
    };
    let mut copy = serde_json::Map::new();
    for (k, v) in obj {
        if k != "layers" {
            copy.insert(k.clone(), v.clone());
        }
    }
    Value::Object(copy).to_string()
}

fn top_layer<'a>(layer_id: &str, by_id: &HashMap<&str, &'a Value>) -> Option<&'a Value> {
    let mut current = *by_id.get(layer_id)?;
    for _ in 0..64 {
        let Some(parent_id) = current.get("parentId").and_then(Value::as_str) else {
            break;
        };
        if let Some(parent) = by_id.get(parent_id) {
            current = *parent;
        } else {
            break;
        }
    }
    Some(current)
}

fn is_audio_layer(layer: Option<&Value>) -> bool {
    layer.and_then(|l| l.get("type")).and_then(Value::as_str) == Some("audio")
}

/// The top-level parts that differ between two JSON document snapshots, as keys: `music`,
/// `scene:<id>` or `layer:<scene>/<top layer>`.
pub fn changed_parts(before: &Value, after: &Value) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut parts = Vec::new();
    let mut push_unique = |part: String| {
        if seen.insert(part.clone()) {
            parts.push(part);
        }
    };

    let mut old_scenes: HashMap<&str, &Value> = HashMap::new();
    if let Some(arr) = before.get("scenes").and_then(Value::as_array) {
        for scene in arr {
            if let Some(id) = scene.get("id").and_then(Value::as_str) {
                old_scenes.insert(id, scene);
            }
        }
    }
    let mut new_scenes: HashMap<&str, &Value> = HashMap::new();
    if let Some(arr) = after.get("scenes").and_then(Value::as_array) {
        for scene in arr {
            if let Some(id) = scene.get("id").and_then(Value::as_str) {
                new_scenes.insert(id, scene);
            }
        }
    }

    let mut all_scene_ids: Vec<&str> = old_scenes
        .keys()
        .chain(new_scenes.keys())
        .copied()
        .collect();
    all_scene_ids.sort_unstable();
    all_scene_ids.dedup();

    for scene_id in all_scene_ids {
        let old_scene = old_scenes.get(scene_id).copied();
        let new_scene = new_scenes.get(scene_id).copied();
        if old_scene.is_none()
            || new_scene.is_none()
            || old_scene.map(scene_without_layers) != new_scene.map(scene_without_layers)
        {
            push_unique(format!("scene:{scene_id}"));
        }

        let (Some(old_scene), Some(new_scene)) = (old_scene, new_scene) else {
            continue;
        };

        let mut old_layers: HashMap<&str, &Value> = HashMap::new();
        if let Some(arr) = old_scene.get("layers").and_then(Value::as_array) {
            for layer in arr {
                if let Some(id) = layer.get("id").and_then(Value::as_str) {
                    old_layers.insert(id, layer);
                }
            }
        }
        let mut new_layers: HashMap<&str, &Value> = HashMap::new();
        if let Some(arr) = new_scene.get("layers").and_then(Value::as_array) {
            for layer in arr {
                if let Some(id) = layer.get("id").and_then(Value::as_str) {
                    new_layers.insert(id, layer);
                }
            }
        }

        let mut all_layer_ids: Vec<&str> = old_layers
            .keys()
            .chain(new_layers.keys())
            .copied()
            .collect();
        all_layer_ids.sort_unstable();
        all_layer_ids.dedup();

        for layer_id in all_layer_ids {
            let a = old_layers.get(layer_id).copied();
            let b = new_layers.get(layer_id).copied();
            if a.is_some() && a == b {
                continue;
            }
            let tree = if b.is_some() {
                &new_layers
            } else {
                &old_layers
            };
            let top = top_layer(layer_id, tree);
            if is_audio_layer(a) || is_audio_layer(b) || is_audio_layer(top) {
                push_unique("music".to_string());
            } else if let Some(top_val) = top {
                let top_id = top_val
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or(layer_id);
                push_unique(format!("layer:{scene_id}/{top_id}"));
            }
        }
    }

    parts
}

/// Convenience wrapper over `cecil_schema::Document` for `changed_parts`.
pub fn changed_parts_documents(
    before: &cecil_schema::Document,
    after: &cecil_schema::Document,
) -> Vec<String> {
    let a = serde_json::to_value(before).unwrap_or(Value::Null);
    let b = serde_json::to_value(after).unwrap_or(Value::Null);
    changed_parts(&a, &b)
}

/// A part of a video and the agent that changed it last. It keeps nobody else out: two agents may
/// change the same part, and saving merges what both did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TouchedPart {
    pub project_id: String,
    pub key: String,
    pub agent: String,
    pub since_ms: i64,
    pub touched_ms: i64,
}

/// The parts agents changed lately, by project and key (in memory only).
#[derive(Debug, Default)]
struct TouchedParts {
    parts: BTreeMap<(String, String), TouchedPart>,
    last_call_ms: HashMap<String, i64>,
}

impl TouchedParts {
    /// Mark `keys` as changed by `agent` at `now_ms`.
    fn mark(&mut self, project_id: &str, agent: &str, keys: &[String], now_ms: i64) {
        for key in keys {
            let id = (project_id.to_string(), key.clone());
            let since_ms = (self.parts.get(&id))
                .filter(|part| part.agent == agent)
                .map_or(now_ms, |part| part.since_ms);
            let part = TouchedPart {
                project_id: project_id.to_string(),
                key: key.clone(),
                agent: agent.to_string(),
                since_ms,
                touched_ms: now_ms,
            };
            self.parts.insert(id, part);
        }
        while self.parts.len() > MAX_TOUCHED_PARTS {
            let oldest = self.parts.iter().min_by_key(|(_, part)| part.since_ms);
            let Some(id) = oldest.map(|(id, _)| id.clone()) else {
                break;
            };
            self.parts.remove(&id);
        }
    }

    /// `agent` made a call: its parts stay marked.
    fn heard(&mut self, agent: &str, now_ms: i64) {
        self.last_call_ms.insert(agent.to_string(), now_ms);
        if self.last_call_ms.len() > MAX_TOUCHED_PARTS
            && let Some(oldest) = self
                .last_call_ms
                .iter()
                .min_by_key(|(_, at)| **at)
                .map(|(agent, _)| agent.clone())
        {
            self.last_call_ms.remove(&oldest);
        }
    }

    /// The marked parts, oldest first, without those of agents that went quiet.
    fn list(&mut self, now_ms: i64) -> Vec<TouchedPart> {
        let last_call = &self.last_call_ms;
        self.parts.retain(|_, part| {
            let last =
                (last_call.get(&part.agent)).map_or(part.touched_ms, |at| part.touched_ms.max(*at));
            now_ms.saturating_sub(last) < PART_QUIET_MS
        });
        let mut parts: Vec<TouchedPart> = self.parts.values().cloned().collect();
        parts.sort_by_key(|part| part.since_ms);
        parts
    }
}

/// Crew budget settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrewBudget {
    pub calls: u32,
    pub minutes: u32,
}

impl Default for CrewBudget {
    fn default() -> Self {
        Self {
            calls: 60,
            minutes: 15,
        }
    }
}

/// Lead helper start rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrewLeadRules {
    pub on: bool,
    pub helpers: u32,
}

impl Default for CrewLeadRules {
    fn default() -> Self {
        Self {
            on: true,
            helpers: 3,
        }
    }
}

/// Start and budget rules persisted in `agent/crew.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrewRules {
    pub notes: bool,
    pub leads: CrewLeadRules,
    pub timers: bool,
    pub at_once: u32,
    pub budget: CrewBudget,
    pub kind: String,
}

impl Default for CrewRules {
    fn default() -> Self {
        Self {
            notes: false,
            leads: CrewLeadRules::default(),
            timers: false,
            at_once: 4,
            budget: CrewBudget::default(),
            kind: "claude-code".to_string(),
        }
    }
}

/// Activity state of a crew member.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CrewMemberState {
    Working,
    Looking,
    NeedsYou,
    Held,
    Asleep,
    Stopped,
    Done,
    #[default]
    Idle,
}

/// Registered agent in the multi-agent crew registry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrewMember {
    pub id: String,
    pub name: String,
    pub color_index: usize,
    pub color: String,
    pub kind: String,
    pub state: CrewMemberState,
    pub launched: bool,
    pub project_id: Option<String>,
    pub held_by: Option<String>,
    pub calls: u64,
    pub started_at: String,
    pub last_seen_at: String,
    pub ended_at: Option<String>,
}

/// Activity timeline entry for the crew screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrewActivity {
    pub id: u64,
    pub at: String,
    pub kind: String,
    pub agent_id: Option<String>,
    pub name: Option<String>,
    pub color: Option<String>,
    pub text: String,
}

/// Live presence snapshot for one agent working on a project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LivePresence {
    pub agent_id: String,
    pub name: String,
    pub color_index: usize,
    pub color: String,
    pub kind: String,
    pub project_id: Option<String>,
    pub phase: String,
    pub active_tool: Option<String>,
    pub focused_scene: Option<String>,
    pub focused_layer: Option<String>,
    pub time_seconds: Option<f64>,
    pub running: usize,
    pub at: String,
    /// The agent's own few words on why it makes the current call (its `why` field).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The agent's own few words on what it does after this call (its `next` field).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    /// Optional model identifier reported by the agent (`CECIL_AGENT_MODEL`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Optional role label reported by the agent (`CECIL_AGENT_ROLE`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// The job of its last call that was one, and where in the video.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<CallWork>,
    /// A helper that ended before its job was done.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut_off: bool,
}

/// How a helper leaves the video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leaves {
    /// Its job is done: it stays in view for a moment.
    Done,
    /// It broke off, or its run ended while it worked: the same, but it says so.
    CutOff,
    /// The person stopped it, or there is nothing to show.
    AtOnce,
}

/// What a call says about itself: where in the video it works, why, and what comes after it.
#[derive(Debug, Clone, Copy, Default)]
pub struct CallHints<'a> {
    pub scene: Option<&'a str>,
    pub layer: Option<&'a str>,
    pub time: Option<f64>,
    pub why: Option<&'a str>,
    pub next: Option<&'a str>,
    /// What a helper is for, in its leader's words.
    pub job: Option<&'a str>,
    pub work: Option<&'a CallWork>,
}

impl<'a> CallHints<'a> {
    pub fn of(input: &'a Value) -> Self {
        let text = |key: &str| input.get(key).and_then(Value::as_str);
        Self {
            scene: text("scene").or_else(|| text("sceneId")),
            layer: text("layer").or_else(|| text("layerId")),
            time: (["at", "t", "from"].iter()).find_map(|key| input.get(*key)?.as_f64()),
            why: text("why"),
            next: text("next"),
            job: None,
            work: None,
        }
    }
}

/// Read an optional trimmed env var for agent presence metadata, capped to 80 chars.
fn env_presence_field(name: &str) -> Option<String> {
    let raw = std::env::var(name).ok()?;
    let flat = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return None;
    }
    Some(flat.chars().take(80).collect())
}

/// The `why` of a call on one line, at most `WHY_LIMIT` letters; `None` when empty.
pub fn clean_why(raw: Option<&str>) -> Option<String> {
    let flat = raw?.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return None;
    }
    Some(if flat.chars().count() > WHY_LIMIT {
        let head: String = flat.chars().take(WHY_LIMIT - 3).collect();
        format!("{}...", head.trim_end())
    } else {
        flat
    })
}

/// Layer modified in the current turn that has not yet been inspected with `look`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildingMark {
    pub scene_id: String,
    pub layer_id: String,
    pub agent_id: String,
    pub at: String,
    pub rev: Option<u64>,
}

/// Saved external agent session for `resume` state recovery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSession {
    pub app: String,
    pub session: String,
    pub folder: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub at: String,
}

impl AppSession {
    /// Validate that `app`, `session`, and `folder` are safe and well-formed.
    pub fn is_valid(&self) -> bool {
        let known_app = matches!(self.app.as_str(), "claude-code" | "codex" | "agy");
        let valid_session = self.session.len() >= 8
            && self.session.len() <= 64
            && self
                .session
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        let valid_folder = Path::new(&self.folder).is_absolute()
            && self.folder.len() <= 1024
            && !self.folder.contains(['\0', '\n', '\r']);
        known_app && valid_session && valid_folder
    }
}

/// Resume run status snapshot for a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeRun {
    pub state: String,
    pub called: bool,
    pub stopped: bool,
    pub error: Option<String>,
    pub reply: Option<String>,
    pub started_at: String,
    pub ended_at: Option<String>,
}

/// Combined resume view for a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeView {
    pub possible: bool,
    pub session: Option<AppSession>,
    pub run: Option<ResumeRun>,
}

/// Snapshot returned to dashboard/API consumers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrewSnapshot {
    pub rules: CrewRules,
    pub members: Vec<CrewMember>,
    pub touched: Vec<TouchedPart>,
    pub live: Vec<LivePresence>,
    pub activity: Vec<CrewActivity>,
    /// Recent finished calls of every agent, oldest first (in memory only).
    #[serde(default)]
    pub calls: Vec<CrewCall>,
    /// Helpers that are done, oldest first; `at` is when they left.
    #[serde(default)]
    pub left: Vec<LivePresence>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CrewFile {
    version: u32,
    rules: CrewRules,
    next_member: u64,
    members: Vec<CrewMember>,
    activity: Vec<CrewActivity>,
}

#[derive(Debug)]
struct CrewInner {
    file_path: PathBuf,
    rules: CrewRules,
    next_member: u64,
    next_activity: u64,
    members: Vec<CrewMember>,
    session_map: HashMap<String, String>,
    activity: Vec<CrewActivity>,
    touched: TouchedParts,
    live: HashMap<String, LivePresence>,
    running_calls: HashMap<String, usize>,
    building: HashMap<String, Vec<BuildingMark>>,
    resume_runs: HashMap<String, ResumeRun>,
    recent: std::collections::VecDeque<CrewCall>,
    /// Helpers that are done, oldest first, with the time they left as `at`.
    left: std::collections::VecDeque<LivePresence>,
}

/// Thread-safe multi-agent crew registry, live presence tracker, and resume store.
pub struct CrewRegistry {
    inner: RwLock<CrewInner>,
}

impl CrewRegistry {
    /// Open or initialize the crew registry under `<agent_dir>/crew.json`.
    pub fn open(agent_dir: impl AsRef<Path>) -> Self {
        let file_path = agent_dir.as_ref().join("crew.json");
        let mut rules = CrewRules::default();
        let mut next_member = 1u64;
        let mut members = Vec::new();
        let mut activity = Vec::new();
        let mut next_activity = 1u64;

        if let Ok(bytes) = std::fs::read(&file_path)
            && let Ok(saved) = serde_json::from_slice::<CrewFile>(&bytes)
        {
            rules = saved.rules;
            next_member = saved.next_member.max(1);
            members = saved.members.into_iter().filter(|m| m.launched).collect();
            let take_from = saved.activity.len().saturating_sub(MAX_ACTIVITY_KEPT);
            activity = saved.activity.into_iter().skip(take_from).collect();
            next_activity = activity.last().map_or(1, |a| a.id + 1);
        }

        Self {
            inner: RwLock::new(CrewInner {
                file_path,
                rules,
                next_member,
                next_activity,
                members,
                session_map: HashMap::new(),
                activity,
                touched: TouchedParts::default(),
                live: HashMap::new(),
                running_calls: HashMap::new(),
                building: HashMap::new(),
                resume_runs: HashMap::new(),
                recent: std::collections::VecDeque::new(),
                left: std::collections::VecDeque::new(),
            }),
        }
    }

    /// Identify or register an agent session, assigning a stable fallback name and palette color.
    pub fn register_or_touch(
        &self,
        session_id: Option<&str>,
        requested_id: Option<&str>,
        requested_name: Option<&str>,
        client: Option<&str>,
        project_id: Option<&str>,
    ) -> CrewMember {
        let mut guard = self.inner.write().expect("crew lock poisoned");
        let now = Utc::now().to_rfc3339();
        let kind = client
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("agent")
            .to_string();

        let existing_id = session_id
            .and_then(|s| guard.session_map.get(s).cloned())
            .or_else(|| {
                requested_id.and_then(|id| {
                    guard
                        .members
                        .iter()
                        .find(|m| m.id == id)
                        .map(|m| m.id.clone())
                })
            });

        if let Some(id) = existing_id
            && let Some(member) = guard.members.iter_mut().find(|m| m.id == id)
        {
            member.last_seen_at = now;
            member.calls += 1;
            if let Some(pid) = project_id {
                member.project_id = Some(pid.to_string());
            }
            let cloned = member.clone();
            guard
                .touched
                .heard(&cloned.id, Utc::now().timestamp_millis());
            return cloned;
        }

        let seq = guard.next_member;
        guard.next_member += 1;
        let index = guard.members.len();
        let id = requested_id
            .filter(|s| !s.trim().is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("a{seq}"));
        let name = requested_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| fallback_agent_name(index));
        let color_index = index % CREW_PALETTE.len();
        let member = CrewMember {
            id: id.clone(),
            name,
            color_index,
            color: palette_color(color_index).to_string(),
            kind,
            state: CrewMemberState::Working,
            launched: false,
            project_id: project_id.map(ToOwned::to_owned),
            held_by: None,
            calls: 1,
            started_at: now.clone(),
            last_seen_at: now,
            ended_at: None,
        };
        if let Some(sess) = session_id {
            guard.session_map.insert(sess.to_string(), id.clone());
        }
        guard.touched.heard(&id, Utc::now().timestamp_millis());
        guard.members.push(member.clone());
        Self::push_activity(
            &mut guard,
            "joined",
            Some(&member),
            format!("{} joined", member.name),
        );
        member
    }

    /// Record the start of a live tool call and emit a presence event via `svc`.
    pub fn presence_start(
        &self,
        svc: &AgentService,
        member: &CrewMember,
        project_id: Option<&str>,
        active_tool: &str,
        hints: CallHints,
    ) -> LivePresence {
        let presence = {
            let mut guard = self.inner.write().expect("crew lock poisoned");
            let running = {
                let count = guard.running_calls.entry(member.id.clone()).or_insert(0);
                *count += 1;
                *count
            };
            guard
                .touched
                .heard(&member.id, Utc::now().timestamp_millis());
            // A call that is no job (reading the outline) leaves the agent at its last one.
            let last = guard.live.get(&member.id);
            let last = last.filter(|live| live.project_id.as_deref() == project_id);
            let work = hints.work.or(last.and_then(|live| live.work.as_ref()));
            let work = work.cloned();
            let p = LivePresence {
                cut_off: false,
                agent_id: member.id.clone(),
                name: member.name.clone(),
                color_index: member.color_index,
                color: member.color.clone(),
                kind: member.kind.clone(),
                project_id: project_id.map(ToOwned::to_owned),
                phase: "start".to_string(),
                active_tool: Some(active_tool.to_string()),
                focused_scene: hints.scene.map(ToOwned::to_owned),
                focused_layer: hints.layer.map(ToOwned::to_owned),
                time_seconds: hints.time,
                running,
                at: Utc::now().to_rfc3339(),
                why: clean_why(hints.why),
                next: clean_why(hints.next),
                model: env_presence_field("CECIL_AGENT_MODEL"),
                role: clean_why(hints.job).or_else(|| env_presence_field("CECIL_AGENT_ROLE")),
                work,
            };
            guard.live.insert(member.id.clone(), p.clone());
            if guard.live.len() > MAX_PRESENCE_KEPT
                && let Some(drop_key) = guard.live.keys().next().cloned()
            {
                guard.live.remove(&drop_key);
            }
            p
        };
        svc.emit_event(json!({
            "type": "presence",
            "projectId": project_id,
            "presence": presence,
        }));
        presence
    }

    /// Record completion of a live tool call and emit a presence event via `svc`.
    pub fn presence_done(
        &self,
        svc: &AgentService,
        member: &CrewMember,
        project_id: Option<&str>,
        active_tool: &str,
        hints: CallHints,
    ) -> LivePresence {
        let presence = {
            let mut guard = self.inner.write().expect("crew lock poisoned");
            let running = {
                let count = guard.running_calls.entry(member.id.clone()).or_insert(0);
                *count = count.saturating_sub(1);
                *count
            };
            let (why, next, model, role, work) = guard
                .live
                .get(&member.id)
                .map(|p| {
                    let said = p.clone();
                    (said.why, said.next, said.model, said.role, said.work)
                })
                .unwrap_or_else(|| {
                    (
                        None,
                        None,
                        env_presence_field("CECIL_AGENT_MODEL"),
                        env_presence_field("CECIL_AGENT_ROLE"),
                        hints.work.cloned(),
                    )
                });
            let p = LivePresence {
                cut_off: false,
                agent_id: member.id.clone(),
                name: member.name.clone(),
                color_index: member.color_index,
                color: member.color.clone(),
                kind: member.kind.clone(),
                project_id: project_id.map(ToOwned::to_owned),
                phase: "done".to_string(),
                active_tool: Some(active_tool.to_string()),
                focused_scene: hints.scene.map(ToOwned::to_owned),
                focused_layer: hints.layer.map(ToOwned::to_owned),
                time_seconds: hints.time,
                running,
                at: Utc::now().to_rfc3339(),
                why,
                next,
                model,
                role,
                work,
            };
            // One that left while this call ran does not come back.
            if let Some(live) = guard.live.get_mut(&member.id) {
                *live = p.clone();
            }
            p
        };
        svc.emit_event(json!({
            "type": "presence",
            "projectId": project_id,
            "presence": presence,
        }));
        presence
    }

    /// The agent that calls with `session`.
    pub(crate) fn agent_of(&self, session: &str) -> Option<String> {
        let guard = self.inner.read().expect("crew lock poisoned");
        guard.session_map.get(session).cloned()
    }

    /// The session helper `member` calls with.
    pub(crate) fn helper_session(&self, member: &str) -> Option<String> {
        let guard = self.inner.read().expect("crew lock poisoned");
        let mut sessions = guard.session_map.iter();
        let own = sessions.find(|(session, id)| *id == member && session.contains('/'));
        own.map(|(session, _)| session.clone())
    }

    /// The helper that is agent `member`, and the agent that started it once that one called;
    /// `None` when `member` is no helper.
    pub fn helper_of(&self, member: &str) -> Option<(String, Option<String>)> {
        let session = self.helper_session(member)?;
        let (leader, helper) = session.rsplit_once('/')?;
        Some((helper.to_string(), self.agent_of(leader)))
    }

    /// The last words of a helper, for its bubble.
    pub(crate) fn helper_says(&self, member: &CrewMember, words: &str) {
        let mut guard = self.inner.write().expect("crew lock poisoned");
        if let Some(live) = guard.live.get_mut(&member.id) {
            live.why = clean_why(Some(words));
        }
    }

    /// A helper is done: it is on no video anymore, unlike an agent that thinks between two calls.
    /// `shows_last`: the app still shows its last change for a moment.
    pub fn helper_left(&self, svc: &AgentService, helper: &str, how: Leaves) {
        let gone = {
            let mut guard = self.inner.write().expect("crew lock poisoned");
            let mut sessions = guard.session_map.iter();
            let own = |(session, _): &(&String, &String)| {
                (session.rsplit_once('/')).is_some_and(|(_, id)| id == helper)
            };
            let member = sessions.find(own).map(|(_, member)| member.clone());
            let gone = member.and_then(|member| guard.live.remove(&member));
            if let Some(gone) = gone.as_ref().filter(|_| how != Leaves::AtOnce) {
                let at = Utc::now().to_rfc3339();
                guard.left.push_back(LivePresence {
                    at,
                    cut_off: how == Leaves::CutOff,
                    ..gone.clone()
                });
                if guard.left.len() > MAX_LEFT {
                    guard.left.pop_front();
                }
            }
            gone
        };
        if let Some(gone) = gone {
            let on = gone.project_id.as_deref();
            svc.emit_event(json!({ "type": "presence", "projectId": on, "left": gone.agent_id }));
        }
    }

    /// Keep one finished call for the app's crew view: at most `MAX_RECENT_CALLS` across all
    /// agents, in memory only, the oldest dropped first.
    pub fn record_call(
        &self,
        member: &CrewMember,
        project_id: Option<&str>,
        verb: &str,
        why: Option<&str>,
        ok: bool,
        answer: Option<&Value>,
    ) {
        let edited = answer.filter(|_| ok && verb == "edit");
        let mut guard = self.inner.write().expect("crew lock poisoned");
        guard.recent.push_back(CrewCall {
            agent_id: member.id.clone(),
            verb: verb.to_string(),
            why: clean_why(why),
            ok,
            project_id: project_id.map(ToOwned::to_owned),
            at: Utc::now().to_rfc3339(),
            result: answer.and_then(|data| call_result_line(verb, data)),
            rev: edited.and_then(|data| data.get("rev")?.as_u64()),
        });
        while guard.recent.len() > MAX_RECENT_CALLS {
            guard.recent.pop_front();
        }
    }

    /// Return the latest live presence snapshots for `project_id` (newest first).
    pub fn live_in_project(&self, project_id: &str) -> Vec<LivePresence> {
        let guard = self.inner.read().expect("crew lock poisoned");
        let mut list: Vec<LivePresence> = guard
            .live
            .values()
            .filter(|p| p.project_id.as_deref() == Some(project_id))
            .cloned()
            .collect();
        list.sort_by(|a, b| b.at.cmp(&a.at));
        list.truncate(12);
        list
    }

    /// Mark layers as modified ("building") in the current turn until covered by `look`.
    pub fn mark_building(
        &self,
        project_id: &str,
        agent_id: &str,
        layers: &[(String, String)],
        rev: Option<u64>,
    ) {
        let mut guard = self.inner.write().expect("crew lock poisoned");
        let list = guard.building.entry(project_id.to_string()).or_default();
        let now = Utc::now().to_rfc3339();
        for (scene_id, layer_id) in layers {
            list.retain(|m| !(m.scene_id == *scene_id && m.layer_id == *layer_id));
            list.push(BuildingMark {
                scene_id: scene_id.clone(),
                layer_id: layer_id.clone(),
                agent_id: agent_id.to_string(),
                at: now.clone(),
                rev,
            });
        }
        if list.len() > MAX_BUILDING_MARKS {
            let drain_count = list.len() - MAX_BUILDING_MARKS;
            list.drain(..drain_count);
        }
    }

    /// Clear building marks for layers covered by a `look` at revision `rev`.
    pub fn clear_building_covered(
        &self,
        project_id: &str,
        scene_id: &str,
        covered_layer_ids: &HashSet<String>,
        rev: Option<u64>,
    ) {
        let mut guard = self.inner.write().expect("crew lock poisoned");
        if let Some(list) = guard.building.get_mut(project_id) {
            list.retain(|m| {
                if m.scene_id != scene_id || !covered_layer_ids.contains(&m.layer_id) {
                    return true;
                }
                match (m.rev, rev) {
                    (Some(m_rev), Some(look_rev)) => m_rev > look_rev,
                    _ => false,
                }
            });
        }
    }

    /// Return current building marks for `project_id`.
    pub fn building_marks(&self, project_id: &str) -> Vec<BuildingMark> {
        let guard = self.inner.read().expect("crew lock poisoned");
        guard.building.get(project_id).cloned().unwrap_or_default()
    }

    /// Remember that `agent` changed these parts, for the timeline.
    pub fn mark_changed(&self, project_id: &str, agent: &str, keys: &[String]) {
        let mut guard = self.inner.write().expect("crew lock poisoned");
        let now_ms = Utc::now().timestamp_millis();
        guard.touched.mark(project_id, agent, keys, now_ms);
    }

    /// Update crew start/budget rules and persist `crew.json`.
    pub fn set_rules(&self, rules: CrewRules) -> Result<(), AgentError> {
        {
            let mut guard = self.inner.write().expect("crew lock poisoned");
            guard.rules = rules;
        }
        self.save()
    }

    /// Return a full crew snapshot (rules, members, changed parts, live presence, recent activity).
    pub fn snapshot(&self) -> CrewSnapshot {
        let mut guard = self.inner.write().expect("crew lock poisoned");
        let touched = guard.touched.list(Utc::now().timestamp_millis());
        let mut live: Vec<LivePresence> = guard.live.values().cloned().collect();
        live.sort_by(|a, b| b.at.cmp(&a.at));
        CrewSnapshot {
            rules: guard.rules.clone(),
            members: guard.members.clone(),
            touched,
            live,
            activity: guard.activity.clone(),
            calls: guard.recent.iter().cloned().collect(),
            left: guard.left.iter().cloned().collect(),
        }
    }

    /// Atomically persist `crew.json`.
    pub fn save(&self) -> Result<(), AgentError> {
        let (path, payload) = {
            let guard = self.inner.read().expect("crew lock poisoned");
            let file = CrewFile {
                version: 1,
                rules: guard.rules.clone(),
                next_member: guard.next_member,
                members: guard
                    .members
                    .iter()
                    .filter(|m| m.launched)
                    .cloned()
                    .collect(),
                activity: guard.activity.clone(),
            };
            let bytes = serde_json::to_vec_pretty(&file)
                .map_err(|e| AgentError::Internal(format!("failed to serialize crew.json: {e}")))?;
            (guard.file_path.clone(), bytes)
        };
        if let Some(parent) = path.parent() {
            ensure_private_dir(parent)?;
        }
        write_atomic(&path, &payload)?;
        Ok(())
    }

    /// Persist or clear the resumable external session (`appSession`) in a project's `AgentState`.
    pub async fn remember_resume_session(
        &self,
        svc: &AgentService,
        project_id: &str,
        session: Option<AppSession>,
    ) -> Result<ResumeView, AgentError> {
        let valid_session = session.filter(AppSession::is_valid);
        let serialized = valid_session
            .as_ref()
            .map(|s| serde_json::to_value(s).unwrap_or(Value::Null));
        svc.agent_state()
            .update(project_id, |state| {
                if let Some(val) = serialized {
                    state.extra.insert("appSession".to_string(), val);
                } else {
                    state.extra.remove("appSession");
                }
            })
            .await?;
        let view = self.resume_view(svc, project_id).await?;
        svc.emit_event(json!({
            "type": "resume",
            "projectId": project_id,
            "resume": view,
        }));
        Ok(view)
    }

    /// Record the latest resume run state in memory and emit a `resume` event.
    pub async fn record_resume_run(
        &self,
        svc: &AgentService,
        project_id: &str,
        run: ResumeRun,
    ) -> Result<ResumeView, AgentError> {
        {
            let mut guard = self.inner.write().expect("crew lock poisoned");
            guard.resume_runs.insert(project_id.to_string(), run);
        }
        let view = self.resume_view(svc, project_id).await?;
        svc.emit_event(json!({
            "type": "resume",
            "projectId": project_id,
            "resume": view,
        }));
        Ok(view)
    }

    /// Recover the persisted resume state for `project_id`.
    pub async fn resume_view(
        &self,
        svc: &AgentService,
        project_id: &str,
    ) -> Result<ResumeView, AgentError> {
        let state = svc.agent_state().read(project_id).await?;
        let session = state
            .extra
            .get("appSession")
            .and_then(|v| serde_json::from_value::<AppSession>(v.clone()).ok())
            .filter(AppSession::is_valid);
        let possible = session
            .as_ref()
            .is_some_and(|s| Path::new(&s.folder).is_dir());
        let run = {
            let guard = self.inner.read().expect("crew lock poisoned");
            guard.resume_runs.get(project_id).cloned()
        };
        Ok(ResumeView {
            possible,
            session,
            run,
        })
    }

    fn push_activity(guard: &mut CrewInner, kind: &str, member: Option<&CrewMember>, text: String) {
        let id = guard.next_activity;
        guard.next_activity += 1;
        guard.activity.push(CrewActivity {
            id,
            at: Utc::now().to_rfc3339(),
            kind: kind.to_string(),
            agent_id: member.map(|m| m.id.clone()),
            name: member.map(|m| m.name.clone()),
            color: member.map(|m| m.color.clone()),
            text,
        });
        if guard.activity.len() > MAX_ACTIVITY_KEPT {
            let excess = guard.activity.len() - MAX_ACTIVITY_KEPT;
            guard.activity.drain(..excess);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ServiceConfig;

    #[test]
    fn fallback_names_and_non_purple_palette() {
        assert_eq!(fallback_agent_name(0), "Agent");
        assert_eq!(fallback_agent_name(1), "Agent 1");
        assert_eq!(fallback_agent_name(2), "Agent 2");
        assert_eq!(CREW_PALETTE.len(), 10);
        for color in CREW_PALETTE {
            assert!(color.starts_with('#'));
            assert_eq!(color.len(), 7);
        }
        assert_eq!(palette_color(10), CREW_PALETTE[0]);
    }

    #[test]
    fn changed_parts_tracks_scene_top_layer_and_music() {
        let before = json!({
            "scenes": [{
                "id": "s1",
                "name": "Intro",
                "duration": 5.0,
                "layers": [
                    { "id": "grp1", "name": "Hero Card", "type": "group" },
                    { "id": "child1", "parentId": "grp1", "name": "Title", "type": "text", "text": "Hi" },
                    { "id": "aud1", "name": "Beat", "type": "audio", "volume": 0.8 }
                ]
            }]
        });
        let after = json!({
            "scenes": [{
                "id": "s1",
                "name": "Intro",
                "duration": 5.0,
                "layers": [
                    { "id": "grp1", "name": "Hero Card", "type": "group" },
                    { "id": "child1", "parentId": "grp1", "name": "Title", "type": "text", "text": "Hello" },
                    { "id": "aud1", "name": "Beat", "type": "audio", "volume": 1.0 }
                ]
            }]
        });
        let parts = changed_parts(&before, &after);
        assert_eq!(parts, ["music", "layer:s1/grp1"]);
    }

    #[test]
    fn a_part_is_marked_with_who_changed_it_last_until_that_agent_is_quiet() {
        let mut touched = TouchedParts::default();
        let title = ["layer:s1/title".to_string()];
        touched.mark("p1", "Agent", &title, 1_000);
        touched.mark("p1", "Agent 1", &title, 2_000);
        let now = touched.list(3_000);
        assert_eq!(now.len(), 1);
        assert_eq!(now[0].agent, "Agent 1");

        touched.heard("Agent 1", 50_000);
        assert_eq!(touched.list(50_000 + PART_QUIET_MS - 1).len(), 1);
        assert!(touched.list(50_000 + PART_QUIET_MS).is_empty());
    }

    #[tokio::test]
    async fn crew_registry_presence_and_resume_roundtrip() {
        let dir = std::env::temp_dir().join(format!("cecil-crew-test-{}", uuid::Uuid::new_v4()));
        let svc = AgentService::open(ServiceConfig::new(&dir)).expect("open service");
        let crew = CrewRegistry::open(dir.join("agent"));
        let mut rx = svc.subscribe_events();

        let m1 =
            crew.register_or_touch(Some("sess-a"), None, None, Some("claude-code"), Some("p1"));
        let m2 = crew.register_or_touch(Some("sess-b"), None, None, Some("codex"), Some("p1"));
        assert_eq!(m1.name, "Agent");
        assert_eq!(m2.name, "Agent 1");
        assert_ne!(m1.color_index, m2.color_index);

        let p = crew.presence_start(
            &svc,
            &m1,
            Some("p1"),
            "edit",
            CallHints::of(&json!({
                "scene": "s1", "layer": "L1", "at": 1.5,
                "why": "  fade the   title in ", "next": "look at  the whole start",
            })),
        );
        assert_eq!(p.running, 1);
        assert_eq!(p.why.as_deref(), Some("fade the title in"));
        assert_eq!(
            (p.focused_layer.as_deref(), p.time_seconds),
            (Some("L1"), Some(1.5))
        );
        let ev = rx.try_recv().expect("presence event emitted");
        assert_eq!(ev["type"], "presence");
        assert_eq!(ev["presence"]["activeTool"], "edit");

        // Finished calls are kept for the crew view, newest last, at most MAX_RECENT_CALLS.
        for n in 0..(MAX_RECENT_CALLS + 3) {
            crew.record_call(
                &m1,
                Some("p1"),
                "look",
                Some(&format!("pass {n}")),
                n % 2 == 0,
                None,
            );
        }
        let edit_data = json!({ "rev": 7, "opsApplied": 4, "created": ["L1", "L2"] });
        crew.record_call(&m2, Some("p1"), "edit", None, true, Some(&edit_data));
        let snap = crew.snapshot();
        assert_eq!(snap.calls.len(), MAX_RECENT_CALLS);
        let last = snap.calls.last().expect("a call");
        assert_eq!(
            (last.agent_id.as_str(), last.verb.as_str()),
            (m2.id.as_str(), "edit")
        );
        assert!(last.ok && last.why.is_none());
        assert_eq!(last.rev, Some(7));
        assert_eq!(last.result.as_deref(), Some("4 changes, 2 new"));
        let check_data = json!({ "counts": { "error": 1, "warn": 2 } });
        assert_eq!(
            call_result_line("check", &check_data).as_deref(),
            Some("1 error, 2 warnings")
        );
        assert_eq!(call_result_line("status", &check_data), None);
        assert_eq!(snap.live[0].why.as_deref(), Some("fade the title in"));

        // Legacy LivePresence JSON without model/role deserializes with None defaults.
        let mut legacy_json = serde_json::to_value(&snap.live[0]).expect("serialize presence");
        let obj = legacy_json.as_object_mut().expect("object");
        obj.remove("model");
        obj.remove("role");
        let legacy: LivePresence =
            serde_json::from_value(legacy_json).expect("deserialize legacy presence");
        assert_eq!(legacy.model, None);
        assert_eq!(legacy.role, None);
        let re_encoded = serde_json::to_value(&legacy).expect("re-encode legacy presence");
        assert!(re_encoded.get("model").is_none());
        assert!(re_encoded.get("role").is_none());

        // What comes next stays known while the agent thinks, until its next call.
        let next = Some("look at the whole start");
        let done = crew.presence_done(&svc, &m1, Some("p1"), "edit", CallHints::default());
        assert_eq!((done.running, done.next.as_deref()), (0, next));
        let p = crew.presence_start(&svc, &m1, Some("p1"), "look", CallHints::default());
        assert_eq!(p.next, None);

        let work_dir = dir.join("work");
        std::fs::create_dir_all(&work_dir).unwrap();
        let sess = AppSession {
            app: "claude-code".to_string(),
            session: "session-12345678".to_string(),
            folder: work_dir.to_string_lossy().into_owned(),
            pid: None,
            agent: Some("sess-a".to_string()),
            at: Utc::now().to_rfc3339(),
        };
        let resume = crew
            .remember_resume_session(&svc, "p1", Some(sess))
            .await
            .expect("remember resume");
        assert!(resume.possible);
        assert_eq!(resume.session.as_ref().unwrap().app, "claude-code");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
