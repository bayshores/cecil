use super::*;
use crate::types::ServiceConfig;
use crate::usage_watch::UsageWatch;
use cecil_store::usage::{Tokens, UsageRow, WorkKind};
use serde_json::{Value, json};
use std::io::Write;

const SESSION: &str = "00000000-0000-4000-8000-000000000001";
const T0: i64 = 1_798_579_876_000;

struct Space(PathBuf, AgentService);

impl Drop for Space {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Space {
    fn open(dir: PathBuf) -> Self {
        let mut svc = AgentService::open(ServiceConfig::new(&dir)).expect("open service");
        let homes = LogHomes {
            claude: dir.join("claude"),
            codex: dir.join("codex"),
            agy: dir.join("agy"),
        };
        svc.usage = UsageWatch::new(&dir.join("agent"), homes);
        Self(dir, svc)
    }

    fn new() -> Self {
        Self::open(std::env::temp_dir().join(format!("cecil-talk-{}", uuid::Uuid::new_v4())))
    }

    async fn video(&self) -> String {
        crate::test_support::create_sample_project(&self.1, "Bell").await
    }

    fn write(&self, lines: &[Value]) {
        self.write_in(SESSION, lines);
    }

    fn write_in(&self, session: &str, lines: &[Value]) {
        let path = self.0.join(format!("claude/-work/{session}.jsonl"));
        std::fs::create_dir_all(path.parent().expect("folder")).expect("folder");
        let mut open = std::fs::OpenOptions::new();
        let mut log = open.append(true).create(true).open(path).expect("log");
        for line in lines {
            writeln!(log, "{line}").expect("write");
        }
    }

    async fn call(&self, at: i64, project: &str) {
        let key = (ProviderKind::ClaudeCode, SESSION.to_string());
        let (at, project) = (T0 + at, project.to_string());
        let call = Call { at, project };
        let new = New {
            key,
            call,
            id: None,
        };
        self.1.terminal_chats.calls().new.push(new);
        self.1.read_terminals(T0 + 100_000).await;
    }

    async fn chat(&self, project: &str) -> Vec<String> {
        let chat = self.1.chat().thread_for_project(&self.1, project).await;
        let messages = chat.expect("read").map_or(Vec::new(), |chat| chat.messages);
        messages.into_iter().map(|m| m.text).collect()
    }
}

fn time(at: i64) -> String {
    let time = chrono::DateTime::from_timestamp_millis(T0 + at).expect("time");
    time.to_rfc3339()
}

fn asked(at: i64, text: &str) -> Value {
    json!({ "type": "user", "uuid": format!("u{at}"), "timestamp": time(at),
        "origin": { "kind": "human" }, "message": { "role": "user", "content": text } })
}

fn typed_meanwhile(at: i64, text: &str) -> Value {
    json!({ "type": "attachment", "uuid": format!("q{at}"), "timestamp": time(at), "attachment": {
        "type": "queued_command", "commandMode": "prompt", "prompt": text,
        "origin": { "kind": "human" } } })
}

fn answer(at: i64, text: &str, stop: &str) -> Value {
    json!({ "type": "assistant", "uuid": format!("a{at}"), "timestamp": time(at), "message": {
        "id": format!("m{at}"), "stop_reason": stop, "content": [{ "type": "text", "text": text }] } })
}

#[tokio::test]
async fn a_video_gets_the_turns_that_called_cecil_for_it_and_each_message_once() {
    let space = Space::new();
    let (bell, boat) = (space.video().await, space.video().await);
    space.write(&[
        asked(0, "Fix my code"),
        answer(10, "Fixed.", "end_turn"),
        asked(1_000, "Ring the bell"),
        answer(1_100, "I start with the bell.", "tool_use"),
    ]);
    space.call(1_200, &bell).await;
    let first = ["Ring the bell", "I start with the bell."];
    assert_eq!(space.chat(&bell).await, first);

    // The same turn goes on with another video, and the person adds something.
    space.write(&[
        typed_meanwhile(1_300, "Louder"),
        answer(1_400, "It is louder.", "tool_use"),
        answer(1_600, "The boat rings too.", "end_turn"),
        asked(2_000, "Thanks"),
        answer(2_100, "You are welcome.", "end_turn"),
    ]);
    space.call(1_500, &boat).await;
    let whole = [&first[..], &["Louder", "It is louder."]].concat();
    assert_eq!(space.chat(&bell).await, whole);
    assert_eq!(
        space.chat(&boat).await,
        ["Ring the bell", "Louder", "The boat rings too."]
    );

    // A new start of cecil reads the log again.
    let again = Space::open(space.0.clone());
    space.write(&[asked(3_000, "Softer")]);
    again.call(3_100, &bell).await;
    assert_eq!(again.chat(&bell).await, [&whole[..], &["Softer"]].concat());
}

#[tokio::test]
async fn what_was_said_before_comes_from_the_calls_that_were_counted() {
    let space = Space::new();
    let bell = space.video().await;
    let chats = space.1.chat();
    let chat = chats.create_thread(&space.1, ProviderKind::Codex, Some(&bell));
    let chat = chat.await.expect("a chat").id;
    let own = chats.append_user_message(&space.1, &chat, "Said in cecil");
    own.expect("a message");
    let work_ended = chats.load_thread(&chat).unwrap().unwrap().updated_at;
    space.write(&[
        asked(0, "Ring the bell"),
        answer(100, "It rings.", "end_turn"),
        asked(1_000, "Fix my code"),
        answer(1_100, "Fixed.", "end_turn"),
        asked(2_000, "Louder"),
    ]);
    // The count of the first turn was closed when the second began.
    let row = UsageRow {
        at: T0 + 1_000,
        app: UsageApp::ClaudeCode,
        by: StartedBy::Terminal,
        project: Some(bell.clone()),
        model: None,
        work: WorkKind::Edits,
        tokens: Tokens::default(),
        session: Some(SESSION.into()),
        usd: None,
        unknown: false,
    };
    space.1.usage().ledger().append(&[row]).expect("counted");
    space.call(2_100, &bell).await;
    let now = chats.load_thread(&chat).unwrap().unwrap();
    let mut texts: Vec<&str> = now.messages.iter().map(|m| m.text.as_str()).collect();
    let own = texts.iter().position(|text| *text == "Said in cecil");
    texts.remove(own.expect("the message from cecil"));
    assert_eq!(texts, ["Ring the bell", "It rings.", "Louder"]);
    assert_eq!(now.updated_at, work_ended, "its own agent did nothing");

    // Going back in cecil takes nothing back in the terminal.
    let from = now.messages.iter().find(|m| m.terminal.is_none());
    let back = chats.rewind_to_message(&space.1, &chat, &from.expect("own").id);
    back.expect("rewound");
    assert_eq!(
        space.chat(&bell).await,
        ["Ring the bell", "It rings.", "Louder"]
    );
}

#[tokio::test]
async fn only_a_terminal_is_followed_and_only_while_the_person_wants_it() {
    let space = Space::new();
    let log = |by| AgentLog {
        app: UsageApp::ClaudeCode,
        by,
        session: Some(SESSION.into()),
    };
    let waits = || space.1.terminal_chats.calls().new.len();
    space.1.hear_terminal(&log(StartedBy::Cecil), "bell", None);
    assert_eq!(waits(), 0, "cecil's own agent talks in the chat already");
    space
        .1
        .hear_terminal(&log(StartedBy::Terminal), "bell", None);
    assert_eq!(waits(), 1);
    let mut settings = space.1.dashboard_state().settings();
    settings.agents.show_terminal_chat = false;
    let saved = space.1.dashboard_state().replace_settings(settings).await;
    saved.expect("saved");
    space
        .1
        .hear_terminal(&log(StartedBy::Terminal), "bell", None);
    assert_eq!(waits(), 1);
}

#[tokio::test]
async fn after_a_fresh_start_in_the_terminal_the_new_conversation_is_followed() {
    let space = Space::new();
    let bell = space.video().await;
    let now = Utc::now().timestamp_millis();
    let since = |at: i64| now - T0 + at;
    space.write(&[asked(since(-60_000), "Ring the bell")]);
    let old = space.0.join(format!("claude/-work/{SESSION}.jsonl"));
    let old = std::fs::File::options().append(true).open(old);
    let long_ago = std::time::SystemTime::now() - Duration::from_secs(50);
    old.expect("log").set_modified(long_ago).expect("time");
    // Claude Code begins a new log, and the cecil it started keeps the name of the old one.
    let used = json!({ "type": "assistant", "uuid": "a1", "timestamp": time(since(-500)), "message": {
        "id": "m1", "stop_reason": "tool_use",
        "content": [{ "type": "tool_use", "id": "toolu_1", "name": "mcp__cecil__edit" }] } });
    let new = SESSION.replace("0001", "0002");
    space.write_in(&new, &[asked(since(-1_000), "Softer")]);
    let call = |at, id: &str| New {
        key: (ProviderKind::ClaudeCode, SESSION.to_string()),
        call: Call {
            at: now + at,
            project: bell.clone(),
        },
        id: Some(id.into()),
    };
    // Its log is a moment behind the call.
    space
        .1
        .terminal_chats
        .calls()
        .new
        .push(call(-400, "toolu_1"));
    space.1.read_terminals(now).await;
    assert!(space.chat(&bell).await.is_empty());
    space.write_in(&new, &[used]);
    space.1.read_terminals(now + 2_000).await;
    assert_eq!(space.chat(&bell).await, ["Softer"]);
}

#[tokio::test]
async fn an_agent_in_a_terminal_works_until_its_log_says_it_is_done() {
    let space = Space::new();
    let bell = space.video().await;
    let works = || space.1.terminal_works(&bell, ProviderKind::ClaudeCode);
    assert_eq!(works(), None);
    let log = AgentLog {
        app: UsageApp::ClaudeCode,
        by: StartedBy::Terminal,
        session: Some(SESSION.into()),
    };
    let now = Utc::now().timestamp_millis();
    space.write(&[asked(now - T0 - 1_000, "Ring the bell")]);
    space.1.hear_terminal(&log, &bell, None);
    assert_eq!(works(), Some(true));
    space.1.read_terminals(now).await;
    assert_eq!(works(), Some(true));
    space.write(&[answer(now - T0 + 500, "It rings.", "end_turn")]);
    assert_eq!(space.1.terminals_done(&bell), None);
    space.1.read_terminals(now + 1_000).await;
    assert_eq!(works(), Some(false));
    assert_eq!(space.1.terminals_done(&bell), Some(now + 1_000));
}
