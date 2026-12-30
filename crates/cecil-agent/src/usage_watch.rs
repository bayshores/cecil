//! Keeps count of what the agents use: remembers when cecil was called and by whom, and reads those
//! agents' logs in the background (`usage_logs`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use cecil_store::usage::{PlanLimit, StartedBy, Tokens, UsageApp, UsageLedger, UsageRow, WorkKind};
use chrono::Utc;
use serde_json::Value;

use crate::providers::{ChatStreamEvent, ProviderKind};
use crate::types::ToolVerb;
use crate::usage_logs::{AgentLog, LogHomes, LogReader, Said, Step, read_on, start_of_message};
use crate::usage_report::cost;

const EVERY: Duration = Duration::from_secs(10);
const EVERY_QUIET: Duration = Duration::from_secs(60);
/// A session cecil heard nothing of for so long is let go; its next call finds it again.
const FORGET_MS: i64 = 60 * 60 * 1000;
/// An agent's log appears a moment after its first call.
const LOG_WAIT_MS: i64 = 30_000;
const MAX_CALLS: usize = 2_000;
const MAX_TOLD: usize = 4_096;

/// One call to cecil.
#[derive(Clone, Debug)]
struct Call {
    at: i64,
    project: Option<String>,
    /// None for a call that says nothing about the step, such as `status`.
    work: Option<WorkKind>,
}

/// What the answers of the current message went into.
#[derive(Clone, Debug, Default)]
struct Place {
    project: Option<String>,
    work: Option<WorkKind>,
}

/// One log that is followed.
#[derive(Debug)]
struct Followed {
    path: PathBuf,
    offset: u64,
    reader: LogReader,
    /// The log of a helper the agent started: only what itself called cecil counts.
    helper: bool,
    /// Answers of this message that have no place yet: cecil was not called so far.
    waiting: Vec<Step>,
    place: Option<Place>,
}

#[derive(Debug)]
struct Session {
    by: StartedBy,
    calls: VecDeque<Call>,
    logs: Vec<Followed>,
    /// The video cecil started this session for: all its answers count.
    started_for: Option<Option<String>>,
    /// Up to when an earlier run of cecil counted this session.
    counted: i64,
    last_heard: i64,
}

#[derive(Debug, Default)]
struct State {
    sessions: HashMap<(UsageApp, String), Session>,
    /// Lines to write at the next reading, so that a call itself writes nothing.
    rows: Vec<UsageRow>,
    /// Agents without numbers that were already written down.
    told: HashSet<(UsageApp, String, Option<String>)>,
    /// The last step cecil's own agents worked on, by video.
    working_on: HashMap<String, WorkKind>,
    reading: bool,
}

#[derive(Debug)]
struct Inner {
    ledger: UsageLedger,
    homes: LogHomes,
    state: Mutex<State>,
    /// One reading at a time.
    turn: Mutex<()>,
}

/// The count of one data folder.
#[derive(Clone, Debug)]
pub struct UsageWatch(Arc<Inner>);

/// Which step of making a video a call belongs to.
pub fn work_of(verb: ToolVerb, input: &Value) -> Option<WorkKind> {
    let word = |key: &str| input[key].as_str().unwrap_or_default();
    match verb {
        ToolVerb::Status | ToolVerb::Inspect => None,
        ToolVerb::Check => Some(WorkKind::Checking),
        ToolVerb::Render => Some(WorkKind::Export),
        ToolVerb::Edit => {
            let mut ops = input["ops"].as_array().into_iter().flatten();
            Some(match ops.any(|op| op["op"] == "board") {
                true => WorkKind::Storyboard,
                false => WorkKind::Edits,
            })
        }
        ToolVerb::Look => Some(match word("mode") {
            "variants" | "source" | "reference" => WorkKind::Ideas,
            "board" => WorkKind::Storyboard,
            _ => WorkKind::Checking,
        }),
        ToolVerb::Library => {
            matches!(word("topic"), "inspire" | "soundtrack" | "footage").then_some(WorkKind::Ideas)
        }
        ToolVerb::Notes => match word("action") {
            "brief" | "try" | "tries" | "needs" => Some(WorkKind::Ideas),
            "set_plan" => Some(WorkKind::Storyboard),
            _ => None,
        },
        ToolVerb::Project => (word("action") == "draw").then_some(WorkKind::Drawing),
        ToolVerb::History => matches!(word("action"), "undo" | "revert" | "redo" | "restore")
            .then_some(WorkKind::Edits),
    }
}

impl Followed {
    fn new(path: PathBuf, app: UsageApp, offset: u64, helper: bool) -> Self {
        Self {
            path,
            offset,
            reader: LogReader::new(app),
            helper,
            waiting: Vec::new(),
            place: None,
        }
    }

    /// Whether the log grew since the last reading. `done` gets the answers that have a place.
    /// `own` is where answers belong before cecil is called, in a session cecil started.
    fn read(
        &mut self,
        calls: &VecDeque<Call>,
        own: Option<&Place>,
        now: i64,
        done: &mut Vec<(Place, Step)>,
    ) -> bool {
        let mut said = Vec::new();
        let Ok(offset) = read_on(&self.path, self.offset, &mut self.reader, &mut said) else {
            return false;
        };
        let grew = offset > self.offset;
        self.offset = offset;
        if !grew {
            self.reader.close(now, &mut said);
        }
        for said in said {
            match said {
                Said::Asked => {
                    self.settle(done);
                    self.waiting.clear();
                    self.place = None;
                }
                Said::Step(step) => {
                    self.place = self.place.take().or_else(|| own.cloned());
                    self.take(step, calls, done);
                }
            }
        }
        if !grew {
            self.settle(done);
        }
        grew
    }

    fn take(&mut self, step: Step, calls: &VecDeque<Call>, done: &mut Vec<(Place, Step)>) {
        let own = |call: &&Call| call.at >= step.from && call.at < step.to;
        let looks = !self.helper || step.calls_cecil;
        for call in calls.iter().filter(own).filter(|_| looks) {
            let place = self.place.get_or_insert_default();
            place.project = call.project.clone().or(place.project.take());
            place.work = call.work.or(place.work);
        }
        self.waiting.push(step);
        // Answers before the video or its step is known wait for it.
        if let Some(place) = &self.place
            && place.project.is_some()
            && place.work.is_some()
        {
            self.settle(done);
        }
    }

    fn settle(&mut self, done: &mut Vec<(Place, Step)>) {
        if let Some(place) = &self.place {
            done.extend(self.waiting.drain(..).map(|step| (place.clone(), step)));
        }
    }
}

/// One line for each video, model and kind of work.
fn rows_of(
    app: UsageApp,
    session: &str,
    by: StartedBy,
    working_on: WorkKind,
    done: Vec<(Place, Step)>,
) -> Vec<UsageRow> {
    let mut rows: Vec<UsageRow> = Vec::new();
    for (place, step) in done {
        let work = place.work.unwrap_or(working_on);
        let usd = cost(step.model.as_deref(), &step.tokens, step.fast);
        let same = rows.iter_mut().find(|row| {
            (&row.project, &row.model, row.work) == (&place.project, &step.model, work)
                && row.usd.is_some() == usd.is_some()
        });
        match same {
            Some(row) => {
                row.tokens += step.tokens;
                row.usd = row.usd.zip(usd).map(|(all, more)| all + more);
                row.at = row.at.max(step.to);
            }
            None => rows.push(UsageRow {
                at: step.to,
                app,
                by,
                project: place.project,
                model: step.model,
                work,
                tokens: step.tokens,
                session: Some(session.to_string()),
                usd,
                unknown: false,
            }),
        }
    }
    rows
}

impl UsageWatch {
    pub fn new(agent_dir: &Path, homes: LogHomes) -> Self {
        Self(Arc::new(Inner {
            ledger: UsageLedger::new(agent_dir),
            homes,
            state: Mutex::default(),
            turn: Mutex::default(),
        }))
    }

    /// Where the logs of the agents are.
    pub(crate) fn logs(&self) -> &LogHomes {
        &self.0.homes
    }

    pub fn ledger(&self) -> &UsageLedger {
        &self.0.ledger
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// An agent called cecil. Only a mark in memory: the reading comes later, on its own thread.
    pub fn called(
        &self,
        log: &AgentLog,
        caller: Option<&str>,
        project: Option<&str>,
        work: Option<WorkKind>,
    ) {
        self.mark(log, caller, project, work, Utc::now().timestamp_millis());
        self.start_reading();
    }

    fn start_reading(&self) {
        let mut state = self.state();
        if !std::mem::replace(&mut state.reading, true) {
            let watch = self.clone();
            let thread = std::thread::Builder::new().name("usage".into());
            if thread.spawn(move || watch.follow()).is_err() {
                state.reading = false;
            }
        }
    }

    fn mark(
        &self,
        log: &AgentLog,
        caller: Option<&str>,
        project: Option<&str>,
        work: Option<WorkKind>,
        at: i64,
    ) {
        let mut state = self.state();
        let project = project.map(str::to_string);
        if log.by == StartedBy::Cecil
            && let (Some(project), Some(work)) = (&project, work)
        {
            state.working_on.insert(project.clone(), work);
        }
        let Some(session) = &log.session else {
            if log.by == StartedBy::Terminal {
                state.tell_unknown(log, caller.unwrap_or("-"), project, at);
            }
            return;
        };
        // The process that started an agent counts it, and knows it from its run (`from_run`).
        let key = (log.app, session.clone());
        if log.by == StartedBy::Cecil && !state.sessions.contains_key(&key) {
            return;
        }
        let session = state.session(log.app, session, log.by, at);
        session.calls.push_back(Call { at, project, work });
        if session.calls.len() > MAX_CALLS {
            session.calls.pop_front();
        }
    }

    /// The step cecil's own agent works on in a video.
    pub fn working_on(&self, project: &str) -> WorkKind {
        let known = self.state().working_on.get(project).copied();
        known.unwrap_or(WorkKind::Ideas)
    }

    /// Numbers of a run that keeps no log.
    pub fn used(
        &self,
        app: UsageApp,
        project: Option<&str>,
        model: Option<&str>,
        work: WorkKind,
        tokens: Tokens,
    ) {
        if tokens.is_empty() {
            return;
        }
        let row = UsageRow {
            at: Utc::now().timestamp_millis(),
            app,
            by: StartedBy::Cecil,
            project: project.map(str::to_string),
            model: model.map(str::to_string),
            work,
            tokens,
            session: None,
            usd: cost(model, &tokens, false),
            unknown: false,
        };
        self.keep(&[row]);
    }

    /// What a run cecil started for a video says about itself. Its numbers are in its log.
    pub fn from_run(&self, kind: ProviderKind, project: Option<&str>, event: &ChatStreamEvent) {
        match event {
            ChatStreamEvent::Session { id } => {
                self.started(kind.usage_app(), id, project, Utc::now().timestamp_millis());
                self.start_reading();
            }
            ChatStreamEvent::Limits { limits } => self.heard_limits(kind.usage_app(), limits),
            _ => {}
        }
    }

    fn started(&self, app: UsageApp, id: &str, project: Option<&str>, at: i64) {
        let mut state = self.state();
        let session = state.session(app, id, StartedBy::Cecil, at);
        session.by = StartedBy::Cecil;
        session.started_for = Some(project.map(str::to_string));
    }

    pub fn heard_limits(&self, app: UsageApp, limits: &[PlanLimit]) {
        if !limits.is_empty()
            && let Err(error) = self.0.ledger.keep_limits(app, limits)
        {
            eprintln!("[usage] the plan limits could not be saved: {error}");
        }
    }

    fn keep(&self, rows: &[UsageRow]) {
        if let Err(error) = self.0.ledger.append(rows) {
            eprintln!("[usage] the numbers could not be saved: {error}");
        }
    }

    /// The thread: reads as long as an agent works with cecil, then ends.
    fn follow(&self) {
        crate::background::lower_thread_priority();
        if let Err(error) = self.0.ledger.tidy(Utc::now().timestamp_millis()) {
            eprintln!("[usage] old numbers could not be tidied: {error}");
        }
        let mut pause = EVERY;
        loop {
            std::thread::sleep(pause);
            let grew = self.read_all(Utc::now().timestamp_millis());
            pause = if grew { EVERY } else { EVERY_QUIET };
            let mut state = self.state();
            if state.sessions.is_empty() && state.rows.is_empty() {
                state.reading = false;
                return;
            }
        }
    }

    /// This process ends: reads what is left. The second time nothing is new, so the last answer
    /// is taken as complete.
    pub fn finish(&self) {
        for _ in 0..2 {
            self.read_all(Utc::now().timestamp_millis());
        }
    }

    /// Reads what is new in every followed log. Whether anything was.
    fn read_all(&self, now: i64) -> bool {
        let _turn = self
            .0
            .turn
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let keys: Vec<_> = self.state().sessions.keys().cloned().collect();
        let mut grew = false;
        for key in keys {
            let (app, session) = &key;
            // Taken out while they are read: a call must not wait for a file.
            let taken = self.state().sessions.get_mut(&key).map(|session| {
                let logs = std::mem::take(&mut session.logs);
                let own = session.started_for.clone().map(|project| Place {
                    project,
                    work: None,
                });
                (
                    logs,
                    session.calls.clone(),
                    session.by,
                    session.counted,
                    own,
                )
            });
            let Some((mut logs, calls, by, mut counted, own)) = taken else {
                continue;
            };
            let first = calls.front().map_or(now, |call| call.at);
            if logs.is_empty()
                && let Some(path) = self.0.homes.find(*app, session)
            {
                counted = self.0.ledger.counted_until(session);
                let offset = start_of_message(&path, *app, first).unwrap_or(0);
                logs.push(Followed::new(path, *app, offset, false));
            }
            if let Some(main) = logs.first().map(|log| log.path.clone()) {
                for path in self.0.homes.helpers(&main, first) {
                    if !logs.iter().any(|log| log.path == path) {
                        logs.push(Followed::new(path, *app, 0, true));
                    }
                }
            }
            let mut done = Vec::new();
            let mut heard = false;
            for log in &mut logs {
                heard |= log.read(&calls, own.as_ref(), now, &mut done);
                self.heard_limits(*app, &std::mem::take(&mut log.reader.limits));
            }
            done.retain(|(_, step)| step.from >= counted && !step.tokens.is_empty());
            let project = own.and_then(|own| own.project);
            let working_on = project.map_or(WorkKind::Checking, |video| self.working_on(&video));
            self.keep(&rows_of(*app, session, by, working_on, done));
            grew |= heard;

            let mut state = self.state();
            let no_log = logs.is_empty();
            let mut lost = None;
            if let Some(kept) = state.sessions.get_mut(&key) {
                kept.logs = logs;
                kept.counted = counted;
                if heard {
                    kept.last_heard = now;
                }
                let quiet = now - kept.last_heard;
                if no_log && quiet > LOG_WAIT_MS {
                    lost = kept.calls.back().map(|call| call.project.clone());
                }
                if quiet > FORGET_MS || lost.is_some() {
                    state.sessions.remove(&key);
                }
            }
            if let Some(project) = lost {
                let log = AgentLog {
                    app: *app,
                    by,
                    session: None,
                };
                state.tell_unknown(&log, session, project, now);
            }
        }
        let rows = std::mem::take(&mut self.state().rows);
        self.keep(&rows);
        grew
    }
}

impl State {
    /// The session, which was just heard of.
    fn session(&mut self, app: UsageApp, id: &str, by: StartedBy, at: i64) -> &mut Session {
        let session = self.sessions.entry((app, id.to_string()));
        let session = session.or_insert_with(|| Session {
            by,
            calls: VecDeque::new(),
            logs: Vec::new(),
            started_for: None,
            counted: i64::MIN,
            last_heard: at,
        });
        session.last_heard = at;
        session
    }

    /// An agent worked and cecil has no numbers: said once for a session and a video.
    fn tell_unknown(&mut self, log: &AgentLog, session: &str, project: Option<String>, at: i64) {
        if self.told.len() >= MAX_TOLD {
            self.told.clear();
        }
        let about = (log.app, session.to_string(), project.clone());
        if self.told.insert(about) {
            self.rows.push(UsageRow {
                at,
                app: log.app,
                by: log.by,
                project,
                model: None,
                work: WorkKind::Checking,
                tokens: Tokens::default(),
                session: Some(session.to_string()),
                usd: None,
                unknown: true,
            });
        }
    }
}

#[cfg(test)]
#[path = "usage_watch_tests.rs"]
mod tests;
