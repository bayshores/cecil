//! The helpers of Codex and Antigravity. Each one is a conversation of its own: its calls name that
//! conversation, and its log says what it is for and when it is done.

use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use cecil_store::usage::UsageApp;
use serde_json::Value;

use super::{Helper, HelperNews, HelperRegistry, HelperState, MAX_HELPERS, STOPPED, TOO_MANY};
use crate::types::{AgentError, CallerContext};
use crate::usage_logs::LogHomes;

/// The last line of a log is short; this holds it.
const END_OF_LOG: i64 = 64 * 1024;
/// The first line holds the model's whole instructions.
const MAX_FIRST_LINE: u64 = 1024 * 1024;

/// The news in one line of `codex exec --json`.
pub fn codex_news(message: &Value) -> Vec<HelperNews> {
    let item = &message["item"];
    if message["type"] != "item.completed" {
        return Vec::new();
    }
    match (item["type"].as_str(), item["tool"].as_str()) {
        (Some("collab_tool_call"), Some("spawn_agent")) => {
            let started = item["receiver_thread_ids"].as_array();
            let by = item["sender_thread_id"].as_str().map(str::to_string);
            (started.into_iter().flatten())
                .filter_map(Value::as_str)
                .map(|id| HelperNews::Started {
                    id: id.to_string(),
                    job: String::new(),
                    by: by.clone(),
                })
                .collect()
        }
        (Some("sub_agent_activity"), _) if item["kind"] == "completed" => {
            vec![HelperNews::SeeLogs { by: None }]
        }
        _ => Vec::new(),
    }
}

/// `/root/making_the_letters_brighter` as words.
fn job_words(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or_default();
    let words = name.replace('_', " ");
    let mut letters = words.trim().chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => String::new(),
    }
}

/// Where the helper with this log stands under its leader. None for a conversation of its own.
fn agent_path(log: &Path) -> Option<String> {
    let file = std::fs::File::open(log).ok()?;
    let mut line = String::new();
    BufReader::new(file.take(MAX_FIRST_LINE))
        .read_line(&mut line)
        .ok()?;
    let begun: Value = serde_json::from_str(&line).ok()?;
    Some(begun["payload"]["agent_path"].as_str()?.to_string())
}

/// What the helper with this log is for: Codex keeps its task secret, but not the name of it.
fn job_in(log: &Path) -> Option<String> {
    let job = job_words(&agent_path(log)?);
    (!job.is_empty()).then_some(job)
}

/// Whether this log of Codex is that of a helper: another agent writes to it, not the person.
pub(crate) fn is_codex_helper(log: &Path) -> bool {
    agent_path(log).is_some()
}

/// The folder where Antigravity keeps what belongs to one conversation.
fn agy_folder(logs: &LogHomes, id: &str) -> PathBuf {
    let own = logs.agy.with_file_name("brain").join(id);
    own.join(".system_generated")
}

/// What was said in an Antigravity conversation, line by line.
pub(crate) fn agy_transcript(logs: &LogHomes, id: &str) -> PathBuf {
    agy_folder(logs, id).join("logs/transcript.jsonl")
}

/// The helpers that the Antigravity conversation `by` started: the id and the job of each.
fn agy_helpers(logs: &LogHomes, by: &str) -> Vec<(String, String)> {
    let files = std::fs::read_dir(agy_folder(logs, by).join("subagents"));
    let mut files: Vec<PathBuf> = (files.into_iter().flatten().flatten())
        .map(|file| file.path())
        .collect();
    files.sort();
    let read = |file: PathBuf| {
        let helper: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
        let id = helper["conversationId"].as_str()?.to_string();
        let job = helper["subagentDescriptor"]["role"].as_str();
        Some((id, job.unwrap_or_default().trim().to_string()))
    };
    files.into_iter().filter_map(read).collect()
}

/// True when the last thing in a helper's log is the end of its work.
fn has_ended(logs: &LogHomes, id: &str) -> bool {
    let log = (logs.find(UsageApp::Codex, id)).unwrap_or_else(|| agy_transcript(logs, id));
    let end = || -> std::io::Result<Vec<u8>> {
        let mut file = std::fs::File::open(log)?;
        let long = file.metadata()?.len();
        file.seek(SeekFrom::End(-END_OF_LOG.min(long as i64)))?;
        let mut end = Vec::new();
        file.read_to_end(&mut end)?;
        Ok(end)
    };
    let end = end().unwrap_or_default();
    let mut lines = end.rsplit(|byte| *byte == b'\n');
    let last = lines.find(|line| !line.is_empty());
    last.and_then(|line| serde_json::from_slice::<Value>(line).ok())
        .is_some_and(|line| {
            let codex = line["payload"]["type"] == "task_complete";
            // An answer of the model that calls no tool.
            let agy = line["type"] == "PLANNER_RESPONSE" && line["status"] == "DONE";
            codex || (agy && line["tool_calls"].as_array().is_none_or(Vec::is_empty))
        })
}

impl HelperRegistry {
    /// What the logs say about the helpers of `run` since the last look: first who ended, then who
    /// the conversation `by` started.
    pub(super) fn see_logs(&self, run: &str, by: Option<&str>, logs: &LogHomes) -> Vec<HelperNews> {
        let known: Vec<(bool, Helper)> = {
            let inner = self.inner();
            let all = inner.helpers.iter();
            all.map(|known| (known.run == run, known.helper.clone()))
                .collect()
        };
        let at_work = |(own, helper): &&(bool, Helper)| *own && helper.state.is_at_work();
        let mut news: Vec<HelperNews> = (known.iter().filter(at_work))
            .filter(|(_, helper)| has_ended(logs, &helper.id))
            .map(|(_, helper)| HelperNews::Ended {
                id: helper.id.clone(),
                state: match helper.state {
                    HelperState::Stopping => HelperState::Stopped,
                    _ => HelperState::Done,
                },
            })
            .collect();
        let Some(by) = by else {
            return news;
        };
        // One that ended before cecil heard of it belongs to an earlier turn.
        let started = (agy_helpers(logs, by).into_iter())
            .filter(|(id, _)| !known.iter().any(|(_, helper)| helper.id == *id))
            .filter(|(id, _)| !has_ended(logs, id));
        news.extend(started.map(|(id, job)| HelperNews::Started {
            id,
            job,
            by: Some(by.to_string()),
        }));
        news
    }

    /// Helper `id` just started. With more than `most` at work it gets nothing to do.
    pub(super) fn turn_away_above(&self, most: u8, id: &str) {
        let mut inner = self.inner();
        let Some(at) = inner.helpers.iter().position(|known| known.helper.id == id) else {
            return;
        };
        let run = &inner.helpers[at].run;
        let own = inner.helpers.iter().filter(|known| known.run == *run);
        if own.filter(|known| known.helper.state.is_at_work()).count() > usize::from(most) {
            inner.helpers[at].helper.state = HelperState::TooMany;
        }
    }

    /// The caller for a call out of the conversation `thread`.
    pub(super) fn conversation_caller(
        &self,
        thread: &str,
        mut caller: CallerContext,
        logs: &LogHomes,
    ) -> Result<CallerContext, AgentError> {
        let own = caller.session_id.clone().unwrap_or_default();
        let mut inner = self.inner();
        let place = |inner: &super::Inner, id: &str| {
            inner.helpers.iter().position(|known| known.helper.id == id)
        };
        let Some(at) = place(&inner, thread) else {
            let mut helpers = inner.helpers.iter();
            let leads = helpers.any(|known| {
                known.by.as_deref() == Some(thread) && known.helper.state.is_at_work()
            });
            // A helper can call before the agent that leads: then it has its session already.
            caller.session_id = Some(inner.session_of(thread, own, leads));
            return Ok(caller);
        };
        match inner.helpers[at].helper.state {
            HelperState::Stopping | HelperState::Stopped => {
                return Err(AgentError::Stopped(STOPPED.to_string()));
            }
            HelperState::TooMany => return Err(AgentError::Stopped(TOO_MANY.to_string())),
            // The agent that leads gave it more to do.
            state => {
                if state != HelperState::Working {
                    inner.helpers[at].helper.state = HelperState::Working;
                }
            }
        }
        if inner.helpers[at].helper.job.is_empty() {
            let log = logs.find(UsageApp::Codex, thread);
            inner.helpers[at].helper.job = log.and_then(|log| job_in(&log)).unwrap_or_default();
        }
        // A helper of a helper stands beside the one that leads them all.
        let mut leader = inner.helpers[at].by.clone().unwrap_or_default();
        for _ in 0..MAX_HELPERS {
            match place(&inner, &leader).and_then(|at| inner.helpers[at].by.clone()) {
                Some(above) => leader = above,
                None => break,
            }
        }
        let job = inner.helpers[at].helper.job.clone();
        let leader = inner.session_of(&leader, own, true);
        caller.session_id = Some(format!("{leader}/{thread}"));
        caller.leader = Some(leader);
        caller.agent_id = None;
        if !job.is_empty() {
            caller.agent_name = Some(job);
        }
        Ok(caller)
    }
}

impl super::Inner {
    /// The cecil session that stands for the conversation `thread`: the one it has when
    /// `keep`, else `new`.
    fn session_of(&mut self, thread: &str, new: String, keep: bool) -> String {
        if let Some(at) = self.threads.iter().position(|(known, _)| known == thread) {
            if keep {
                return self.threads[at].1.clone();
            }
            self.threads.remove(at);
        }
        self.threads.push_back((thread.to_string(), new.clone()));
        if self.threads.len() > MAX_HELPERS {
            self.threads.pop_front();
        }
        new
    }
}
