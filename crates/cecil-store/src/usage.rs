//! What the agents used, as numbers: `<dataRoot>/agent/usage/<year-month>.jsonl`, one line for the
//! work of one kind on one video between two readings of an agent's log. No words of a
//! conversation are ever in here.
//!
//! Limits: a month older than [`KEPT_DAYS`] becomes one line for each day, video, model and kind of
//! work (`<year-month>.days.jsonl`), and all files together stay under [`MAX_BYTES`], the oldest
//! month deleted first.

use std::collections::BTreeMap;
use std::ops::AddAssign;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{DateTime, Datelike, Local, TimeZone, Utc};
use serde::{Deserialize, Serialize};

use crate::{FILE_MODE, append_private, ensure_private_dir, write_atomic_fast};

/// Lines stay as they are for so long, then become day totals.
pub const KEPT_DAYS: i64 = 90;
const MAX_BYTES: u64 = 20 * 1024 * 1024;
const DAY_MS: i64 = 86_400_000;
const LIMITS_FILE: &str = "limits.json";

/// An agent app whose numbers cecil can read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UsageApp {
    ClaudeCode,
    Codex,
    Agy,
    Other,
}

/// The step of making a video that tokens went into.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkKind {
    Ideas,
    Storyboard,
    Drawing,
    Edits,
    Checking,
    Export,
}

impl WorkKind {
    /// Every kind, in the order a video is made.
    pub const ALL: [Self; 6] = [
        Self::Ideas,
        Self::Storyboard,
        Self::Drawing,
        Self::Edits,
        Self::Checking,
        Self::Export,
    ];
}

/// Who started the agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StartedBy {
    Cecil,
    Terminal,
}

/// Token counts of one kind each. Cache reads are the conversation read again at every step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Tokens {
    pub new_input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// The part of `cache_write` that is kept for an hour, which costs more.
    pub cache_write_hour: u64,
    pub output: u64,
}

impl Tokens {
    /// All but the cache reads, which are many times larger and would hide the rest.
    pub fn total(&self) -> u64 {
        self.new_input + self.cache_write + self.output
    }

    /// What is more here than in an earlier count of the same work.
    pub fn since(&self, earlier: &Self) -> Self {
        Self {
            new_input: self.new_input.saturating_sub(earlier.new_input),
            cache_read: self.cache_read.saturating_sub(earlier.cache_read),
            cache_write: self.cache_write.saturating_sub(earlier.cache_write),
            cache_write_hour: (self.cache_write_hour).saturating_sub(earlier.cache_write_hour),
            output: self.output.saturating_sub(earlier.output),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.total() + self.cache_read == 0
    }
}

impl AddAssign for Tokens {
    fn add_assign(&mut self, more: Self) {
        self.new_input += more.new_input;
        self.cache_read += more.cache_read;
        self.cache_write += more.cache_write;
        self.cache_write_hour += more.cache_write_hour;
        self.output += more.output;
    }
}

/// One line of the file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageRow {
    /// When the last of it was used (ms since 1970).
    pub at: i64,
    pub app: UsageApp,
    pub by: StartedBy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub work: WorkKind,
    #[serde(flatten)]
    pub tokens: Tokens,
    /// The agent's session, so that a log read again after a restart is not counted twice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// What the same tokens cost at the maker's API price, when the price is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usd: Option<f64>,
    /// The agent worked and gave no numbers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unknown: bool,
}

/// How much of one limit of a plan is used.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanLimit {
    /// How long the limit runs before it starts over.
    pub minutes: u64,
    /// 0 to 1, when the agent says it.
    pub used: Option<f64>,
    /// When it starts over (ms since 1970).
    pub resets_at: i64,
    /// When the agent said so (ms since 1970).
    pub heard_at: i64,
}

/// The kept numbers of one data folder.
#[derive(Debug)]
pub struct UsageLedger {
    dir: PathBuf,
    write: Mutex<()>,
}

fn local_day(ms: i64) -> DateTime<Local> {
    Utc.timestamp_millis_opt(ms)
        .single()
        .unwrap_or_default()
        .with_timezone(&Local)
}

/// The day a moment is on where the person is, `2026-12-29`.
pub fn day_of(ms: i64) -> String {
    local_day(ms).format("%Y-%m-%d").to_string()
}

fn month_of(ms: i64) -> String {
    let day = local_day(ms);
    format!("{:04}-{:02}", day.year(), day.month())
}

/// The month in a file's name, for the files of this ledger.
fn month_in(path: &Path) -> Option<&str> {
    let name = path.file_name()?.to_str()?;
    let month = name.strip_suffix(".jsonl")?;
    let month = month.strip_suffix(".days").unwrap_or(month);
    (month.len() == 7 && month.as_bytes()[4] == b'-').then_some(month)
}

fn rows_in(path: &Path) -> Vec<UsageRow> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let rows = text.lines();
    // A line cut off by a crash is left out.
    rows.filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn lines_of(rows: &[UsageRow]) -> String {
    let lines = rows
        .iter()
        .filter_map(|row| serde_json::to_string(row).ok());
    lines.map(|line| line + "\n").collect()
}

impl UsageLedger {
    pub fn new(agent_dir: &Path) -> Self {
        Self {
            dir: agent_dir.join("usage"),
            write: Mutex::new(()),
        }
    }

    /// The files, oldest month first.
    fn files(&self) -> Vec<PathBuf> {
        let folder = std::fs::read_dir(&self.dir).into_iter().flatten().flatten();
        let mut files: Vec<PathBuf> = folder
            .map(|entry| entry.path())
            .filter(|path| month_in(path).is_some())
            .collect();
        files.sort();
        files
    }

    pub fn append(&self, rows: &[UsageRow]) -> std::io::Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let _one = self.write.lock().unwrap_or_else(|e| e.into_inner());
        ensure_private_dir(&self.dir)?;
        let mut months: BTreeMap<String, Vec<UsageRow>> = BTreeMap::new();
        for row in rows {
            months
                .entry(month_of(row.at))
                .or_default()
                .push(row.clone());
        }
        for (month, rows) in months {
            let file = self.dir.join(format!("{month}.jsonl"));
            append_private(&file, lines_of(&rows).as_bytes())?;
        }
        Ok(())
    }

    /// Changes when something was added: the size and time of every file.
    pub fn stamp(&self) -> Vec<(u64, Option<std::time::SystemTime>)> {
        let files = self.files().into_iter().chain([self.dir.join(LIMITS_FILE)]);
        files
            .filter_map(|file| file.metadata().ok())
            .map(|meta| (meta.len(), meta.modified().ok()))
            .collect()
    }

    /// Everything used from `from` on, oldest first.
    pub fn since(&self, from: i64) -> Vec<UsageRow> {
        let first = month_of(from);
        let files = self.files().into_iter();
        let mut rows: Vec<UsageRow> = files
            .filter(|file| month_in(file).is_some_and(|month| month >= first.as_str()))
            .flat_map(|file| rows_in(&file))
            .filter(|row| row.at >= from)
            .collect();
        rows.sort_by_key(|row| row.at);
        rows
    }

    /// Up to when a session was counted.
    pub fn counted_until(&self, session: &str) -> i64 {
        let files = self.files();
        // A session is seldom older than last month.
        let rows = files.iter().rev().take(2).flat_map(|file| rows_in(file));
        rows.filter(|row| row.session.as_deref() == Some(session))
            .map(|row| row.at)
            .max()
            .unwrap_or(i64::MIN)
    }

    /// Keep the files small: old months become day totals, and the oldest go past the size limit.
    pub fn tidy(&self, now: i64) -> std::io::Result<()> {
        let _one = self.write.lock().unwrap_or_else(|e| e.into_inner());
        let old = month_of(now - KEPT_DAYS * DAY_MS);
        for file in self.files() {
            let Some(month) = month_in(&file).map(str::to_string) else {
                continue;
            };
            let days = self.dir.join(format!("{month}.days.jsonl"));
            if month >= old || file == days {
                continue;
            }
            let mut sums: BTreeMap<_, UsageRow> = BTreeMap::new();
            for mut row in rows_in(&days).into_iter().chain(rows_in(&file)) {
                row.session = None;
                let key = (
                    day_of(row.at),
                    (row.app, row.by, row.work, row.unknown, row.usd.is_some()),
                    row.project.clone(),
                    row.model.clone(),
                );
                match sums.get_mut(&key) {
                    Some(sum) => {
                        sum.tokens += row.tokens;
                        sum.usd = sum.usd.zip(row.usd).map(|(all, more)| all + more);
                        sum.at = sum.at.max(row.at);
                    }
                    None => {
                        sums.insert(key, row);
                    }
                }
            }
            let sums: Vec<UsageRow> = sums.into_values().collect();
            write_atomic_fast(&days, lines_of(&sums).as_bytes(), FILE_MODE)?;
            std::fs::remove_file(&file)?;
        }
        let size = |file: &PathBuf| std::fs::metadata(file).map_or(0, |meta| meta.len());
        let files = self.files();
        let mut all: u64 = files.iter().map(size).sum();
        // The newest file is never deleted.
        for file in files.iter().take(files.len().saturating_sub(1)) {
            if all <= MAX_BYTES {
                break;
            }
            all -= size(file);
            std::fs::remove_file(file)?;
        }
        Ok(())
    }

    /// What the agents last said about their plans.
    pub fn limits(&self) -> BTreeMap<UsageApp, Vec<PlanLimit>> {
        std::fs::read(self.dir.join(LIMITS_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Keep what an agent said about its plan. A limit it did not name this time stays.
    pub fn keep_limits(&self, app: UsageApp, heard: &[PlanLimit]) -> std::io::Result<()> {
        let _one = self.write.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = self.limits();
        let kept = all.entry(app).or_default();
        for limit in heard {
            match kept.iter_mut().find(|old| old.minutes == limit.minutes) {
                Some(old) if old.heard_at > limit.heard_at => {}
                Some(old) => *old = *limit,
                None => kept.push(*limit),
            }
        }
        kept.sort_by_key(|limit| limit.minutes);
        ensure_private_dir(&self.dir)?;
        let text = serde_json::to_vec(&all).map_err(std::io::Error::other)?;
        write_atomic_fast(&self.dir.join(LIMITS_FILE), &text, FILE_MODE).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(at: i64, output: u64) -> UsageRow {
        UsageRow {
            at,
            app: UsageApp::Codex,
            by: StartedBy::Terminal,
            project: Some("p".into()),
            model: Some("m".into()),
            work: WorkKind::Edits,
            tokens: Tokens {
                output,
                ..Tokens::default()
            },
            session: Some("s".into()),
            usd: Some(output as f64),
            unknown: false,
        }
    }

    #[test]
    fn old_months_become_day_totals_and_nothing_is_lost() {
        let dir = std::env::temp_dir().join(format!("cecil-usage-{}", uuid::Uuid::new_v4()));
        let ledger = UsageLedger::new(&dir);
        let now = 1_798_580_000_000;
        let old = now - 200 * DAY_MS;
        let rows = [row(old, 1), row(old + 1, 2), row(now - 5, 4), row(now, 8)];
        ledger.append(&rows).expect("append");
        assert_eq!(ledger.counted_until("s"), now);
        ledger.tidy(now).expect("tidy");
        ledger.tidy(now).expect("again");
        let kept = ledger.since(0);
        let outputs: Vec<u64> = kept.iter().map(|row| row.tokens.output).collect();
        assert_eq!(outputs, [3, 4, 8]);
        assert_eq!(kept[0].usd, Some(3.0));

        let limit = |minutes, used, heard_at| PlanLimit {
            minutes,
            used: Some(used),
            resets_at: now,
            heard_at,
        };
        let app = UsageApp::Codex;
        ledger
            .keep_limits(app, &[limit(300, 0.5, 2)])
            .expect("keep");
        let late = [limit(300, 0.1, 1), limit(10_080, 0.2, 1)];
        ledger.keep_limits(app, &late).expect("keep");
        assert_eq!(ledger.limits()[&app], [limit(300, 0.5, 2), late[1]]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
