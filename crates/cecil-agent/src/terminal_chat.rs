//! The conversation with an agent in a terminal, in the chat of the video it works on.
//!
//! A turn of that conversation belongs to a video once the agent called cecil for the video in it;
//! until then its words wait in memory, and without a call they are dropped. The log is read only
//! while the agent works: its next call starts the reading again.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, UNIX_EPOCH};

use cecil_store::usage::{StartedBy, UsageApp};
use chrono::Utc;

use crate::AgentService;
use crate::chat::{ChatRole, FromTerminal, TerminalMessage};
use crate::helpers::{agy_transcript, is_codex_helper};
use crate::providers::ProviderKind;
use crate::terminal_words::{Heard, Words, heard_in};
use crate::types::AgentError;
use crate::usage_logs::{AgentLog, LogHomes, start_of_message, whole_lines};

const EVERY: Duration = Duration::from_secs(2);
const EVERY_QUIET: Duration = Duration::from_secs(10);
/// A log that did not grow for so long is looked at less often, and later not at all.
const QUIET_MS: i64 = 60_000;
const GIVE_UP_MS: i64 = 60 * 60 * 1000;
/// The log says what a call belongs to, and what came after it, a moment later.
const LOG_WAIT_MS: i64 = 30_000;
/// An agent that wrote nothing for so long may be gone: a closed terminal says no goodbye.
const GONE_MS: i64 = 10 * 60 * 1000;
/// How much later than a call its log can have it.
const LOG_LATE_MS: i64 = 6_000;
/// How much of the end of a log is searched for a call.
const END_OF_LOG: u64 = 4 * 1024 * 1024;
/// Most conversations remembered, and most messages of one turn that wait for a call.
const MAX_TALKS: usize = 32;
const MAX_WAITING: usize = 200;

type Key = (ProviderKind, String);

/// The agent called cecil for a video.
#[derive(Clone, Debug)]
struct Call {
    at: i64,
    project: String,
}

/// Words of the turn that goes on.
#[derive(Debug)]
struct Said {
    role: ChatRole,
    words: Words,
    /// The videos whose chat has it.
    kept_in: Vec<String>,
}

/// One conversation in a terminal.
#[derive(Debug, Default)]
struct Talk {
    log: Option<PathBuf>,
    offset: u64,
    calls: Vec<Call>,
    began: i64,
    said: Vec<Said>,
    /// The agent is done with the turn.
    rests: bool,
    /// A person wrote in it: a conversation between agents only is not shown.
    by_person: bool,
    last_heard: i64,
}

/// A message for the chat of a video.
type Told = (String, ChatRole, Words);

impl Talk {
    /// Takes in what the log says since the last time. Whether it grew.
    fn read(&mut self, app: ProviderKind, now: i64, told: &mut Vec<Told>) -> bool {
        let Some(log) = self.log.clone() else {
            return false;
        };
        let size = log.metadata().map_or(0, |meta| meta.len());
        if size < self.offset {
            // Written anew: what the chat has already is not added again.
            self.offset = 0;
        }
        let from = self.offset;
        if size > from {
            let mut heard = Vec::new();
            let read = whole_lines(&log, from, |line| heard.extend(heard_in(app, line)));
            for one in heard {
                self.hear(one, told);
            }
            self.offset = read.unwrap_or(from);
        }
        self.settle(i64::MAX, told);
        let grew = self.offset > from;
        if grew {
            self.last_heard = now;
        }
        grew
    }

    fn hear(&mut self, heard: Heard, told: &mut Vec<Told>) {
        let (role, words) = match heard {
            Heard::Begins(at) => return self.begin(at, told),
            Heard::Ends => {
                self.rests = true;
                return;
            }
            Heard::Person(words) => {
                self.by_person = true;
                if self.rests {
                    self.begin(words.at, told);
                }
                (ChatRole::User, words)
            }
            Heard::Agent(words) => (ChatRole::Agent, words),
        };
        self.said.push(Said {
            role,
            words,
            kept_in: Vec::new(),
        });
        if self.said.len() > MAX_WAITING {
            // The person's message says what the turn is about, so it stays.
            let agents = self
                .said
                .iter()
                .position(|said| said.role != ChatRole::User);
            self.said.remove(agents.unwrap_or(0));
        }
    }

    fn begin(&mut self, at: i64, told: &mut Vec<Told>) {
        self.settle(at, told);
        self.said.clear();
        self.calls.retain(|call| call.at >= at);
        self.began = at;
        self.rests = false;
    }

    /// Gives the words of this turn, which ends before `until`, to the videos it was about: what
    /// the person wrote to each of them, a reply to the one the agent worked on then.
    fn settle(&mut self, until: i64, told: &mut Vec<Told>) {
        if !self.by_person {
            return;
        }
        let here = |call: &&Call| (self.began..until).contains(&call.at);
        let calls: Vec<&Call> = self.calls.iter().filter(here).collect();
        let Some(first) = calls.first() else { return };
        for said in &mut self.said {
            let places: Vec<&String> = if said.role == ChatRole::User {
                calls.iter().map(|call| &call.project).collect()
            } else if said.kept_in.is_empty() {
                let before = calls.iter().rfind(|call| call.at <= said.words.at);
                vec![&before.unwrap_or(first).project]
            } else {
                Vec::new()
            };
            for place in places {
                if !said.kept_in.contains(place) {
                    said.kept_in.push(place.clone());
                    told.push((place.clone(), said.role, said.words.clone()));
                }
            }
        }
        self.said
            .retain(|said| said.role == ChatRole::User || said.kept_in.is_empty());
    }

    /// Whether the agent may still write something.
    fn goes_on(&self, grew: bool, now: i64) -> bool {
        let quiet = now - self.last_heard;
        grew || quiet < if self.rests { LOG_WAIT_MS } else { GIVE_UP_MS }
    }
}

/// A call that no conversation has yet.
#[derive(Debug)]
struct New {
    key: Key,
    call: Call,
    /// The agent app's own name for the call, which is in its log too.
    id: Option<String>,
}

/// The last a conversation did for a video.
#[derive(Debug)]
struct Turn {
    project: String,
    rests: bool,
    last_heard: i64,
}

#[derive(Debug, Default)]
struct Calls {
    new: Vec<New>,
    turns: HashMap<Key, Turn>,
    reading: bool,
}

/// The conversations in terminals that this cecil follows.
#[derive(Debug, Default)]
pub(crate) struct TerminalChats {
    calls: Mutex<Calls>,
    /// Held by the one reading that goes on.
    talks: tokio::sync::Mutex<Talks>,
}

#[derive(Debug, Default)]
struct Talks {
    all: HashMap<Key, Talk>,
    /// Where a conversation went on after the person cleared it: the cecil that belongs to the
    /// terminal still gives the first name.
    went_on: HashMap<Key, Key>,
}

/// Where a call was made.
enum Place {
    Here(Key),
    /// The log does not say it yet.
    NotYet,
}

impl TerminalChats {
    fn calls(&self) -> MutexGuard<'_, Calls> {
        self.calls.lock().unwrap_or_else(|error| error.into_inner())
    }
}

fn app_of(app: UsageApp) -> Option<ProviderKind> {
    match app {
        UsageApp::ClaudeCode => Some(ProviderKind::ClaudeCode),
        UsageApp::Codex => Some(ProviderKind::Codex),
        UsageApp::Agy => Some(ProviderKind::Agy),
        UsageApp::Other => None,
    }
}

fn log_of(homes: &LogHomes, (app, session): &Key) -> Option<PathBuf> {
    if *app == ProviderKind::Agy {
        return Some(agy_transcript(homes, session)).filter(|log| log.is_file());
    }
    let log = homes.find(app.usage_app(), session)?;
    (*app != ProviderKind::Codex || !is_codex_helper(&log)).then_some(log)
}

fn modified_ms(log: &Path) -> i64 {
    let modified = log.metadata().and_then(|meta| meta.modified()).ok();
    let since = modified.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    since.map_or(0, |since| since.as_millis() as i64)
}

/// The conversation whose log has the call `id`, among those beside `log` that grew lately.
fn beside(log: &Path, id: &str, at: i64) -> Option<String> {
    let files = std::fs::read_dir(log.parent()?).ok()?.flatten();
    let mut logs = files.map(|file| file.path()).filter(|file| {
        let is_log = file.extension().is_some_and(|kind| kind == "jsonl");
        is_log && file != log && modified_ms(file) >= at - LOG_LATE_MS
    });
    let has_call = |file: &PathBuf| {
        let end = || -> std::io::Result<Vec<u8>> {
            let mut file = std::fs::File::open(file)?;
            let long = file.metadata()?.len();
            file.seek(SeekFrom::Start(long.saturating_sub(END_OF_LOG)))?;
            let mut end = Vec::new();
            file.read_to_end(&mut end)?;
            Ok(end)
        };
        String::from_utf8_lossy(&end().unwrap_or_default()).contains(&format!("\"{id}\""))
    };
    let found = logs.find(has_call)?;
    Some(found.file_stem()?.to_str()?.to_string())
}

/// The conversation `new` belongs to: `known`, unless its log stood still and another has the call.
fn place_of(homes: &LogHomes, known: Key, new: &New, now: i64) -> Place {
    let (Some(id), ProviderKind::ClaudeCode) = (&new.id, known.0) else {
        return Place::Here(known);
    };
    let Some(log) = log_of(homes, &known).filter(|log| modified_ms(log) < new.call.at) else {
        return Place::Here(known);
    };
    match beside(&log, id, new.call.at) {
        Some(session) => Place::Here((known.0, session)),
        None if now - new.call.at < LOG_LATE_MS => Place::NotYet,
        None => Place::Here(known),
    }
}

impl AgentService {
    /// An agent called cecil for `project`. One in a terminal has its conversation shown there.
    /// Only a mark in memory: the reading comes later, beside the calls.
    pub(crate) fn hear_terminal(&self, log: &AgentLog, project: &str, id: Option<&str>) {
        let wanted = log.by == StartedBy::Terminal && self.shows_terminal_chat();
        let (Some(app), Some(session)) = (app_of(log.app), &log.session) else {
            return;
        };
        if !wanted || crate::background::ends_with_call() {
            return;
        }
        let call = Call {
            at: Utc::now().timestamp_millis(),
            project: project.to_string(),
        };
        let turn = Turn {
            project: project.to_string(),
            rests: false,
            last_heard: call.at,
        };
        let mut calls = self.terminal_chats.calls();
        if calls.turns.len() >= MAX_TALKS {
            calls.turns.retain(|_, turn| !turn.rests);
        }
        calls.turns.insert((app, session.clone()), turn);
        calls.new.push(New {
            key: (app, session.clone()),
            call,
            id: id.map(str::to_string),
        });
        if !std::mem::replace(&mut calls.reading, true) {
            let service = self.clone();
            tokio::spawn(async move { service.follow_terminals().await });
        }
    }

    /// Whether the agents of `app` in terminals work on `project`. None when no log says it.
    pub fn terminal_works(&self, project: &str, app: ProviderKind) -> Option<bool> {
        let now = Utc::now().timestamp_millis();
        let calls = self.terminal_chats.calls();
        let own = calls.turns.iter().filter(|((of, _), _)| *of == app);
        own.filter(|(_, turn)| turn.project == project)
            .map(|(_, turn)| !turn.rests && now - turn.last_heard < GONE_MS)
            .reduce(|one, other| one || other)
    }

    /// When the last agent in a terminal was done with `project`. None while one works there.
    pub fn terminals_done(&self, project: &str) -> Option<i64> {
        let calls = self.terminal_chats.calls();
        let here = calls.turns.values().filter(|turn| turn.project == project);
        here.map(|turn| turn.rests.then_some(turn.last_heard))
            .reduce(|one, other| Some(one?.max(other?)))
            .flatten()
    }

    fn shows_terminal_chat(&self) -> bool {
        self.dashboard_state().settings().agents.show_terminal_chat
    }

    async fn follow_terminals(self) {
        let mut pause = EVERY;
        loop {
            tokio::time::sleep(pause).await;
            let now = Utc::now().timestamp_millis();
            let quiet_for = match self.shows_terminal_chat() {
                true => self.read_terminals(now).await,
                false => None,
            };
            let mut calls = self.terminal_chats.calls();
            pause = match quiet_for {
                Some(quiet) if quiet > QUIET_MS && calls.new.is_empty() => EVERY_QUIET,
                Some(_) => EVERY,
                None if calls.new.is_empty() || !self.shows_terminal_chat() => {
                    calls.new.clear();
                    calls.reading = false;
                    return;
                }
                None => EVERY,
            };
        }
    }

    /// Reads what is new in the logs, and puts it in the chats. For how long the newest one has
    /// been quiet, or None once every agent rests.
    async fn read_terminals(&self, now: i64) -> Option<i64> {
        let mut talks = self.terminal_chats.talks.lock().await;
        let new = std::mem::take(&mut self.terminal_chats.calls().new);
        for new in new {
            let known = talks.went_on.get(&new.key).unwrap_or(&new.key).clone();
            let service = self.clone();
            let look = tokio::task::spawn_blocking(move || {
                (place_of(service.usage().logs(), known, &new, now), new)
            });
            let Ok((place, new)) = look.await else {
                continue;
            };
            let Place::Here(key) = place else {
                self.terminal_chats.calls().new.push(new);
                continue;
            };
            let New {
                key: named, call, ..
            } = new;
            if key != named {
                if talks.went_on.len() >= MAX_TALKS {
                    talks.went_on.clear();
                }
                let mut calls = self.terminal_chats.calls();
                if let Some(turn) = calls.turns.remove(&named) {
                    calls.turns.insert(key.clone(), turn);
                }
                drop(calls);
                talks.went_on.insert(named, key.clone());
            }
            let talks = &mut talks.all;
            if !talks.contains_key(&key) {
                let talk = self.meet(&key, &call).await;
                if talks.len() >= MAX_TALKS
                    && let Some(oldest) = talks.iter().min_by_key(|(_, talk)| talk.last_heard)
                {
                    let oldest = oldest.0.clone();
                    talks.remove(&oldest);
                }
                talks.insert(key.clone(), talk);
            }
            let talk = talks.get_mut(&key).expect("just added");
            talk.last_heard = now;
            talk.calls.push(call);
        }
        let mut quiet_for = None;
        for (key, talk) in talks.all.iter_mut() {
            if talk.log.is_none() {
                // An agent's log appears a moment after its first call.
                talk.log = log_of(self.usage().logs(), key);
            }
            let (app, mut read) = (key.0, std::mem::take(talk));
            let reading = tokio::task::spawn_blocking(move || {
                let mut told = Vec::new();
                let grew = read.read(app, now, &mut told);
                (read, told, grew)
            });
            let Ok((read, told, grew)) = reading.await else {
                continue;
            };
            *talk = read;
            if let Some(turn) = self.terminal_chats.calls().turns.get_mut(key) {
                turn.rests = talk.rests;
                turn.last_heard = turn.last_heard.max(talk.last_heard);
            }
            if let Err(error) = self.show_told(key, told).await {
                eprintln!("[chat] what was said in the terminal could not be saved: {error}");
            }
            if talk.goes_on(grew, now) {
                let quiet = now - talk.last_heard;
                quiet_for = Some(quiet_for.map_or(quiet, |least: i64| least.min(quiet)));
            }
        }
        quiet_for
    }

    /// A conversation cecil hears of for the first time since it was opened. What was said about
    /// its videos before is found with the calls that were counted then.
    async fn meet(&self, key: &Key, call: &Call) -> Talk {
        let (app, session) = key;
        let kept = self.chat().thread_for_project(self, &call.project).await;
        let kept = kept.ok().flatten().and_then(|chat| chat.last_from(session));
        let (service, session) = (self.clone(), session.clone());
        let (key, app, first) = (key.clone(), *app, call.at);
        let look = tokio::task::spawn_blocking(move || {
            let rows = service.usage().ledger().since(0).into_iter();
            let own = rows.filter(|row| row.session.as_deref() == Some(session.as_str()));
            // A count is closed when the next turn begins, which it is not part of.
            let calls = own.filter_map(|row| {
                let (at, project) = (row.at - 1, row.project?);
                Some(Call { at, project })
            });
            let calls: Vec<Call> = calls.filter(|call| Some(call.at) > kept).collect();
            let from = calls.first().map_or(first, |call| call.at.min(first));
            let log = log_of(service.usage().logs(), &key);
            let offset = match (&log, app) {
                (Some(log), ProviderKind::ClaudeCode | ProviderKind::Codex) => {
                    start_of_message(log, app.usage_app(), from).unwrap_or(0)
                }
                _ => 0,
            };
            Talk {
                log,
                offset,
                calls,
                ..Talk::default()
            }
        });
        look.await.unwrap_or_default()
    }

    async fn show_told(&self, (app, session): &Key, told: Vec<Told>) -> Result<(), AgentError> {
        let mut by_video: Vec<(String, Vec<TerminalMessage>)> = Vec::new();
        for (project, role, words) in told {
            let message = TerminalMessage {
                role,
                at: words.at,
                text: words.text,
                from: FromTerminal {
                    app: *app,
                    session: session.clone(),
                    line: words.line,
                },
            };
            match by_video.iter_mut().find(|(of, _)| *of == project) {
                Some((_, messages)) => messages.push(message),
                None => by_video.push((project, vec![message])),
            }
        }
        for (project, messages) in by_video {
            // A video that was deleted meanwhile gets no chat.
            if self.store().get_project_readonly(&project).await?.is_some() {
                self.chat()
                    .add_from_terminal(self, &project, messages)
                    .await?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "terminal_chat_tests.rs"]
mod tests;
