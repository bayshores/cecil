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
            agy: dir.join("agy"),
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
    // A helper of a workflow, and the workflow's own notes beside it.
    space.write(
        &helper("a").replace("agent-a", "workflows/wf_1/agent-c"),
        &(asked(0) + &answer(100, "c1", 1, "mcp__cecil__edit")),
    );
    space.write(
        &helper("a").replace("agent-a", "workflows/wf_1/journal"),
        &(asked(0) + &answer(100, "d1", 1, "mcp__cecil__edit")),
    );
    space.call(app, CLAUDE, 110, "video", edits);
    space.1.read_all(T0 + 1_000);
    space.1.read_all(T0 + 2_000);
    let both = (Some("video".into()), WorkKind::Edits, 2, 200);
    assert_eq!(space.rows(), [both]);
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

#[test]
fn an_agent_cecil_started_counts_without_a_call_and_only_once() {
    let space = Space::new();
    let app = UsageApp::ClaudeCode;
    let log = format!("claude/-work/{CLAUDE}.jsonl");
    // It only talks, then it edits in the next message.
    space.write(&log, &(asked(0) + &answer(100, "a1", 5, "Bash")));
    space.1.started(app, CLAUDE, Some("video"), T0 + 50);
    space.1.read_all(T0 + 200);
    space.1.read_all(T0 + 300);
    let work = &(asked(1_000) + &answer(1_100, "b1", 9, "mcp__cecil__edit"));
    space.write(&log, work);
    space.call(app, CLAUDE, 1_150, "video", Some(WorkKind::Edits));
    space.1.read_all(T0 + 2_000);
    space.1.read_all(T0 + 3_000);
    let video = Some("video".to_string());
    let once = [
        (video.clone(), WorkKind::Ideas, 5, 100),
        (video, WorkKind::Edits, 9, 100),
    ];
    assert_eq!(space.rows(), once);
    // Another process of cecil, which the same agent talks to: the one that started it counts.
    let other = UsageWatch::new(&space.0, space.1.0.homes.clone());
    let by = |by| AgentLog {
        app,
        by,
        session: Some(CLAUDE.into()),
    };
    let edits = Some(WorkKind::Edits);
    other.mark(
        &by(StartedBy::Cecil),
        None,
        Some("video"),
        edits,
        T0 + 1_160,
    );
    other.read_all(T0 + 4_000);
    other.read_all(T0 + 5_000);
    assert_eq!(space.rows(), once);
    // One that takes over in the middle of a message does not count its last answer again.
    other.mark(
        &by(StartedBy::Terminal),
        None,
        Some("video"),
        edits,
        T0 + 1_160,
    );
    other.read_all(T0 + 6_000);
    other.read_all(T0 + 7_000);
    assert_eq!(space.rows(), once);
}

/// Fields of a protobuf message: a number, or the bytes of what is inside.
fn pb(fields: &[(u64, Result<u64, Vec<u8>>)]) -> Vec<u8> {
    fn number(mut value: u64, out: &mut Vec<u8>) {
        while value > 127 {
            out.push(value as u8 | 128);
            value >>= 7;
        }
        out.push(value as u8);
    }
    let mut out = Vec::new();
    for (field, value) in fields {
        match value {
            Ok(value) => {
                number(field << 3, &mut out);
                number(*value, &mut out);
            }
            Err(bytes) => {
                number(field << 3 | 2, &mut out);
                number(bytes.len() as u64, &mut out);
                out.extend(bytes);
            }
        }
    }
    out
}

#[test]
fn antigravity_in_a_terminal_counts_from_its_own_database() {
    let space = Space::new();
    std::fs::create_dir_all(space.0.join("agy")).expect("folder");
    let db = space.0.join(format!("agy/{CLAUDE}.db"));
    let run = |sql: String| {
        let mut sqlite = std::process::Command::new("sqlite3");
        assert!(
            sqlite
                .arg(&db)
                .arg(sql)
                .status()
                .expect("sqlite3")
                .success()
        );
    };
    let time = |at: i64| {
        let at = (T0 + at) as u64;
        pb(&[(1, Ok(at / 1000)), (2, Ok(at % 1000 * 1_000_000))])
    };
    let step = |idx: u64, kind: u64, at: i64, used: Option<(u64, u64, u64)>| {
        let mut fields = vec![(1, Err(time(at)))];
        if let Some((input, output, cached)) = used {
            let used = pb(&[(2, Ok(input)), (3, Ok(output)), (5, Ok(cached))]);
            fields.extend([(9, Err(used)), (20, Err(pb(&[(3, Ok(1))])))]);
        }
        let hex: String = pb(&fields).iter().map(|b| format!("{b:02x}")).collect();
        run(format!(
            "insert into steps values ({idx}, {kind}, x'{hex}')"
        ));
    };
    run("create table steps (idx, step_type, metadata)".into());
    run("create table gen_metadata (idx, data)".into());
    let model = pb(&[(1, Err(pb(&[(19, Err(b"gemini-4-neon".to_vec()))])))]);
    let model: String = model.iter().map(|b| format!("{b:02x}")).collect();
    run(format!("insert into gen_metadata values (1, x'{model}')"));
    // A message without cecil, then one with it. The last answer has no numbers yet.
    step(0, 14, 0, None);
    step(1, 15, 100, Some((1, 1000, 1)));
    step(2, 14, 2_000, None);
    step(3, 15, 2_100, Some((200, 30, 4000)));
    step(5, 15, 3_000, None);
    let meta = json!({ "antigravity.google/conversation_id": CLAUDE });
    let log = AgentLog::of_call(Some("antigravity-client"), &meta).expect("an agent");
    assert_eq!(
        (log.app, log.session.as_deref()),
        (UsageApp::Agy, Some(CLAUDE))
    );
    space.call(log.app, CLAUDE, 2_500, "video", Some(WorkKind::Edits));
    space.1.read_all(T0 + 3_100);
    run("delete from steps where idx = 5".into());
    step(5, 15, 3_000, Some((7, 2, 5000)));
    space.1.read_all(T0 + 4_000);
    space.1.read_all(T0 + 5_000);
    let video = Some("video".to_string());
    assert_eq!(
        space.rows(),
        [
            (video.clone(), WorkKind::Edits, 30, 4000),
            (video, WorkKind::Edits, 2, 5000)
        ]
    );
    let first = space.1.ledger().since(0).remove(0);
    assert_eq!(first.model.as_deref(), Some("gemini-4-neon"));
    assert_eq!((first.tokens.new_input, first.unknown), (200, false));
}
