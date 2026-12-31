//! The helper agents an agent starts itself: what each one is for, whether it still works, and
//! which cecil calls are its own.
//!
//! The words come from the stream of the app that cecil runs. A kind of line cecil does not know
//! gives no news, never an error.

use std::collections::{HashSet, VecDeque};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Notify;

use crate::AgentService;
use crate::crew::Leaves;
use crate::providers::ProviderKind;
use crate::types::{AgentError, CallerContext};
use crate::usage_logs::LogHomes;
use cecil_store::usage::UsageApp;

mod by_log;
pub use by_log::codex_news;
pub(crate) use by_log::{agy_transcript, is_codex_helper};

/// How many helpers, and how many of their calls, are remembered. The oldest go first.
const MAX_HELPERS: usize = 64;
const MAX_CALLS: usize = 256;
/// The most helpers at work at once, whatever the settings say.
const MAX_AT_ONCE: u8 = 4;
/// A call can reach cecil a moment before the line that says whose it is.
const WAIT_FOR_NEWS: Duration = Duration::from_millis(250);
/// What a helper hears that the person stopped.
const STOPPED: &str = "The person stopped you, and only you. Make no more calls, start nothing again, and end your work. What you changed before stays. Tell the agent that started you: this part stays as it is now, nobody does it again, and all other helpers go on.";

/// What a helper hears that is one too many.
const TOO_MANY: &str = "The person lets fewer helpers work at once, and enough others are at it. Make no more calls and end your work now: tell the agent that started you that this part is still to do.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HelperState {
    Working,
    /// The person stopped it, and its app has not said yet that it ended.
    Stopping,
    Done,
    Failed,
    Stopped,
    /// It started although enough others work.
    TooMany,
}

impl HelperState {
    /// True until its app said that it ended: it can still make calls.
    fn is_at_work(self) -> bool {
        matches!(self, Self::Working | Self::Stopping)
    }
}

/// One helper of an agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Helper {
    pub id: String,
    /// What it is for, in the words of the agent that started it.
    pub job: String,
    pub state: HelperState,
}

/// What one line of an agent's stream says about its helpers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "news", rename_all = "kebab-case")]
pub enum HelperNews {
    Started {
        id: String,
        job: String,
        /// The conversation that started it, in an app where each helper has its own.
        #[serde(default)]
        by: Option<String>,
    },
    Ended {
        id: String,
        state: HelperState,
    },
    /// A helper started or ended, and only the logs of the app say which. `by`: the conversation
    /// whose new helpers are to be looked for.
    SeeLogs {
        by: Option<String>,
    },
    /// A tool call and whose it is: a helper's, or the agent's own.
    Calls {
        call: String,
        helper: Option<String>,
    },
}

/// True for a line that a helper said or did, not the agent that leads.
pub fn is_from_helper(message: &Value) -> bool {
    message["parent_tool_use_id"].is_string()
}

/// True for the line with an answer of Claude Code, not one that only holds the word.
pub fn is_answer(line: &str) -> bool {
    line.contains("\"result\"")
        && serde_json::from_str::<Value>(line).is_ok_and(|message| message["type"] == "result")
}

/// The news in one line of `claude -p --output-format stream-json`.
pub fn claude_news(message: &Value) -> Vec<HelperNews> {
    let text = |key: &str| message[key].as_str().map(str::to_string);
    match (message["type"].as_str(), message["subtype"].as_str()) {
        (Some("system"), Some("task_started")) if message["task_type"] == "local_agent" => {
            let news = text("task_id").map(|id| HelperNews::Started {
                id,
                job: text("description").unwrap_or_default(),
                by: None,
            });
            news.into_iter().collect()
        }
        (Some("system"), Some("task_notification")) => {
            let state = match message["status"].as_str() {
                Some("completed") => HelperState::Done,
                Some("stopped" | "killed") => HelperState::Stopped,
                _ => HelperState::Failed,
            };
            let news = text("task_id").map(|id| HelperNews::Ended { id, state });
            news.into_iter().collect()
        }
        (Some("assistant"), _) => {
            let helper = text("agent_id").filter(|_| is_from_helper(message));
            let parts = message["message"]["content"].as_array();
            (parts.into_iter().flatten())
                .filter(|part| part["type"] == "tool_use")
                .filter_map(|part| part["id"].as_str())
                .map(|call| HelperNews::Calls {
                    call: call.to_string(),
                    helper: helper.clone(),
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

/// The helpers of one turn, for the program that runs it: the turn goes on while one works.
#[derive(Debug, Default)]
pub struct TurnHelpers {
    at_work: HashSet<String>,
    any: bool,
}

impl TurnHelpers {
    pub fn hear(&mut self, news: &HelperNews) {
        match news {
            HelperNews::Started { id, .. } => {
                self.any = true;
                self.at_work.insert(id.clone());
            }
            HelperNews::Ended { id, .. } => {
                self.at_work.remove(id);
            }
            HelperNews::SeeLogs { .. } | HelperNews::Calls { .. } => {}
        }
    }

    pub fn at_work(&self) -> bool {
        !self.at_work.is_empty()
    }

    /// True once this turn started a helper, whether or not it still works.
    pub fn any(&self) -> bool {
        self.any
    }
}

#[derive(Debug)]
struct Known {
    /// The run that started it: its chat, or its place in a team.
    run: String,
    /// The conversation that started it, when its app names one.
    by: Option<String>,
    helper: Helper,
}

#[derive(Debug, Default)]
struct Inner {
    helpers: VecDeque<Known>,
    calls: VecDeque<(String, Option<String>)>,
    /// The Codex conversations that called, each with its cecil session.
    threads: VecDeque<(String, String)>,
}

/// The helpers of every agent cecil runs.
#[derive(Debug, Default)]
pub struct HelperRegistry {
    inner: Mutex<Inner>,
    heard: Notify,
}

impl HelperRegistry {
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().expect("helpers lock poisoned")
    }

    pub fn hear(&self, run: &str, news: &HelperNews) {
        let mut inner = self.inner();
        match news {
            HelperNews::Started { id, job, by } => {
                inner.helpers.push_back(Known {
                    run: run.to_string(),
                    by: by.clone(),
                    helper: Helper {
                        id: id.clone(),
                        job: job.clone(),
                        state: HelperState::Working,
                    },
                });
                if inner.helpers.len() > MAX_HELPERS {
                    inner.helpers.pop_front();
                }
            }
            HelperNews::Ended { id, state } => {
                let mut known = inner.helpers.iter_mut();
                if let Some(known) = known.find(|known| known.helper.id == *id) {
                    known.helper.state = *state;
                }
            }
            HelperNews::SeeLogs { .. } => {}
            HelperNews::Calls { call, helper } => {
                inner.calls.push_back((call.clone(), helper.clone()));
                if inner.calls.len() > MAX_CALLS {
                    inner.calls.pop_front();
                }
            }
        }
        drop(inner);
        self.heard.notify_waiters();
    }

    /// The person stops helper `id`: its next call is refused. Gives the run that started it.
    fn stop(&self, id: &str) -> Option<String> {
        let mut inner = self.inner();
        let mut known = inner.helpers.iter_mut();
        let known = known
            .find(|known| known.helper.id == id && known.helper.state == HelperState::Working)?;
        known.helper.state = HelperState::Stopping;
        Some(known.run.clone())
    }

    /// The run is over, so its helpers are too. Gives those that still worked.
    fn run_ended(&self, run: &str) -> Vec<String> {
        let mut inner = self.inner();
        let own = inner.helpers.iter_mut().filter(|known| known.run == run);
        let left = own.filter(|known| known.helper.state.is_at_work());
        left.map(|known| {
            known.helper.state = HelperState::Stopped;
            known.helper.id.clone()
        })
        .collect()
    }

    /// `None` while nobody said whose call it is.
    fn caller_of(&self, call: &str) -> Option<Option<Helper>> {
        let inner = self.inner();
        let (_, id) = inner.calls.iter().rev().find(|(known, _)| known == call)?;
        let helper = id.as_ref().and_then(|id| {
            let mut known = inner.helpers.iter();
            known.find(|known| known.helper.id == *id)
        });
        Some(helper.map(|known| known.helper.clone()))
    }

    /// What the helper that calls with `session` is for; `None` once it no longer works.
    pub(crate) fn job_of(&self, session: &str) -> Option<String> {
        let (_, id) = session.rsplit_once('/')?;
        let inner = self.inner();
        let works =
            |known: &&Known| known.helper.id == id && known.helper.state == HelperState::Working;
        let known = inner.helpers.iter().find(works)?;
        Some(known.helper.job.clone())
    }

    fn any_at_work(&self) -> bool {
        let inner = self.inner();
        (inner.helpers.iter()).any(|known| known.helper.state.is_at_work())
    }

    /// The helper that makes `call`; `None` for a call of the agent itself.
    async fn who_calls(&self, call: &str) -> Option<Helper> {
        if !self.any_at_work() {
            return None;
        }
        let known = async {
            loop {
                let mut news = std::pin::pin!(self.heard.notified());
                news.as_mut().enable();
                if let Some(caller) = self.caller_of(call) {
                    return caller;
                }
                news.await;
            }
        };
        tokio::time::timeout(WAIT_FOR_NEWS, known).await.ok()?
    }

    /// The caller as the one who really calls: a helper has its own session, beside its leader's.
    /// Refused for a helper that the person stopped.
    pub async fn as_who_calls(
        &self,
        mut caller: CallerContext,
        logs: &LogHomes,
    ) -> Result<CallerContext, AgentError> {
        let own_talks = [UsageApp::Codex, UsageApp::Agy];
        let log = (caller.log.as_ref()).filter(|log| own_talks.contains(&log.app));
        if let Some(thread) = log.and_then(|log| log.session.clone()) {
            return self.conversation_caller(&thread, caller, logs);
        }
        let Some(call) = caller.call_id.as_deref() else {
            return Ok(caller);
        };
        if let Some(helper) = self.who_calls(call).await {
            if helper.state == HelperState::Stopping {
                return Err(AgentError::Stopped(STOPPED.to_string()));
            }
            let leader = caller.session_id.unwrap_or_default();
            caller.session_id = Some(format!("{leader}/{}", helper.id));
            caller.leader = Some(leader);
            caller.agent_id = None;
            if !helper.job.is_empty() {
                caller.agent_name = Some(helper.job);
            }
        }
        Ok(caller)
    }
}

impl AgentService {
    /// Takes in what a run says about its helpers. One that ended leaves the video.
    pub fn hear_helper(&self, run: &str, news: &HelperNews) {
        if let HelperNews::SeeLogs { by } = news {
            let logs = self.usage().logs();
            for news in self.helpers().see_logs(run, by.as_deref(), logs) {
                self.hear_helper(run, &news);
                if let HelperNews::Started { id, .. } = &news {
                    let at_once = self.dashboard_state().settings().compute.max_helper_agents;
                    self.helpers().turn_away_above(beside_leader(at_once), id);
                }
            }
            return;
        }
        self.helpers().hear(run, news);
        if let HelperNews::Ended { id, state } = news {
            let how = match state {
                HelperState::Done => Leaves::Done,
                HelperState::Failed => Leaves::CutOff,
                _ => Leaves::AtOnce,
            };
            self.crew().helper_left(self, id, how);
        }
    }

    /// The helper that is `agent` and still works, and the agent that started it; `None` for any
    /// other agent.
    pub fn helper_at_work(&self, agent: &str) -> Option<(String, Option<String>)> {
        let (id, leader) = self.crew().helper_of(agent)?;
        let inner = self.helpers().inner();
        let at_work =
            |known: &&Known| known.helper.id == id && known.helper.state == HelperState::Working;
        inner.helpers.iter().find(at_work)?;
        drop(inner);
        Some((id, leader))
    }

    /// Stops one helper for the person. An app that can hear it ends the helper; in every app its
    /// next call is refused. `false` when `agent` is no helper at work.
    pub fn stop_helper(&self, agent: &str) -> bool {
        let Some((id, _)) = self.helper_at_work(agent) else {
            return false;
        };
        let Some(run) = self.helpers().stop(&id) else {
            return false;
        };
        self.chat().stop_running_helper(&run, &id);
        self.crew().helper_left(self, &id, Leaves::AtOnce);
        true
    }

    /// A run is over, and with it every helper it still had.
    pub fn helpers_ended(&self, run: &str) {
        for id in self.helpers().run_ended(run) {
            self.crew().helper_left(self, &id, Leaves::CutOff);
        }
    }
}

/// How many helpers may work beside an agent that leads, when so many agents may work at once.
pub fn beside_leader(agents_at_once: u8) -> u8 {
    agents_at_once.saturating_sub(1).min(MAX_AT_ONCE)
}

/// What the person writes in front of a message to have the agent use helpers for it.
pub const SWARM: &str = "/swarm ";

/// True for a message of the person that asks for helpers, also behind what the app wrote in front
/// of it: a moment (`[0:02] `) or a line with the clips that were picked.
fn asks_for_helpers(message: &str) -> bool {
    message.lines().any(|line| {
        let after = line.strip_prefix('[').and_then(|tag| tag.split_once("] "));
        after.map_or(line, |(_, said)| said).starts_with(SWARM)
    })
}

/// `message` without the ask for helpers.
pub fn without_swarm(message: &str) -> String {
    match asks_for_helpers(message) {
        true => message.replacen(SWARM, "", 1),
        false => message.to_string(),
    }
}

/// What the agent gets for `message` of the person when it may lead `most` helpers. The chat keeps
/// only the message.
pub fn told_agent(message: &str, most: u8) -> String {
    if !asks_for_helpers(message) {
        return message.to_string();
    }
    let ask = match most {
        0 => "you cannot start any here. Do the work alone, and say so in your first sentence."
            .to_string(),
        _ => format!(
            "split it into parts that do not touch each other and start one helper for each, at \
             most {most} at once. When all are done, look at the whole video and fix what does not \
             fit together."
        ),
    };
    format!("The person wrote /swarm, so they want helpers for this: {ask}\n\n{message}")
}

/// What an agent of `app` hears about helpers: `most` may work at once. Nothing when it works
/// alone.
pub fn helper_rules(app: ProviderKind, most: u8) -> String {
    if most == 0 {
        return String::new();
    }
    // What it starts one with, which of its words the person reads, and an example of them.
    let (how, job_words, example) = match app {
        ProviderKind::ClaudeCode => (
            "with the Agent tool",
            "Its description",
            "Making the letters brighter",
        ),
        // It gives up when it looks for this tool among the ones it can list.
        ProviderKind::Codex => (
            "by calling your tool collaboration.spawn_agent directly (exec cannot reach it and \
             ALL_TOOLS does not list it)",
            "Its task_name",
            "making_the_letters_brighter",
        ),
        // The workers of its own swarm get none of cecil's tools.
        ProviderKind::Agy => (
            "with invoke_subagent and TypeName self (never with swarm or teamwork), told to use \
             only the MCP server cecil_app",
            "Its Role",
            "Making the letters brighter",
        ),
    };
    format!(
        "\n- You may start helpers {how}, at most {most} at once. Do it when parts of \
         the job do not touch each other, never for one small change. Tell each its part of the \
         video, what it leaves alone, and what the whole video should be. Tell each also that a note \
         of the person in the inbox of its cecil answers comes first, also outside its part, that \
         the person reads the why and next of its calls (a few everyday words about the video, no \
         codes like L2), and that it starts no helpers itself. {job_words} is what \
         the person reads beside it: one everyday sentence of 40 characters or fewer about the \
         video, like \"{example}\". You alone talk with the person. When all are \
         done, look at the whole video and fix what does not fit together."
    )
}

#[cfg(test)]
mod tests;
