//! The helpers of Codex. Each one is a conversation of its own that starts its own cecil, so its
//! calls name that conversation and not the agent that leads.

use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use cecil_store::usage::UsageApp;
use serde_json::Value;

use super::{HelperNews, HelperRegistry, HelperState, MAX_HELPERS, STOPPED};
use crate::types::{AgentError, CallerContext};
use crate::usage_logs::LogHomes;

/// The last line of a log is short; this holds it.
const END_OF_LOG: i64 = 64 * 1024;
/// The first line holds the model's whole instructions.
const MAX_FIRST_LINE: u64 = 1024 * 1024;

/// How a Codex agent starts a helper. Its tool stands beside the ones it can list, and it gives up
/// when it looks for it there.
pub(super) const HOW: &str = "by calling your tool collaboration.spawn_agent directly (exec cannot \
    reach it and ALL_TOOLS does not list it)";
/// Which words of the start the person reads.
pub(super) const JOB_WORDS: &str = "Its task_name";
pub(super) const JOB_EXAMPLE: &str = "making_the_letters_brighter";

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
            vec![HelperNews::OneEnded]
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

/// What the helper with this log is for: Codex keeps its task secret, but not the name of it.
fn job_in(log: &Path) -> Option<String> {
    let file = std::fs::File::open(log).ok()?;
    let mut line = String::new();
    BufReader::new(file.take(MAX_FIRST_LINE))
        .read_line(&mut line)
        .ok()?;
    let begun: Value = serde_json::from_str(&line).ok()?;
    let job = job_words(begun["payload"]["agent_path"].as_str()?);
    (!job.is_empty()).then_some(job)
}

/// True when the last thing in the log is the end of its work.
fn has_ended(log: &Path) -> bool {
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
        .is_some_and(|line| line["payload"]["type"] == "task_complete")
}

impl HelperRegistry {
    /// One helper of `run` ended, and Codex does not say which: their logs do.
    pub(super) fn which_ended(&self, run: &str, logs: &LogHomes) -> Vec<HelperNews> {
        let inner = self.inner();
        let own = inner.helpers.iter().filter(|known| known.run == run);
        let at_work = own.filter(|known| known.helper.state.is_at_work());
        let at_work: Vec<_> = at_work.map(|known| known.helper.clone()).collect();
        drop(inner);
        let ended = at_work.into_iter().filter(|helper| {
            (logs.find(UsageApp::Codex, &helper.id)).is_some_and(|log| has_ended(&log))
        });
        ended
            .map(|helper| HelperNews::Ended {
                id: helper.id,
                state: match helper.state {
                    HelperState::Stopping => HelperState::Stopped,
                    _ => HelperState::Done,
                },
            })
            .collect()
    }

    /// The caller for a call out of the Codex conversation `thread`.
    pub(super) fn codex_caller(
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
    /// The cecil session that stands for the Codex conversation `thread`: the one it has when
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
