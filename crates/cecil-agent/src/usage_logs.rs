//! Reads what an agent used from the log the agent keeps itself.
//!
//! Only the log of a session that called cecil is opened, and only numbers, the model, times and
//! ids are taken from it here. The words that a video's chat shows are read apart from this
//! (`terminal_words`), and the person can switch that off. A message counts from
//! the person's words to the agent's last answer, and only when cecil was called in it.
//! The reading is background work: a call only leaves a mark in memory.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use cecil_store::usage::{PlanLimit, StartedBy, Tokens, UsageApp};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::types::ENV_STARTED;

/// How far back the start of a message is looked for.
const BACK_BYTES: u64 = 256 * 1024 * 1024;
const BACK_CHUNK: u64 = 1024 * 1024;

/// Which agent called, and how its log is found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentLog {
    pub app: UsageApp,
    pub by: StartedBy,
    /// The agent's own name for the conversation, which is in the name of its log.
    pub session: Option<String>,
}

/// A session name that is safe to look for as a file name.
fn plain_id(id: &str) -> Option<String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
    ((8..=64).contains(&id.len()) && id.chars().all(plain)).then(|| id.to_string())
}

fn app_of(client: &str) -> UsageApp {
    match crate::providers::ProviderKind::parse(client) {
        Some(kind) => kind.usage_app(),
        None => UsageApp::Other,
    }
}

impl AgentLog {
    /// The agent this process works for: `client` as cecil knows it, `var` reads the environment.
    /// A plain command line with no agent around it is nobody's.
    pub fn of_process(client: Option<&str>, var: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let id = |name| var(name).and_then(|id| plain_id(&id));
        let by = match var(ENV_STARTED) {
            Some(_) => StartedBy::Cecil,
            None => StartedBy::Terminal,
        };
        let (codex, claude) = (id("CODEX_THREAD_ID"), id("CLAUDE_CODE_SESSION_ID"));
        // An agent started by another one has the variables of both: the program itself is sure.
        let app = match client.filter(|client| *client != "cli") {
            Some(client) => app_of(client),
            None if codex.is_some() => UsageApp::Codex,
            None if claude.is_some() => UsageApp::ClaudeCode,
            None => return None,
        };
        let session = match app {
            UsageApp::Codex => codex,
            UsageApp::ClaudeCode => claude,
            UsageApp::Agy | UsageApp::Other => None,
        };
        Some(Self { app, by, session })
    }

    /// The same for one tool call: Codex and Antigravity name their conversation in its `_meta`.
    pub fn of_call(client: Option<&str>, meta: &serde_json::Value) -> Option<Self> {
        let mut log = Self::of_process(client, |name| std::env::var(name).ok())?;
        if let Some(id) = meta["threadId"].as_str().and_then(plain_id) {
            log.app = UsageApp::Codex;
            log.session = Some(id);
        }
        let agy = &meta["antigravity.google/conversation_id"];
        if let Some(id) = agy.as_str().and_then(plain_id) {
            log.app = UsageApp::Agy;
            log.session = Some(id);
        }
        Some(log)
    }

    /// As one header line, `claude-code cecil <session>`.
    pub fn to_line(&self) -> String {
        let word = |value: serde_json::Value| value.as_str().unwrap_or("-").to_string();
        let app = serde_json::to_value(self.app).unwrap_or_default();
        let by = serde_json::to_value(self.by).unwrap_or_default();
        let session = self.session.as_deref().unwrap_or("-");
        format!("{} {} {session}", word(app), word(by))
    }

    pub fn from_line(line: &str) -> Option<Self> {
        let mut words = line.split_whitespace();
        let app = serde_json::from_value(words.next()?.into()).ok()?;
        let by = serde_json::from_value(words.next()?.into()).ok()?;
        let session = words.next().and_then(plain_id);
        Some(Self { app, by, session })
    }
}

/// Where the agents keep their logs.
#[derive(Clone, Debug)]
pub struct LogHomes {
    pub claude: PathBuf,
    pub codex: PathBuf,
    pub agy: PathBuf,
}

impl LogHomes {
    pub fn from_env() -> Self {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        let own = |var: &str, folder: &str| match std::env::var_os(var) {
            Some(path) if !path.is_empty() => PathBuf::from(path),
            _ => home.join(folder),
        };
        Self {
            claude: own("CLAUDE_CONFIG_DIR", ".claude").join("projects"),
            codex: own("CODEX_HOME", ".codex").join("sessions"),
            agy: home.join(".gemini/antigravity-cli/conversations"),
        }
    }

    /// The log of one session: a direct look at a few names, never a search through the logs.
    pub fn find(&self, app: UsageApp, session: &str) -> Option<PathBuf> {
        let folders = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten();
        let modified = |path: &PathBuf| path.metadata().and_then(|meta| meta.modified()).ok();
        match app {
            UsageApp::ClaudeCode => {
                let name = format!("{session}.jsonl");
                let logs = folders(&self.claude).map(|folder| folder.path().join(&name));
                logs.filter(|path| path.is_file()).max_by_key(modified)
            }
            UsageApp::Codex => {
                // The id starts with the time the session began, and the folders are days.
                let begun = i64::from_str_radix(session.replace('-', "").get(..12)?, 16).ok()?;
                let end = format!("{session}.jsonl");
                let day = 86_400_000;
                [begun, begun - day, begun + day]
                    .into_iter()
                    .find_map(|at| {
                        let day = cecil_store::usage::day_of(at).replace('-', "/");
                        folders(&self.codex.join(day))
                            .map(|file| file.path())
                            .find(|path| path.to_string_lossy().ends_with(&end))
                    })
            }
            UsageApp::Agy => {
                let log = self.agy.join(format!("{session}.db"));
                log.is_file().then_some(log)
            }
            UsageApp::Other => None,
        }
    }

    /// The logs of the helpers a Claude Code session started, by itself or in a workflow, changed
    /// since `from`.
    pub fn helpers(&self, log: &Path, from: i64) -> Vec<PathBuf> {
        let inside = |folder: &Path| {
            let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
            entries.map(|entry| entry.path()).collect::<Vec<_>>()
        };
        let folder = log.with_extension("").join("subagents");
        let workflows = inside(&folder.join("workflows"));
        let late = |path: &PathBuf| {
            let modified = path.metadata().and_then(|meta| meta.modified()).ok();
            let modified = modified.and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
            modified.is_some_and(|at| at.as_millis() as i64 >= from)
        };
        // A workflow keeps its own notes beside them.
        let is_log = |path: &PathBuf| {
            let name = path.file_name().and_then(|name| name.to_str());
            name.is_some_and(|name| name.starts_with("agent-") && name.ends_with(".jsonl"))
        };
        let folders = std::iter::once(&folder).chain(&workflows);
        let files = folders.flat_map(|folder| inside(folder));
        files.filter(is_log).filter(late).collect()
    }
}

/// One answer of the model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    /// Calls between these times (ms since 1970) belong to this answer.
    pub from: i64,
    pub to: i64,
    pub model: Option<String>,
    pub tokens: Tokens,
    /// The maker's faster and more expensive service.
    pub fast: bool,
    /// The answer called a cecil tool by name.
    pub calls_cecil: bool,
}

/// What a log says, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    /// The person wrote something: a new message begins.
    Asked,
    Step(Step),
}

#[derive(Deserialize)]
pub(crate) struct Line<'a> {
    #[serde(default)]
    pub timestamp: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    // Claude Code
    #[serde(default)]
    pub uuid: Option<String>,
    #[serde(default, rename = "isSidechain")]
    pub is_sidechain: Option<bool>,
    #[serde(default, borrow)]
    pub attachment: Option<&'a RawValue>,
    #[serde(default, rename = "isMeta")]
    is_meta: Option<bool>,
    #[serde(default, rename = "isCompactSummary")]
    pub is_summary: Option<bool>,
    #[serde(default)]
    pub origin: Option<Origin>,
    #[serde(default, borrow)]
    pub message: Option<&'a RawValue>,
    // Codex
    #[serde(default, borrow)]
    pub payload: Option<&'a RawValue>,
}

#[derive(Deserialize)]
pub(crate) struct Origin {
    #[serde(default)]
    pub kind: String,
}

#[derive(Deserialize)]
struct Message<'a> {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    usage: Option<ClaudeUsage>,
    #[serde(default, borrow)]
    content: Option<&'a RawValue>,
}

/// One part of a message: only what kind it is and which tool it names.
#[derive(Deserialize)]
struct Part {
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ClaudeUsage {
    input_tokens: u64,
    cache_read_input_tokens: u64,
    cache_creation_input_tokens: u64,
    output_tokens: u64,
    cache_creation: Option<CacheCreation>,
    speed: Option<String>,
    iterations: Option<Vec<ClaudeUsage>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CacheCreation {
    ephemeral_1h_input_tokens: u64,
}

impl ClaudeUsage {
    /// The rounds of one answer hold the numbers; the sum above them is sometimes 0.
    fn tokens(&self) -> Tokens {
        if let Some(rounds) = self.iterations.as_deref().filter(|all| !all.is_empty()) {
            let mut sum = Tokens::default();
            for round in rounds {
                sum += round.tokens();
            }
            return sum;
        }
        let hour = self.cache_creation.as_ref();
        Tokens {
            new_input: self.input_tokens,
            cache_read: self.cache_read_input_tokens,
            cache_write: self.cache_creation_input_tokens,
            cache_write_hour: hour.map_or(0, |cache| cache.ephemeral_1h_input_tokens),
            output: self.output_tokens,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CodexPayload {
    #[serde(rename = "type")]
    kind: String,
    model: Option<String>,
    info: Option<CodexInfo>,
    rate_limits: Option<CodexLimits>,
}

#[derive(Deserialize)]
struct CodexInfo {
    total_token_usage: CodexUsage,
    last_token_usage: CodexUsage,
}

/// What Codex says it used. Its input holds the cached part too.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct CodexUsage {
    input_tokens: u64,
    cached_input_tokens: u64,
    cache_write_input_tokens: u64,
    output_tokens: u64,
}

impl CodexUsage {
    pub fn tokens(&self) -> Tokens {
        let cached = self.cached_input_tokens + self.cache_write_input_tokens;
        Tokens {
            new_input: self.input_tokens.saturating_sub(cached),
            cache_read: self.cached_input_tokens,
            cache_write: self.cache_write_input_tokens,
            cache_write_hour: 0,
            output: self.output_tokens,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CodexLimits {
    primary: Option<CodexLimit>,
    secondary: Option<CodexLimit>,
}

#[derive(Deserialize)]
struct CodexLimit {
    used_percent: f64,
    window_minutes: u64,
    resets_at: i64,
}

pub(crate) fn ms_of(timestamp: Option<&str>) -> Option<i64> {
    let time = chrono::DateTime::parse_from_rfc3339(timestamp?).ok()?;
    Some(time.timestamp_millis())
}

/// Turns the lines of one log into what was said, and remembers what the next line needs.
#[derive(Debug)]
pub struct LogReader {
    app: UsageApp,
    /// Claude Code writes one answer in several lines: the answer that is still being written. One
    /// of Antigravity stays open until the next begins, for the tools it calls.
    open: Option<(String, Step)>,
    /// The answer closed last, whose lines are done.
    closed: Option<String>,
    /// Codex names the model once for many answers, and repeats its last numbers.
    model: Option<String>,
    before: i64,
    total: Option<CodexUsage>,
    pub limits: Vec<PlanLimit>,
}

impl LogReader {
    pub fn new(app: UsageApp) -> Self {
        Self {
            app,
            open: None,
            closed: None,
            model: None,
            before: i64::MIN,
            total: None,
            limits: Vec::new(),
        }
    }

    pub fn read(&mut self, line: &str, out: &mut Vec<Said>) {
        match self.app {
            UsageApp::ClaudeCode => self.read_claude(line, out),
            UsageApp::Codex => self.read_codex(line, out),
            UsageApp::Agy | UsageApp::Other => {}
        }
    }

    /// The agent wrote nothing for a while: the open answer is done.
    pub fn close(&mut self, at: i64, out: &mut Vec<Said>) {
        if let Some((id, mut step)) = self.open.take() {
            step.to = at.max(step.from + 1);
            self.closed = Some(id);
            out.push(Said::Step(step));
        }
    }

    pub(crate) fn begin(&mut self, id: String, step: Step) {
        self.open = Some((id, step));
    }

    fn read_claude(&mut self, line: &str, out: &mut Vec<Said>) {
        if !line.contains("\"user\"") && !line.contains("\"usage\"") {
            return;
        }
        let Ok(line) = serde_json::from_str::<Line>(line) else {
            return;
        };
        let Some(at) = ms_of(line.timestamp.as_deref()) else {
            return;
        };
        if asked_claude(&line) {
            self.close(at, out);
            out.push(Said::Asked);
            return;
        }
        if line.kind != "assistant" {
            return;
        }
        let message = line
            .message
            .map(|raw| serde_json::from_str::<Message>(raw.get()));
        let Some(Ok(message)) = message else { return };
        let (Some(id), Some(usage)) = (message.id, message.usage) else {
            return;
        };
        if message.model.as_deref() == Some("<synthetic>") || self.closed.as_ref() == Some(&id) {
            return;
        }
        if self.open.as_ref().is_none_or(|(open, _)| *open != id) {
            self.close(at, out);
            let step = Step {
                from: at,
                ..Step::default()
            };
            self.open = Some((id, step));
        }
        let Some((_, step)) = &mut self.open else {
            return;
        };
        step.model = message.model;
        step.fast = usage.speed.as_deref() == Some("fast");
        // Later lines of an answer have the final numbers.
        let tokens = usage.tokens();
        if tokens.output >= step.tokens.output {
            step.tokens = tokens;
        }
        step.calls_cecil |= parts(message.content).iter().any(|part| {
            let name = part.name.as_deref().unwrap_or_default();
            part.kind == "tool_use" && name.starts_with("mcp__") && name.contains("cecil")
        });
    }

    fn read_codex(&mut self, line: &str, out: &mut Vec<Said>) {
        const KINDS: [&str; 3] = ["\"turn_context\"", "\"task_started\"", "\"token_count\""];
        if !KINDS.iter().any(|kind| line.contains(kind)) {
            return;
        }
        let Ok(line) = serde_json::from_str::<Line>(line) else {
            return;
        };
        let Some(at) = ms_of(line.timestamp.as_deref()) else {
            return;
        };
        let payload = line.payload.map(|raw| serde_json::from_str(raw.get()));
        let Some(Ok(payload)) = payload else { return };
        let payload: CodexPayload = payload;
        match (line.kind.as_str(), payload.kind.as_str()) {
            ("turn_context", _) => self.model = payload.model.or(self.model.take()),
            ("event_msg", "task_started") => {
                self.before = at;
                out.push(Said::Asked);
            }
            ("event_msg", "token_count") => {
                if let Some(limits) = payload.rate_limits {
                    let limits = [limits.primary, limits.secondary].into_iter().flatten();
                    self.limits = limits
                        .map(|limit| PlanLimit {
                            minutes: limit.window_minutes,
                            used: Some(limit.used_percent / 100.0),
                            resets_at: limit.resets_at * 1000,
                            heard_at: at,
                        })
                        .collect();
                }
                let Some(info) = payload.info else { return };
                if self.total == Some(info.total_token_usage) {
                    return;
                }
                self.total = Some(info.total_token_usage);
                out.push(Said::Step(Step {
                    from: self.before,
                    to: at,
                    model: self.model.clone(),
                    tokens: info.last_token_usage.tokens(),
                    ..Step::default()
                }));
                self.before = at;
            }
            _ => {}
        }
    }
}

fn parts(content: Option<&RawValue>) -> Vec<Part> {
    let list = content.filter(|raw| raw.get().starts_with('['));
    list.and_then(|raw| serde_json::from_str(raw.get()).ok())
        .unwrap_or_default()
}

/// Whether a line of Claude Code's log is the person's own message.
pub(crate) fn asked_claude(line: &Line) -> bool {
    if line.kind != "user" || line.is_meta == Some(true) || line.is_summary == Some(true) {
        return false;
    }
    if line
        .origin
        .as_ref()
        .is_some_and(|from| from.kind != "human")
    {
        return false;
    }
    let message = line
        .message
        .map(|raw| serde_json::from_str::<Message>(raw.get()));
    let Some(Ok(message)) = message else {
        return false;
    };
    let results = parts(message.content);
    !results.iter().any(|part| part.kind == "tool_result")
}

/// Whether a line begins a message, and when.
fn begins(app: UsageApp, line: &[u8]) -> Option<i64> {
    let text = std::str::from_utf8(line).ok()?;
    let kind = match app {
        UsageApp::ClaudeCode => "\"user\"",
        _ => "\"task_started\"",
    };
    if !text.contains(kind) {
        return None;
    }
    let line = serde_json::from_str::<Line>(text).ok()?;
    let begins = match app {
        UsageApp::ClaudeCode => asked_claude(&line),
        _ => line.kind == "event_msg",
    };
    begins.then(|| ms_of(line.timestamp.as_deref())).flatten()
}

/// Where the message that was going on at `at` begins, looked for from the end of the log.
pub fn start_of_message(path: &Path, app: UsageApp, at: i64) -> std::io::Result<u64> {
    if app == UsageApp::Agy {
        return crate::usage_agy::start_of_message(path, at);
    }
    let mut file = File::open(path)?;
    let mut pos = file.metadata()?.len();
    let stop = pos.saturating_sub(BACK_BYTES);
    // The first line of what was read so far, whose beginning is further up.
    let mut rest: Vec<u8> = Vec::new();
    let mut line_start = pos;
    while pos > stop {
        let size = BACK_CHUNK.min(pos - stop);
        pos -= size;
        file.seek(SeekFrom::Start(pos))?;
        let mut chunk = vec![0; size as usize];
        file.read_exact(&mut chunk)?;
        let mut end = chunk.len();
        while let Some(cut) = chunk[..end].iter().rposition(|byte| *byte == b'\n') {
            rest.splice(0..0, chunk[cut + 1..end].iter().copied());
            line_start = pos + cut as u64 + 1;
            if begins(app, &rest).is_some_and(|begun| begun <= at) {
                return Ok(line_start);
            }
            rest.clear();
            end = cut;
        }
        rest.splice(0..0, chunk[..end].iter().copied());
        if pos == 0 && begins(app, &rest).is_some_and(|begun| begun <= at) {
            return Ok(0);
        }
    }
    Ok(if stop == 0 { 0 } else { line_start })
}

/// Reads the whole lines after `offset` and gives the new offset. A line that is still being
/// written is left for the next time. Antigravity's log has steps in place of lines.
pub fn read_on(
    path: &Path,
    offset: u64,
    reader: &mut LogReader,
    out: &mut Vec<Said>,
) -> std::io::Result<u64> {
    if reader.app == UsageApp::Agy {
        return crate::usage_agy::read_on(path, offset, reader, out);
    }
    whole_lines(path, offset, |line| reader.read(line, out))
}

/// Gives each whole line after `offset` to `take`, and answers with the new offset.
pub(crate) fn whole_lines(
    path: &Path,
    offset: u64,
    mut take: impl FnMut(&str),
) -> std::io::Result<u64> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(offset))?;
    let mut lines = BufReader::with_capacity(256 * 1024, file);
    let (mut line, mut at) = (Vec::new(), offset);
    loop {
        line.clear();
        let size = lines.read_until(b'\n', &mut line)?;
        if line.last() != Some(&b'\n') {
            return Ok(at);
        }
        at += size as u64;
        if let Ok(text) = std::str::from_utf8(&line) {
            take(text);
        }
    }
}
