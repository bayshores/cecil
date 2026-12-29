use super::*;
use cecil_store::usage::PlanLimit;
use serde_json::json;
use std::io::Write;

const CLAUDE: &str = "00000000-0000-4000-8000-000000000001";
// Begins with the time it was made: 2026-12-29.
const CODEX: &str = "01a2c3b6-0000-7000-8000-000000000002";
const T0: i64 = 1_798_579_876_000;

struct Space(PathBuf, UsageWatch);

impl Drop for Space {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Space {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("cecil-watch-{}", uuid::Uuid::new_v4()));
        let homes = LogHomes {
            claude: dir.join("claude"),
            codex: dir.join("codex"),
        };
        let watch = UsageWatch::new(&dir, homes);
        Self(dir, watch)
    }

    fn write(&self, file: &str, text: &str) {
        let path = self.0.join(file);
        std::fs::create_dir_all(path.parent().expect("folder")).expect("folder");
        let open = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(path);
        open.expect("log")
            .write_all(text.as_bytes())
            .expect("write");
    }

    fn call(&self, app: UsageApp, session: &str, at: i64, project: &str, work: Option<WorkKind>) {
        let log = AgentLog {
            app,
            by: StartedBy::Terminal,
            session: Some(session.to_string()),
        };
        let project = Some(project).filter(|project| !project.is_empty());
        self.1.mark(&log, None, project, work, T0 + at);
    }

    fn rows(&self) -> Vec<(Option<String>, WorkKind, u64, u64)> {
        let rows = self.1.ledger().since(0).into_iter();
        rows.map(|row| {
            (
                row.project,
                row.work,
                row.tokens.output,
                row.tokens.cache_read,
            )
        })
        .collect()
    }
}

fn time(at: i64) -> String {
    let time = chrono::DateTime::from_timestamp_millis(T0 + at).expect("time");
    time.to_rfc3339()
}

fn asked(at: i64) -> String {
    let message = json!({ "role": "user", "content": "SECRET WORDS" });
    let line = json!({ "type": "user", "timestamp": time(at), "message": message, "origin": { "kind": "human" } });
    format!("{line}\n")
}

fn answer(at: i64, id: &str, output: u64, tool: &str) -> String {
    let usage = json!({ "input_tokens": 1, "cache_read_input_tokens": 100, "cache_creation_input_tokens": 10, "output_tokens": output });
    // The true numbers are in the rounds when the sum above them is 0.
    let usage = json!({ "input_tokens": 0, "output_tokens": 0, "iterations": [usage] });
    let content =
        json!([{ "type": "tool_use", "name": tool, "input": { "words": "SECRET WORDS" } }]);
    let message =
        json!({ "id": id, "model": "claude-opus-5-6", "usage": usage, "content": content });
    let line = json!({ "type": "assistant", "timestamp": time(at), "message": message });
    format!("{line}\n")
}

#[test]
fn only_messages_that_used_cecil_count_and_each_answer_once() {
    let space = Space::new();
    let log = format!("claude/-work/{CLAUDE}.jsonl");
    let (app, edits) = (UsageApp::ClaudeCode, Some(WorkKind::Edits));
    // A message without cecil, then one that calls it: `status` first, which names no step.
    space.write(&log, &(asked(0) + &answer(10, "m1", 1000, "Bash")));
    space.write(&log, &(asked(1_000) + &answer(1_100, "m2", 2, "Read")));
    space.write(&log, &answer(1_200, "m3", 1, "mcp__cecil__status"));
    space.write(&log, &answer(1_210, "m3", 4, "mcp__cecil__status"));
    space.write(&log, &answer(1_300, "m4", 8, "mcp__cecil__edit"));
    // The last line is still being written.
    let half = answer(1_400, "m5", 16, "Bash");
    space.write(&log, &half[..60]);
    space.call(app, CLAUDE, 1_215, "", None);
    space.call(app, CLAUDE, 1_310, "video", edits);
    assert!(space.1.read_all(T0 + 2_000));
    space.write(&log, &half[60..]);
    space.write(&log, &asked(3_000));
    space.write(&log, &answer(3_100, "m6", 1000, "Bash"));
    space.1.read_all(T0 + 4_000);
    space.1.read_all(T0 + 60_000);

    let video = Some("video".to_string());
    let sum = space.rows().iter().fold((0, 0), |(output, cache), row| {
        assert_eq!((&row.0, row.1), (&video, WorkKind::Edits));
        (output + row.2, cache + row.3)
    });
    assert_eq!(sum, (2 + 4 + 8 + 16, 400));

    // The next cecil reads the log again, and counts only the message that called it now.
    let again = Space(
        space.0.clone(),
        UsageWatch::new(&space.0, space.1.0.homes.clone()),
    );
    again.call(app, CLAUDE, 3_150, "video", edits);
    again.1.read_all(T0 + 61_000);
    again.1.read_all(T0 + 62_000);
    assert_eq!(again.rows().iter().map(|row| row.2).sum::<u64>(), 30 + 1000);
    let month = std::fs::read_dir(space.0.join("usage"))
        .expect("usage")
        .flatten();
    for file in month {
        let text = std::fs::read_to_string(file.path()).expect("text");
        assert!(
            !text.contains("SECRET"),
            "words of the conversation were saved"
        );
    }
}

#[test]
fn a_helper_counts_only_when_it_called_cecil_itself() {
    let space = Space::new();
    let (app, edits) = (UsageApp::ClaudeCode, Some(WorkKind::Edits));
    space.write(&format!("claude/-work/{CLAUDE}.jsonl"), &asked(0));
    let helper = |name: &str| format!("claude/-work/{CLAUDE}/subagents/agent-{name}.jsonl");
    space.write(
        &helper("a"),
        &(asked(0) + &answer(100, "a1", 1, "mcp__cecil__edit")),
    );
    space.write(&helper("b"), &(asked(0) + &answer(100, "b1", 1000, "Bash")));
    space.call(app, CLAUDE, 110, "video", edits);
    space.1.read_all(T0 + 1_000);
    space.1.read_all(T0 + 2_000);
    assert_eq!(
        space.rows(),
        [(Some("video".into()), WorkKind::Edits, 1, 100)]
    );
}

#[test]
fn codex_repeats_its_numbers_and_says_what_is_left() {
    let space = Space::new();
    let day = cecil_store::usage::day_of(T0).replace('-', "/");
    let log = format!("codex/{day}/rollout-x-{CODEX}.jsonl");
    let event = |at: i64, kind: &str, payload: Value| {
        let line = json!({ "timestamp": time(at), "type": kind, "payload": payload });
        format!("{line}\n")
    };
    let used = |all: u64, last: u64| {
        let usage = |input: u64| json!({ "input_tokens": input, "cached_input_tokens": input / 2, "output_tokens": 5 });
        let info = json!({ "total_token_usage": usage(all), "last_token_usage": usage(last) });
        let limit = json!({ "used_percent": 75.0, "window_minutes": 300, "resets_at": T0 / 1000 });
        json!({ "type": "token_count", "info": info, "rate_limits": { "primary": limit } })
    };
    space.write(
        &log,
        &event(0, "event_msg", json!({ "type": "task_started" })),
    );
    space.write(
        &log,
        &event(1, "turn_context", json!({ "model": "gpt-6-luna" })),
    );
    space.write(&log, &event(100, "event_msg", used(40, 40)));
    space.write(&log, &event(110, "event_msg", used(40, 40)));
    space.write(&log, &event(200, "event_msg", used(100, 60)));
    let check = Some(WorkKind::Checking);
    space.call(UsageApp::Codex, CODEX, 50, "video", check);
    space.1.read_all(T0 + 1_000);
    let rows = space.1.ledger().since(0);
    assert_eq!(rows.len(), 1);
    let tokens = rows[0].tokens;
    assert_eq!(
        (tokens.new_input, tokens.cache_read, tokens.output),
        (50, 50, 10)
    );
    assert_eq!(rows[0].model.as_deref(), Some("gpt-6-luna"));
    let limit = PlanLimit {
        minutes: 300,
        used: Some(0.75),
        resets_at: T0,
        heard_at: T0 + 200,
    };
    assert_eq!(space.1.ledger().limits()[&UsageApp::Codex], [limit]);
}

#[test]
fn an_agent_without_numbers_is_said_once() {
    let space = Space::new();
    let log = AgentLog {
        app: UsageApp::Agy,
        by: StartedBy::Terminal,
        session: None,
    };
    for at in [0, 5] {
        space
            .1
            .mark(&log, Some("agent-1"), Some("video"), None, T0 + at);
    }
    // This session has no log on this computer.
    space.call(UsageApp::Codex, CODEX, 0, "video", None);
    space.1.read_all(T0 + 10_000);
    space.1.read_all(T0 + 60_000);
    let rows = space.1.ledger().since(0);
    let apps: Vec<_> = rows.iter().map(|row| (row.app, row.unknown)).collect();
    assert_eq!(apps.len(), 2);
    assert!(apps.contains(&(UsageApp::Agy, true)) && apps.contains(&(UsageApp::Codex, true)));
}
