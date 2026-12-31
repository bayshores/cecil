//! What the app's commands do when the engine refuses, fails or works on another video.

use cecil_agent::ServiceConfig;
use cecil_agent::timeline_edit::TimelineEditOp;

use super::stage_packs::install_curated_stage_pack;
use super::tests::TempDir;
use super::*;

/// One open video and the bridge's own command handler, without a window.
struct Desk {
    temp: TempDir,
    service: AgentService,
    bridge: BridgeRuntimeState,
    queue: Arc<Mutex<VecDeque<LiveEvent>>>,
    notify: broadcast::Sender<()>,
    project: String,
}

impl Desk {
    async fn new(tag: &str) -> Self {
        Self::open(tag, true).await
    }

    async fn open(tag: &str, no_outside: bool) -> Self {
        let temp = TempDir::new(tag);
        let mut config = ServiceConfig::new(&temp.path);
        config.no_outside = no_outside;
        let service = AgentService::open(config).expect("open service");
        let new = json!({ "action": "new", "name": "Desk", "width": 320, "height": 180, "duration": 1.0 });
        let made = service
            .call(ToolVerb::Project, new, desktop_caller(None))
            .await
            .expect("create project");
        Self {
            project: made.data["project"].as_str().expect("its id").to_string(),
            temp,
            service,
            bridge: BridgeRuntimeState::new(),
            queue: Arc::default(),
            notify: broadcast::channel(16).0,
        }
    }

    /// Runs one command and gives what the window is told.
    async fn run(&mut self, command: UiCommand) -> Vec<LiveEvent> {
        let rt = tokio::runtime::Handle::current();
        Box::pin(handle_ui_command(
            &self.service,
            &rt,
            command,
            &mut self.bridge,
            &self.queue,
            &self.notify,
        ))
        .await;
        self.queue.lock().expect("queue").drain(..).collect()
    }

    async fn job(&self, id: &str, project: &str) {
        let job = json!({ "id": id, "projectId": project, "status": "running" });
        let mut jobs = self.service.render_jobs().write().await;
        jobs.insert(id.to_string(), job);
    }

    /// The jobs that were canceled, by id.
    async fn canceled(&self) -> Vec<String> {
        let jobs = self.service.render_jobs().read().await;
        let gone = jobs.values().filter(|job| job["status"] == "cancelled");
        let mut ids: Vec<_> = gone.map(|job| event_words(job, "id")).collect();
        ids.sort();
        ids
    }
}

fn error_of(events: &[LiveEvent]) -> Option<&str> {
    events.iter().find_map(|event| match event {
        LiveEvent::ErrorFlash(text) => Some(text.as_str()),
        _ => None,
    })
}

fn synced(events: &[LiveEvent]) -> bool {
    (events.iter()).any(|event| matches!(event, LiveEvent::WorkspaceSynced { .. }))
}

#[tokio::test]
async fn a_refused_export_says_why_and_never_that_it_started() {
    let mut desk = Desk::new("refused").await;
    // The check of this very revision found an error, so a final render is refused.
    let layer = json!({ "op": "add_layer", "type": "text", "text": "Hello there", "x": 4000, "y": 4000, "fontSize": 40 });
    let edit = json!({ "project": desk.project, "ops": [layer] });
    let caller = desktop_caller(Some(desk.project.clone()));
    let edited = desk.service.call(ToolVerb::Edit, edit, caller.clone());
    edited.await.expect("add the words");
    let check = json!({ "project": desk.project });
    let checked = desk.service.call(ToolVerb::Check, check, caller);
    checked.await.expect("check it");
    let told = desk
        .run(UiCommand::StartRender {
            choice: ExportChoice::Video,
            out: None,
        })
        .await;
    let started = |event: &LiveEvent| {
        matches!(
            event,
            LiveEvent::StatusFlash(_) | LiveEvent::RenderProgress(_)
        )
    };
    assert!(!told.iter().any(started), "{told:?}");
    let why = error_of(&told).expect("the person is told");
    assert!(why.starts_with("Could not start render: "), "{why}");
    assert!(synced(&told), "the window's own progress goes away");
}

#[tokio::test]
async fn an_undo_is_asked_about_with_what_the_last_edit_did() {
    let mut desk = Desk::new("ask-undo").await;
    let caller = desktop_caller(Some(desk.project.clone()));
    let ops = json!([{ "op": "add_layer", "type": "text", "text": "Hello", "name": "Title" }]);
    let edit = json!({ "project": desk.project, "ops": ops });
    let edited = desk.service.call(ToolVerb::Edit, edit, caller);
    edited.await.expect("add a title");
    let told = desk.run(UiCommand::AskUndo).await;
    let [LiveEvent::AskUndo { question, .. }] = &told[..] else {
        panic!("{told:?}");
    };
    assert_eq!(question.words, "Should I undo adding the title?");
    let turn_id = question.turn_id.clone().expect("its turn");
    desk.run(UiCommand::RevertTurn { turn_id }).await;
    // Nothing is left: it says so instead of asking.
    let told = desk.run(UiCommand::AskUndo).await;
    let why = error_of(&told).expect("the person is told");
    assert!(why.contains("Nothing left to undo"), "{why}");
}

#[tokio::test]
async fn cancel_stops_only_the_render_of_the_open_video() {
    let mut desk = Desk::new("cancel").await;
    for n in 0..8 {
        desk.job(&format!("R-other-{n}"), "another-video").await;
    }
    let mine = desk.project.clone();
    let cancel = |job_id: &str| UiCommand::CancelRender {
        job_id: job_id.to_string(),
        project_id: mine.clone(),
    };
    desk.run(cancel("")).await;
    assert_eq!(desk.canceled().await, Vec::<String>::new());
    desk.job("R-mine", &mine).await;
    desk.run(cancel("")).await;
    assert_eq!(desk.canceled().await, ["R-mine"]);
    // Two renders of the same video: the one the window names stops.
    desk.job("R-draft", &mine).await;
    desk.job("R-export", &mine).await;
    desk.run(cancel("R-export")).await;
    assert_eq!(desk.canceled().await, ["R-export", "R-mine"]);
}

#[tokio::test]
async fn automatic_stays_automatic_after_a_save() {
    let mut desk = Desk::new("encoder").await;
    let mut state = AppState::demo_populated();
    state.settings.export_encoder = "auto".to_string();
    let settings = Box::new(state.settings.clone());
    let told = desk.run(UiCommand::SaveSettings { settings, rev: 1 }).await;
    for event in told {
        if let LiveEvent::WorkspaceSynced { state_patch, .. } = event {
            state_patch.apply_to(&mut state);
        }
    }
    assert_eq!(state.settings.export_encoder, "auto");
}

#[tokio::test]
async fn a_timeline_edit_that_fails_goes_back() {
    let mut desk = Desk::new("timeline").await;
    let told = desk
        .run(UiCommand::TimelineEdit(TimelineEditOp::TrimShot {
            shot_id: "gone".to_string(),
            new_duration: f64::NAN,
        }))
        .await;
    assert!(error_of(&told).is_some(), "{told:?}");
    assert!(synced(&told), "the saved timeline shows again");
}

#[tokio::test]
async fn a_queued_message_that_cannot_be_sent_stays_queued() {
    let mut desk = Desk::new("queued").await;
    let chat = desk.service.chat();
    let thread = chat
        .create_thread(&desk.service, ProviderKind::ClaudeCode, Some(&desk.project))
        .await
        .expect("thread");
    // The saved note refuses a range without length, so this message cannot be saved.
    let item = chat
        .enqueue_message(
            &desk.service,
            &thread.id,
            "warmer",
            None,
            Some((0.5, 0.5)),
            None,
        )
        .expect("queue it");
    let send = UiCommand::SendQueuedChatNow { queued_id: item.id };
    let told = desk.run(send).await;
    assert!(error_of(&told).is_some(), "{told:?}");
    let kept = desk.service.chat().load_thread(&thread.id).expect("read");
    let words: Vec<_> = kept
        .iter()
        .flat_map(|t| &t.queued)
        .map(|q| &q.text)
        .collect();
    assert_eq!(words, ["warmer"]);
}

/// Send now is pressed while the queue sends the same message itself.
#[tokio::test]
async fn a_queued_message_is_sent_once_when_two_send_it_at_once() {
    let desk = Desk::new("sent-once").await;
    let (service, chat) = (&desk.service, desk.service.chat());
    let thread = chat
        .create_thread(service, ProviderKind::ClaudeCode, Some(&desk.project))
        .await
        .expect("thread");
    let item = chat
        .enqueue_message(service, &thread.id, "warmer", Some(0.5), None, None)
        .expect("queue it");
    let rt = tokio::runtime::Handle::current();
    let send = async || {
        let mut bridge = BridgeRuntimeState::new();
        let queued_id = item.id.clone();
        let now = UiCommand::SendQueuedChatNow { queued_id };
        handle_ui_command(service, &rt, now, &mut bridge, &desk.queue, &desk.notify).await;
    };
    tokio::join!(send(), send());
    let now = chat.load_thread(&thread.id).expect("read").expect("thread");
    assert_eq!((now.messages.len(), now.queued.len()), (1, 0));
    let state = service.agent_state().read(&desk.project).await;
    let state = state.expect("state");
    assert_eq!((state.inbox.len(), state.notes.len()), (1, 1));
}

#[tokio::test]
async fn a_waiting_message_that_cannot_be_taken_out_says_why() {
    let mut desk = Desk::new("not-removed").await;
    let remove = |id: &str| UiCommand::RemoveQueuedChat {
        queued_id: id.to_string(),
    };
    let chat = desk.service.chat();
    let thread = chat
        .create_thread(&desk.service, ProviderKind::ClaudeCode, Some(&desk.project))
        .await
        .expect("thread");
    let item = chat
        .enqueue_message(&desk.service, &thread.id, "warmer", None, None, None)
        .expect("queue it");
    let told = desk.run(remove("q-gone")).await;
    assert!(synced(&told) && error_of(&told).is_some(), "{told:?}");
    // A file in the place of the chat's folder: the change cannot be saved.
    let folder = desk.temp.path.join("agent").join("chat").join(&thread.id);
    let aside = desk.temp.path.join("aside");
    fs::rename(&folder, &aside).expect("move it away");
    fs::write(&folder, "").expect("a file");
    let told = desk.run(remove(&item.id)).await;
    let why = error_of(&told).expect("the person is told");
    assert!(why.starts_with("Could not take the message out: "), "{why}");
    assert!(synced(&told), "the row comes back");
    fs::remove_file(&folder).expect("the file");
    fs::rename(&aside, &folder).expect("the folder is back");
    let told = desk.run(remove(&item.id)).await;
    assert_eq!(error_of(&told), None);
}

/// Only the end of a chat turn sends the queue, so a message waits there for nobody else.
#[tokio::test]
async fn a_message_does_not_queue_behind_another_agents_call() {
    let mut desk = Desk::new("outside").await;
    let crew = desk.service.crew();
    let on = Some(desk.project.as_str());
    let outside = crew.register_or_touch(Some("outside"), None, None, Some("codex"), on);
    crew.presence_start(&desk.service, &outside, on, "edit", Default::default());
    let told = desk
        .run(UiCommand::QueueChat {
            text: "warmer".to_string(),
            frame_time: Some(0.5),
            range: None,
            spot: None,
        })
        .await;
    assert_eq!(error_of(&told), None);
    let chat = desk.service.chat();
    let thread = chat.thread_for_project(&desk.service, &desk.project).await;
    let thread = thread.expect("read").expect("a thread");
    assert!(thread.queued.is_empty(), "nothing would ever send it");
    let state = desk.service.agent_state().read(&desk.project).await;
    let state = state.expect("agent state");
    assert_eq!(state.inbox.len(), 1, "the working agent hears of it");
    assert_eq!(state.notes.len(), 1, "it is pinned");
}

/// The words that go back into the chat box, told after the sync that drops the window's own row.
fn given_back(events: &[LiveEvent]) -> Vec<&str> {
    let shown = events
        .iter()
        .skip_while(|event| !matches!(event, LiveEvent::WorkspaceSynced { .. }));
    shown
        .filter_map(|event| match event {
            LiveEvent::MessageBack(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_new_message_that_cannot_be_sent_goes_back_into_the_chat_box() {
    let mut desk = Desk::new("given-back").await;
    let queue_it = |text: &str| UiCommand::QueueChat {
        text: text.to_string(),
        frame_time: None,
        range: None,
        spot: None,
    };
    let chat = desk.service.chat();
    let thread = chat
        .create_thread(&desk.service, ProviderKind::ClaudeCode, Some(&desk.project))
        .await
        .expect("thread");
    let _run = chat.start_run(&desk.service, &thread.id).expect("a turn");
    for n in 0..cecil_agent::chat::MAX_QUEUED_MESSAGES {
        let told = desk.run(queue_it(&format!("note {n}"))).await;
        assert_eq!(error_of(&told), None);
        assert!(given_back(&told).is_empty());
    }
    let told = desk.run(queue_it("one too many")).await;
    assert!(error_of(&told).is_some(), "{told:?}");
    assert_eq!(given_back(&told), ["one too many"]);

    // The saved note refuses a range without length.
    let told = desk
        .run(UiCommand::SendRangeMessage {
            text: "warmer".to_string(),
            start: 0.5,
            end: 0.5,
        })
        .await;
    assert!(error_of(&told).is_some(), "{told:?}");
    assert_eq!(given_back(&told), ["warmer"]);

    // A waiting row that is gone says so.
    let queued_id = "q-local-1".to_string();
    let told = desk.run(UiCommand::SendQueuedChatNow { queued_id }).await;
    assert!(synced(&told) && error_of(&told).is_some(), "{told:?}");
}

/// Opened from Finder the app gets a short PATH, so it asks `media_tool` as the renderer does.
/// The test runs itself again with that PATH.
#[tokio::test]
async fn the_apps_own_ffmpeg_counts_as_found() {
    const NAME: &str = "live_bridge::command_tests::the_apps_own_ffmpeg_counts_as_found";
    if std::env::var_os("CECIL_FFMPEG").is_some() {
        let mut desk = Desk::new("tools").await;
        let tools = desk.bridge.storage_snapshot(&desk.temp.path);
        assert!(tools.ffmpeg_ok, "ffmpeg is there");
        assert!(!tools.ffprobe_ok, "this ffprobe is not there");
        return;
    }
    let temp = TempDir::new("tool-file");
    let ffmpeg = temp.path.join("ffmpeg");
    fs::write(&ffmpeg, "").expect("a tool");
    let again = std::process::Command::new(std::env::current_exe().expect("this test"))
        .args(["--exact", NAME, "--nocapture"])
        .env("PATH", "/usr/bin:/bin")
        .env("CECIL_FFMPEG", &ffmpeg)
        .env("CECIL_FFPROBE", temp.path.join("gone"))
        .output()
        .expect("run it again");
    let said = String::from_utf8_lossy(&again.stderr);
    assert!(again.status.success(), "{said}");
}

/// The server takes the call and says nothing yet; then it is gone.
#[tokio::test]
async fn a_background_pack_downloads_beside_the_other_commands() {
    let mut desk = Desk::open("pack-beside", false).await;
    let server = std::net::TcpListener::bind("127.0.0.1:0").expect("listen");
    let runtime = cecil_store::RuntimeInfo {
        version: 1,
        origin: format!("http://{}", server.local_addr().expect("address")),
        owner_token: "a1".repeat(32),
        pid: None,
    };
    let file = desk.temp.path.join("runtime.json");
    cecil_store::write_runtime_file(&file, &runtime).expect("runtime");
    let mut wake = desk.notify.subscribe();
    let install = desk.run(UiCommand::InstallCuratedStageTheme {
        id: "rain-glass".to_string(),
        repo: "owner/packs".to_string(),
        path: "rain".to_string(),
    });
    let told = tokio::time::timeout(Duration::from_secs(3), install).await;
    assert_eq!(told.expect("the next command waits for it").len(), 0);
    drop(server);
    let woken = tokio::time::timeout(Duration::from_secs(10), wake.recv()).await;
    assert!(woken.is_ok(), "the download never ended");
    let told: Vec<_> = desk.queue.lock().expect("queue").drain(..).collect();
    let why = error_of(&told).expect("the person is told");
    assert!(why.contains("rain-glass"), "{why}");
}

/// The local server takes a pack only with its id and from the owner of this cecil.
#[tokio::test]
async fn a_background_pack_is_asked_for_by_id_and_as_the_owner() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let temp = TempDir::new("pack");
    let server = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("listen");
    let token = "a1".repeat(32);
    let runtime = cecil_store::RuntimeInfo {
        version: 1,
        origin: format!("http://{}", server.local_addr().expect("address")),
        owner_token: token.clone(),
        pid: None,
    };
    cecil_store::write_runtime_file(&temp.path.join("runtime.json"), &runtime).expect("runtime");
    let answer = async {
        let (mut stream, _) = server.accept().await.expect("a request");
        let mut asked = String::new();
        while !asked.contains("\"path\"") {
            let mut part = [0u8; 2048];
            let n = stream.read(&mut part).await.expect("read");
            assert!(n > 0, "ended early: {asked}");
            asked.push_str(&String::from_utf8_lossy(&part[..n]));
        }
        let body = r#"{"error":"The pack is too large."}"#;
        let reply = format!(
            "HTTP/1.1 400 Bad Request\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(reply.as_bytes()).await.expect("answer");
        asked
    };
    let ask = install_curated_stage_pack(&temp.path, "rain-glass", "owner/packs", "rain");
    let (asked, told) = tokio::join!(answer, ask);
    assert!(asked.contains(r#""id":"rain-glass""#), "{asked}");
    assert!(
        asked
            .to_lowercase()
            .contains(&format!("x-cecil-owner: {token}")),
        "{asked}"
    );
    let why = told.expect_err("the server refused");
    assert!(why.contains("The pack is too large."), "{why}");
}

/// The agent asks which idea to take and ends its turn. The person's answer starts it again, with
/// the answer in its words and in the chat. The agent is a stand-in, as in the restart test.
#[test]
fn an_answer_starts_the_agent_that_had_stopped() {
    const NAME: &str = "live_bridge::command_tests::an_answer_starts_the_agent_that_had_stopped";
    let Some(stub) = std::env::var_os("CECIL_CLAUDE").map(PathBuf::from) else {
        let temp = TempDir::new("stand-in-answer");
        let stub = temp.path.join("agent");
        let script = "#!/bin/sh\nread -r asked\nprintf '%s ' \"$asked\" | tr '\\n' ' ' >> \"$0.log\"\necho >> \"$0.log\"\n\
                      echo '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"Pick one.\",\"session_id\":\"kept\"}'\n";
        cecil_platform::shell::write_script(&stub, script).expect("a stand-in");
        let again = std::process::Command::new(std::env::current_exe().expect("this test"))
            .args(["--exact", NAME, "--nocapture"])
            .env("HOME", &temp.path)
            .env("CECIL_CLAUDE", &stub)
            .env_remove("CECIL_NO_OUTSIDE")
            .output()
            .expect("run it again");
        let said = String::from_utf8_lossy(&again.stderr);
        assert!(again.status.success(), "{said}");
        return;
    };
    let log = PathBuf::from(format!("{}.log", stub.display()));
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    rt.block_on(async {
        let mut desk = Desk::open("answer-wakes", false).await;
        let project = desk.project.clone();
        let starts = async |count: usize, desk: &Desk| {
            for _ in 0..200 {
                let text = fs::read_to_string(&log).unwrap_or_default();
                let thread = desk
                    .service
                    .chat()
                    .thread_for_project(&desk.service, &project);
                let thread = thread.await.expect("chat");
                let ended = thread.is_some_and(|thread| {
                    !thread.state.is_alive() && !desk.service.chat().is_running(&thread.id)
                });
                if ended && text.lines().count() >= count {
                    return text.lines().last().unwrap_or("").to_string();
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!("the agent did not start and end {count} times");
        };
        let ask = UiCommand::SendChat {
            text: "Make a bell film".to_string(),
            frame_time: None,
        };
        assert_eq!(error_of(&desk.run(ask).await), None);
        starts(1, &desk).await;
        let round = json!({ "id": "T1", "kind": "sketch", "status": "waiting",
            "question": "Which idea?", "options": [
                { "letter": "A", "name": "The rope" }, { "letter": "B", "name": "The street" }] });
        let asked = move |state: &mut AgentState| {
            state.extra.insert("tries".to_string(), json!([round]));
        };
        desk.service
            .agent_state()
            .update(&project, asked)
            .await
            .expect("ask");
        // A question back starts it too, and the ideas go on waiting.
        let back = UiCommand::WriteBack {
            question: DecisionTarget::new(project.clone(), "T1"),
            text: "what is different about B?".to_string(),
        };
        assert_eq!(error_of(&desk.run(back).await), None);
        let heard = starts(2, &desk).await;
        assert!(heard.contains("what is different about B?"), "{heard}");
        assert!(heard.contains("T1 is still open"), "{heard}");
        assert!(heard.contains("B: The street"), "{heard}");
        let state = desk.service.agent_state().read(&project).await;
        let state = state.expect("state");
        assert_eq!(state.extra["tries"][0]["status"], "waiting");
        let twice = state.inbox.iter().any(|line| line["kind"] == "reply");
        assert!(!twice, "it has the words already");
        let pick = UiCommand::AnswerDecision {
            target: DecisionTarget::new(project.clone(), "T1"),
            kind: DecisionKind::TrySketch,
            choice_index: Some(1),
            approved: Some(true),
            always: false,
            note: None,
        };
        assert_eq!(error_of(&desk.run(pick).await), None);
        let heard = starts(3, &desk).await;
        assert!(heard.contains("B: The street"), "{heard}");
        let chat = desk
            .service
            .chat()
            .thread_for_project(&desk.service, &project);
        let chat = chat.await.expect("chat").expect("a thread");
        assert!(
            chat.messages
                .iter()
                .any(|said| said.text == "B: The street")
        );

        // A fresh session remembers nothing, so it is told what was said.
        let switch = UiCommand::SwitchChatModel {
            provider: "claude-code".to_string(),
            model: None,
            effort: None,
            reset_session: true,
            stop_active: false,
        };
        assert_eq!(error_of(&desk.run(switch).await), None);
        let next = UiCommand::SendChat {
            text: "Make it blue".to_string(),
            frame_time: None,
        };
        assert_eq!(error_of(&desk.run(next).await), None);
        let heard = starts(4, &desk).await;
        assert!(heard.contains("Make a bell film"), "{heard}");
        assert_eq!(heard.matches("Make it blue").count(), 1, "{heard}");

        // An agent in a terminal asked, in the same app as the chat's own: the pick is that one's,
        // and the app's own does not start next to it.
        let round = json!({ "id": "T8", "kind": "try", "status": "waiting", "inApp": false,
            "question": "Which rider?", "options": [
                { "letter": "A", "name": "The old one" }, { "letter": "B", "name": "The new one" }] });
        let asked = move |state: &mut AgentState| {
            state.extra.insert("tries".to_string(), json!([round]));
        };
        let kept = desk.service.agent_state();
        kept.update(&project, asked).await.expect("ask");
        let pick = UiCommand::AnswerDecision {
            target: DecisionTarget::new(project.clone(), "T8"),
            kind: DecisionKind::TrySketch,
            choice_index: Some(1),
            approved: Some(true),
            always: false,
            note: None,
        };
        assert_eq!(error_of(&desk.run(pick).await), None);
        starts(4, &desk).await;
        let heard = fs::read_to_string(&log).expect("what the app's agent heard");
        assert!(!heard.contains("The new one"), "{heard}");

        // An agent in a terminal asked: it gets the words, and the app's own does not start.
        let round = json!({ "id": "C9", "kind": "board", "status": "waiting", "client": "codex",
            "question": "The storyboard is ready", "rev": 1 });
        let asked = move |state: &mut AgentState| state.stops.push(round);
        let kept = desk.service.agent_state();
        kept.update(&project, asked).await.expect("ask");
        let note = UiCommand::WriteBack {
            question: DecisionTarget::new(project.clone(), "C9"),
            text: "the helmet looks like a ball".to_string(),
        };
        assert_eq!(error_of(&desk.run(note).await), None);
        starts(4, &desk).await;
        let log = fs::read_to_string(&log).expect("what the app's agent heard");
        assert!(!log.contains("helmet"), "{log}");
        let state = desk.service.agent_state().read(&project).await;
        let told = |line: &Value| {
            line["about"] == "C9" && line.to_string().contains("the helmet looks like a ball")
        };
        assert!(state.expect("state").inbox.iter().any(told));
    });
}

/// The app quits while an agent works, as with setup's restart, and is back at once. The agent is
/// a stand-in, so the test runs itself again with the stand-in as the agent app.
#[test]
fn an_agent_goes_on_in_its_chat_after_a_restart() {
    const NAME: &str = "live_bridge::command_tests::an_agent_goes_on_in_its_chat_after_a_restart";
    let Some(stub) = std::env::var_os("CECIL_CLAUDE").map(PathBuf::from) else {
        let temp = TempDir::new("stand-in");
        let stub = temp.path.join("agent");
        let script = "#!/bin/sh\nread -r asked\nprintf '%s ' \"$$\" \"$@\" \"$asked\" | tr '\\n' ' ' >> \"$0.log\"\n\
                      echo >> \"$0.log\"\n\
                      echo '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"kept\"}'\nexec sleep 30\n";
        cecil_platform::shell::write_script(&stub, script).expect("a stand-in");
        let again = std::process::Command::new(std::env::current_exe().expect("this test"))
            .args(["--exact", NAME, "--nocapture"])
            .env("HOME", &temp.path)
            .env("CECIL_CLAUDE", &stub)
            .env_remove("CECIL_NO_OUTSIDE")
            .output()
            .expect("run it again");
        let said = String::from_utf8_lossy(&again.stderr);
        assert!(again.status.success(), "{said}");
        return;
    };
    let log = PathBuf::from(format!("{}.log", stub.display()));
    let starts = |count: usize| {
        for _ in 0..100 {
            let text = fs::read_to_string(&log).unwrap_or_default();
            if text.lines().count() >= count {
                return text.lines().map(str::to_string).collect::<Vec<_>>();
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the agent did not start {count} times");
    };

    let first = tokio::runtime::Runtime::new().expect("runtime");
    let desk = first.block_on(async {
        let mut desk = Desk::open("restart", false).await;
        desk.service.chat().own_runs();
        let ask = UiCommand::SendChat {
            text: "Make it blue".to_string(),
            frame_time: None,
        };
        let told = desk.run(ask).await;
        assert_eq!(error_of(&told), None);
        desk
    });
    let pid = starts(1)[0].split(' ').next().unwrap_or("").to_string();
    let chats = desk.service.chat();
    let has_session = || {
        let thread = first.block_on(chats.thread_for_project(&desk.service, &desk.project));
        thread.is_ok_and(|found| found.is_some_and(|thread| thread.session.is_some()))
    };
    for _ in 0..100 {
        if has_session() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(has_session(), "the chat keeps the agent's session");
    chats.note_quit(now_epoch_ms() as i64);
    drop(first);
    // Killed, it stays listed as a zombie (Z) while this test, its parent, runs.
    let state = || {
        let ps = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid])
            .output();
        String::from_utf8_lossy(&ps.expect("ps").stdout)
            .trim()
            .to_string()
    };
    let alive = || !matches!(state().chars().next(), None | Some('Z'));
    for _ in 0..40 {
        if !alive() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!alive(), "the old agent still works: {}", state());

    let next = tokio::runtime::Runtime::new().expect("runtime");
    next.block_on(async {
        let service = AgentService::open(ServiceConfig::new(&desk.temp.path)).expect("open again");
        service.chat().own_runs();
        let (queue, notify) = (Arc::default(), broadcast::channel(16).0);
        chat::carry_on_after_restart(&mut CommandCtx {
            service: &service,
            rt: &tokio::runtime::Handle::current(),
            state: &mut BridgeRuntimeState::new(),
            queue: &queue,
            notify: &notify,
        })
        .await;
        let told: Vec<LiveEvent> = queue.lock().expect("queue").drain(..).collect();
        assert_eq!(error_of(&told), None);
        let opened =
            |event: &LiveEvent| matches!(event, LiveEvent::OpenVideo(id) if *id == desk.project);
        assert!(told.iter().any(opened), "{told:?}");
    });
    let second = &starts(2)[1];
    assert!(
        second.contains("cecil restarted in the middle of your job"),
        "{second}"
    );
    assert!(second.contains("--resume kept"), "{second}");
}

async fn add(desk: &Desk, name: &str) {
    let ops = json!([{ "op": "add_layer", "type": "text", "name": name, "text": "Night" }]);
    let edit = json!({ "project": desk.project, "ops": ops });
    let caller = desktop_caller(Some(desk.project.clone()));
    let made = desk.service.call(ToolVerb::Edit, edit, caller).await;
    let made = made.expect("an answer");
    assert!(made.ok, "{}", made.text);
}

/// The storyboard's film stands in for the project on the screen while its question waits, and
/// the person's changes reach the storyboard, never the video.
#[tokio::test]
async fn a_waiting_storyboard_plays_in_place_of_the_project() {
    let mut desk = Desk::new("board-screen").await;
    let pid = desk.project.clone();
    let shot = |id: &str, cue: f64, name: &str, words: &str| {
        json!({ "id": id, "cue": cue, "dur": 3, "name": name, "text": { "text": words },
            "why": words, "move": { "none": "a quiet hold" } })
    };
    let mut bell = shot("S2", 3.0, "The bell rings", "Dawn over the roofs");
    bell["alts"] = json!([{ "name": "Quiet bell", "text": { "text": "It stays still" },
        "why": "calmer" }]);
    let ops = json!([
        { "op": "update_scene", "properties": { "duration": 9 } },
        { "op": "board", "music": "none", "open": ["Which name goes last?"], "shots": [
            shot("S1", 0.0, "Night", "The village sleeps"), bell,
            shot("S3", 6.0, "Windows", "Every window lights up") ] },
    ]);
    let edit = json!({ "project": pid, "ops": ops });
    let caller = desktop_caller(Some(pid.clone()));
    let made = desk.service.call(ToolVerb::Edit, edit, caller).await;
    let made = made.expect("an answer");
    assert!(made.ok, "{}", made.text);
    let sync = |events: Vec<LiveEvent>| {
        let last = events.into_iter().rev().find_map(|event| match event {
            LiveEvent::WorkspaceSynced {
                state_patch,
                active_document,
            } => Some((state_patch, active_document.expect("a document"))),
            _ => None,
        });
        last.expect("a sync")
    };
    // Before the agent asks, the person already watches what is drawn so far.
    let (early, _) = sync(desk.run(UiCommand::KeepShareLinks).await);
    let mut window = AppState::demo_empty_1s();
    early.apply_to(&mut window);
    assert!(window.shows_storyboard_film() && window.decision.is_none());

    let ask = |rev: u64| {
        move |state: &mut AgentState| {
            cecil_agent::stops::ask_stop(
                state,
                cecil_agent::stops::StopKind::Board,
                "The storyboard is ready (C1): 3 shots, 9 s",
                rev,
                None,
            );
        }
    };
    desk.service
        .agent_state()
        .update(&pid, ask(2))
        .await
        .unwrap();

    let (seen, film) = sync(desk.run(UiCommand::KeepShareLinks).await);
    let mut window = AppState::demo_empty_1s();
    seen.apply_to(&mut window);
    assert!(window.shows_storyboard_film() && window.asks_over_message_box());
    // Of the engine's long ask only the agent's own question is there.
    let about = window
        .decision
        .as_ref()
        .and_then(|d| d.context_detail.as_deref());
    let (message, ..) = super::board_screen::BOARD_WORDS;
    assert_eq!(
        about,
        Some(format!("{message}\nWhich name goes last?").as_str())
    );
    let names: Vec<&str> = window.storyboard.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(names, ["Night", "The bell rings", "Windows"]);
    assert_eq!(window.lanes.captions[1].text, "Dawn over the roofs");
    assert!(!film.scenes[0].layers.is_empty(), "nothing plays");
    let saved = desk.service.store().get_project(&pid).await.unwrap();
    let saved = saved.expect("the project");
    assert!(saved.document.scenes[0].layers.is_empty(), "it was saved");
    assert_eq!(window.project.title, "Desk");

    // Each other version comes as a whole film.
    let work = |work| UiCommand::Board {
        project_id: pid.clone(),
        shot: "S2".into(),
        work,
    };
    let mut events = desk.run(work(BoardWork::ShowVersions)).await;
    for _ in 0..200 {
        if !events.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        events.extend(desk.queue.lock().expect("queue").drain(..));
    }
    assert!(
        matches!(&events[..], [LiveEvent::Version { shot, letter: 'B', part: VersionPart::Film(_) }] if shot == "S2"),
        "{events:?}"
    );

    // Using it, then taking the shot out, changes the storyboard only.
    let (seen, _) = sync(desk.run(work(BoardWork::UseVersion('B'))).await);
    assert_eq!(seen.storyboard[1].title, "Quiet bell");
    let (seen, _) = sync(desk.run(work(BoardWork::RemoveShot)).await);
    assert_eq!(seen.storyboard.len(), 2);
    let saved = desk.service.store().get_project(&pid).await.unwrap();
    let saved = saved.expect("the project").document;
    assert!(saved.scenes[0].layers.is_empty() && saved.board.is_some_and(|b| b.shots.len() == 2));

    // After a typed change the draft they saw stays, whatever the agent does to the storyboard,
    // until it asks about the new one.
    let typed = UiCommand::AnswerDecision {
        target: DecisionTarget::new(pid.clone(), "C1"),
        kind: DecisionKind::Storyboard,
        choice_index: None,
        approved: None,
        always: false,
        note: Some("Leave the windows out".to_string()),
    };
    desk.run(typed).await;
    let change = UiCommand::Board {
        project_id: pid.clone(),
        shot: "S3".into(),
        work: BoardWork::RemoveShot,
    };
    let (seen, _) = sync(desk.run(change).await);
    seen.apply_to(&mut window);
    assert!(window.shows_storyboard_film() && window.decision.is_none());
    assert_eq!(window.storyboard.len(), 2);
    assert_eq!(window.agent_next, Some(crate::state::AgentNext::ChangesIt));
    desk.service
        .agent_state()
        .update(&pid, ask(5))
        .await
        .unwrap();
    let (seen, _) = sync(desk.run(UiCommand::KeepShareLinks).await);
    seen.apply_to(&mut window);
    assert!(window.shows_storyboard_film() && window.decision.is_some());
    assert_eq!(window.storyboard.len(), 1);

    // "Start over", written, puts the film away at once. After "Make it" it stays, without a question and
    // without an export, until the video has its first picture.
    let answer = |choice, id: &str| UiCommand::AnswerDecision {
        target: DecisionTarget::new(pid.clone(), id),
        kind: DecisionKind::Storyboard,
        choice_index: Some(choice),
        approved: None,
        always: false,
        note: None,
    };
    let mut start_over = answer(0, "C2");
    if let UiCommand::AnswerDecision {
        choice_index,
        approved,
        note,
        ..
    } = &mut start_over
    {
        (*choice_index, *approved, *note) = (None, Some(false), Some("start over".into()));
    }
    let (seen, _) = sync(desk.run(start_over).await);
    seen.apply_to(&mut window);
    assert!(window.board.is_none() && window.decision.is_none());
    let left = window.storyboard.len() + window.layers.len() + window.lanes.captions.len();
    assert_eq!(left, 0, "something of it is still in the timeline");
    assert_eq!(window.agent_next, Some(crate::state::AgentNext::StartsOver));
    // A picked idea is in the video already: it is not the build.
    add(&desk, "idea").await;
    desk.service
        .agent_state()
        .update(&pid, ask(6))
        .await
        .unwrap();
    let (seen, _) = sync(desk.run(answer(0, "C3")).await);
    seen.apply_to(&mut window);
    assert!(window.shows_storyboard_film() && window.decision.is_none());
    assert_eq!(window.storyboard.len(), 1);
    add(&desk, "first").await;
    let (seen, own) = sync(desk.run(UiCommand::KeepShareLinks).await);
    seen.apply_to(&mut window);
    assert!(window.board.is_none() && own.scenes[0].layers.len() == 2);

    // The rough cut asks as the storyboard does: over the message box, in plain words.
    let now = desk.service.store().get_project(&pid).await.unwrap();
    let rev = now.expect("the project").revision;
    let rough = move |state: &mut AgentState| {
        let ask = "Rough cut (C4), 9 s: do the story, the order and the pacing work?";
        let kind = cecil_agent::stops::StopKind::Rough;
        // This video is shorter than those that have a rough cut.
        let brief = state.brief.get_or_insert_with(|| json!({}));
        brief["controls"]["skipUnder"]["rough"] = json!(1);
        cecil_agent::stops::ask_stop(state, kind, ask, rev, None);
    };
    let states = |desk: &Desk| desk.service.agent_state().clone();
    states(&desk).update(&pid, rough).await.unwrap();
    let (seen, _) = sync(desk.run(UiCommand::KeepShareLinks).await);
    seen.apply_to(&mut window);
    let asked = window.decision.clone().expect("the rough cut's question");
    assert!(asked.kind == DecisionKind::RoughCut && window.asks_over_message_box());
    assert!(!format!("{asked:?}").contains("(C4)"), "{asked:?}");
    let yes = UiCommand::AnswerDecision {
        target: asked.target,
        kind: asked.kind,
        choice_index: Some(0),
        approved: None,
        always: false,
        note: None,
    };
    desk.run(yes).await;
    let state = states(&desk).read(&pid).await.unwrap();
    let answered = state.stops.last().map(|round| round["status"].clone());
    assert_eq!(answered, Some(json!("approved")));
}

/// An answered quick question stands in the chat with its answer. "Change" takes it away and asks
/// again, and the agent is left alone until the last one is answered.
#[tokio::test]
async fn an_answered_question_stands_in_the_chat_until_it_is_changed() {
    let mut desk = Desk::new("quick-chat").await;
    let chat = desk.service.chat();
    chat.create_thread(&desk.service, ProviderKind::ClaudeCode, Some(&desk.project))
        .await
        .expect("a chat");
    let questions = json!({ "project": desk.project, "action": "ask", "questions": [
        { "for": "message", "question": "Who is this for?", "options": ["Climbers", "Ringers"] },
        { "for": "key_moment", "question": "What does it show?", "several": true,
            "options": ["The rope", "The street", "The bell"] }] });
    let asked = desk
        .service
        .call(ToolVerb::Notes, questions, desktop_caller(None));
    assert!(asked.await.expect("an answer").ok);

    let target = |id: &str| DecisionTarget::new(desk.project.clone(), id);
    let (first, second) = (target("T1"), target("T2"));
    let tap = UiCommand::AnswerDecision {
        target: first.clone(),
        kind: DecisionKind::TryQuestion,
        choice_index: Some(1),
        approved: Some(true),
        always: false,
        note: None,
    };
    let several = UiCommand::UseAnswers {
        target: second,
        picks: vec![0, 2],
    };
    for (command, open, stands) in [
        (tap, Some("T2"), vec![("T1", "Ringers")]),
        (UiCommand::AskAgain(first), Some("T1"), vec![]),
        (several, Some("T1"), vec![("T2", "The rope, The bell")]),
    ] {
        let events = desk.run(command).await;
        assert_eq!(error_of(&events), None);
        let synced = events.iter().rev().find_map(|event| match event {
            LiveEvent::WorkspaceSynced { state_patch, .. } => Some(state_patch),
            _ => None,
        });
        let patch = synced.expect("what the window shows");
        let waits = patch.decision.as_ref().map(|d| d.target.item_id.as_str());
        assert_eq!(waits, open);
        let shown: Vec<_> = (patch.chat_messages.iter())
            .filter_map(|said| Some((said.answers.as_ref()?.id.as_str(), said.text.as_str())))
            .collect();
        assert_eq!(shown, stands);
        assert_eq!(
            patch.chat_messages.len(),
            stands.len(),
            "no old answer is left"
        );
    }
}

/// A question on the side starts an agent of its own that may only look. The main chat, its agent
/// and what waits for it stay as they are.
#[test]
fn a_side_chat_answers_and_leaves_the_main_chat_alone() {
    const NAME: &str =
        "live_bridge::command_tests::a_side_chat_answers_and_leaves_the_main_chat_alone";
    let Some(stub) = std::env::var_os("CECIL_CLAUDE").map(PathBuf::from) else {
        let temp = TempDir::new("stand-in-side");
        let stub = temp.path.join("agent");
        let script = "#!/bin/sh\nread -r asked\necho \"side=$CECIL_SIDE_CHAT $* $asked\" | tr '\\n' ' ' >> \"$0.log\"\necho >> \"$0.log\"\n\
                      echo '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"kept\"}'\n\
                      echo '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"It gets louder.\",\"session_id\":\"kept\"}'\n";
        cecil_platform::shell::write_script(&stub, script).expect("a stand-in");
        let again = std::process::Command::new(std::env::current_exe().expect("this test"))
            .args(["--exact", NAME, "--nocapture"])
            .env("HOME", &temp.path)
            .env("CECIL_CLAUDE", &stub)
            .env_remove("CECIL_NO_OUTSIDE")
            .output()
            .expect("run it again");
        let said = String::from_utf8_lossy(&again.stderr);
        assert!(again.status.success(), "{said}");
        return;
    };
    let log = PathBuf::from(format!("{}.log", stub.display()));
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    rt.block_on(async {
        let mut desk = Desk::open("side-chat", false).await;
        let chats = Arc::clone(desk.service.chat());
        let made =
            chats.create_thread(&desk.service, ProviderKind::ClaudeCode, Some(&desk.project));
        let main = made.await.expect("main chat").id;
        let said = chats.append_user_message(&desk.service, &main, "Make a bell film");
        said.expect("the first request");
        // The main agent is at work, and one message waits for it.
        chats
            .start_run_tracked(&desk.service, &main)
            .expect("a run");
        let waits = chats.enqueue_message(&desk.service, &main, "Then blue", None, None, None);
        waits.expect("a waiting message");
        let before = chats.load_thread(&main).expect("read").expect("there");

        let mut chat = None;
        for (count, text) in ["Why this song?", "And the end?"].into_iter().enumerate() {
            let ask = UiCommand::SideChat(SideChatCommand::Send {
                chat: chat.clone(),
                text: text.to_string(),
                agent: None,
            });
            assert_eq!(error_of(&desk.run(ask).await), None);
            for _ in 0..200 {
                let (snap, _) = build_workspace_snapshot(&desk.service).await;
                let side = snap.side_chats.first().expect("the side chat");
                chat = Some(side.id.clone());
                if !side.working && side.messages.len() == 2 * (count + 1) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        let (snap, _) = build_workspace_snapshot(&desk.service).await;
        assert_eq!(snap.side_chats.len(), 1);
        let texts: Vec<&str> = snap.side_chats[0]
            .messages
            .iter()
            .map(|m| m.text.as_str())
            .collect();
        assert_eq!(
            texts,
            [
                "Why this song?",
                "It gets louder.",
                "And the end?",
                "It gets louder."
            ]
        );
        let heard = fs::read_to_string(&log).expect("the agent ran");
        let turns: Vec<&str> = heard.lines().collect();
        assert_eq!(turns.len(), 2, "{heard}");
        assert!(
            turns.iter().all(|turn| turn.starts_with("side=1 ")),
            "{heard}"
        );
        assert!(turns[0].contains("Make a bell film") && !turns[0].contains("--resume"));
        assert!(turns[1].contains("--resume kept") && !turns[1].contains("Make a bell film"));

        let after = chats.load_thread(&main).expect("read").expect("there");
        assert_eq!(after, before);
        assert!(chats.is_running(&main));
        let state = desk.service.agent_state().read(&desk.project).await;
        assert!(state.expect("state").inbox.is_empty());
    });
}

/// What the video lacks is asked like any other question: each answer reaches the agent, stands in
/// the chat, and a file the person gives is named for the agent.
#[tokio::test]
async fn missing_material_is_asked_with_answers_to_click() {
    let mut desk = Desk::new("material").await;
    let chat = desk.service.chat();
    chat.create_thread(&desk.service, ProviderKind::ClaudeCode, Some(&desk.project))
        .await
        .expect("a chat");
    let item = |ask: &str| {
        json!({ "what": "a recording of it", "why": "it should show the bell", "ask": ask,
        "options": [{ "do": "Draw the bell instead", "cost": "no real bell", "recommended": true }] })
    };
    let asks = [
        "Do you have the bell?",
        "Do you have the rope?",
        "Do you have the tower?",
    ];
    let needs = json!({ "project": desk.project, "action": "needs", "items": asks.map(item) });
    let asked = desk
        .service
        .call(ToolVerb::Notes, needs, desktop_caller(None));
    assert!(asked.await.expect("an answer").ok);

    let target = |id: &str| DecisionTarget::new(desk.project.clone(), id);
    let answer = |id: &str, choice_index, note: Option<&str>| UiCommand::AnswerDecision {
        target: target(id),
        kind: DecisionKind::Material,
        choice_index,
        approved: Some(note.is_none()),
        always: false,
        note: note.map(str::to_string),
    };
    let file = MessageFile {
        name: "bell.mp4".into(),
        src: "/api/media/bell.mp4".into(),
    };
    let wait = async |desk: &Desk| {
        let wait = json!({ "action": "wait", "id": "M1", "seconds": 0, "project": desk.project });
        let heard = desk
            .service
            .call(ToolVerb::Notes, wait, CallerContext::for_channel("mcp"));
        heard.await.expect("an answer").text
    };
    assert!(wait(&desk).await.contains("still waits"));
    for (command, open, said) in [
        (UiCommand::RefreshAll, Some("M1"), None),
        (
            UiCommand::GiveMaterial(target("M1"), vec![file]),
            Some("M2"),
            Some("Yes, I'll add it"),
        ),
        (
            answer("M2", Some(1), None),
            Some("M3"),
            Some("Draw the bell instead"),
        ),
        (
            answer("M3", None, Some("only its shadow")),
            None,
            Some("only its shadow"),
        ),
    ] {
        let events = desk.run(command).await;
        assert_eq!(error_of(&events), None);
        let synced = events.iter().rev().find_map(|event| match event {
            LiveEvent::WorkspaceSynced { state_patch, .. } => Some(state_patch),
            _ => None,
        });
        let patch = synced.expect("what the window shows");
        let waits = patch.decision.as_ref();
        assert_eq!(waits.map(|asked| asked.target.item_id.as_str()), open);
        if let Some(asked) = waits {
            assert_eq!(
                (asked.kind, asked.options.len()),
                (DecisionKind::Material, 2)
            );
        }
        let last = patch.chat_messages.last();
        assert_eq!(last.map(|message| message.text.as_str()), said);
    }
    let state = desk.service.agent_state().read(&desk.project).await;
    let heard = json!(state.expect("state").inbox).to_string();
    assert!(wait(&desk).await.contains("gave it, use it: bell.mp4"));
    for words in [
        "bell.mp4 (/api/media/bell.mp4)",
        "make it: Draw the bell instead",
        "only its shadow",
    ] {
        assert!(heard.contains(words), "{words}: {heard}");
    }
}

/// Home's Start with a short request: nobody chose a length, so the agent first asks what the
/// request leaves open, and nothing of the three stops is skipped.
#[tokio::test]
async fn a_short_request_from_home_is_asked_about_first() {
    let mut desk = Desk::new("home-start").await;
    let start = UiCommand::CreateProject {
        prompt: "make me a trailer for the bell tower".to_string(),
        aspect_label: "16:9 Wide".to_string(),
        fps: 30,
        starter: None,
        attachments: Vec::new(),
    };
    desk.run(start).await;
    let status = desk.service.call(
        ToolVerb::Status,
        json!({}),
        CallerContext::for_channel("mcp"),
    );
    let next = status.await.expect("an answer").next.unwrap_or_default();
    assert!(next.contains(r#""action":"ask","questions""#), "{next}");
}

/// "/swarm" is for the agent: the video's name and what was asked for do not hold it.
#[tokio::test]
async fn swarm_from_home_is_one_message_and_names_nothing() {
    let mut desk = Desk::new("home-swarm").await;
    let start = UiCommand::CreateProject {
        prompt: "/swarm make me a trailer for the bell tower".to_string(),
        aspect_label: "16:9 Wide".to_string(),
        fps: 30,
        starter: None,
        attachments: Vec::new(),
    };
    desk.run(start).await;
    let service = &desk.service;
    let made = service.current_project().read().expect("the new video");
    let saved = service.store().get_project_readonly(&made).await.unwrap();
    let name = saved.expect("saved").document.name.clone();
    assert!(!name.to_lowercase().contains("swarm"), "{name}");
    let thread = service.chat().thread_for_project(service, &made).await;
    let said = thread.expect("read").expect("a chat").messages;
    assert_eq!(said.len(), 1);
    assert_eq!(said[0].text, "/swarm make me a trailer for the bell tower");
    let state = service.agent_state().read(&made).await.unwrap();
    let brief = json!(state.brief).to_string();
    assert!(
        brief.contains("bell tower") && !brief.contains("swarm"),
        "{brief}"
    );
}

/// The helper that has the shot gets the message, and the chat keeps the words. Once it is done the
/// note waits like any other.
#[tokio::test]
async fn a_message_for_a_helper_goes_past_the_agent_that_leads() {
    use cecil_agent::helpers::{HelperNews, HelperState};
    let mut desk = Desk::new("helper-message").await;
    let service = desk.service.clone();
    let chat = service.chat();
    let thread = chat
        .create_thread(&service, ProviderKind::ClaudeCode, Some(&desk.project))
        .await
        .expect("a thread");
    let id = || "h1".to_string();
    let job = "Making the lamp warmer".to_string();
    service.hear_helper(
        &thread.id,
        &HelperNews::Started {
            id: id(),
            job,
            by: None,
        },
    );
    let calls = HelperNews::Calls {
        call: "call-1".to_string(),
        helper: Some(id()),
    };
    service.hear_helper(&thread.id, &calls);
    let caller = cecil_agent::CallerContext {
        session_id: Some("lead".to_string()),
        call_id: Some("call-1".to_string()),
        ..cecil_agent::CallerContext::for_channel("mcp")
    };
    let look = json!({ "action": "list", "project": desk.project });
    let called = service.call(ToolVerb::Notes, look, caller).await;
    called.expect("its first call");
    let mut live = service.crew().snapshot().live.into_iter();
    let helper = live.find(|agent| agent.role.is_some()).expect("the helper");
    let tell = || {
        UiCommand::TellHelper(HelperMessage {
            agent: helper.agent_id.clone(),
            text: "Make the lamp blue".to_string(),
            frame_time: Some(0.5),
            range: None,
            spot: Some((160, 90)),
        })
    };

    let told = desk.run(tell()).await;
    assert_eq!(error_of(&told), None);
    let read = |thread: &str| chat.load_thread(thread).expect("read").expect("a thread");
    let said = read(&thread.id)
        .messages
        .last()
        .expect("the words")
        .text
        .clone();
    assert!(said.ends_with("Make the lamp blue"), "{said}");
    let state = service.agent_state().read(&desk.project).await.unwrap();
    let words: Vec<String> = (state.inbox.iter())
        .map(|line| event_words(line, "text"))
        .collect();
    let first = "N1: Make the lamp blue (at 0.5 s) (pinned at 160,90 on the frame). The person";
    assert!(words[0].starts_with(first), "{words:?}");
    assert!(words[1].contains("told your helper"), "{words:?}");
    let waits = service.notes_on_the_way(&state);
    assert_eq!(
        waits.get(&helper.agent_id).map(String::as_str),
        Some("Make the lamp blue")
    );

    let state = HelperState::Done;
    service.hear_helper(&thread.id, &HelperNews::Ended { id: id(), state });
    desk.run(tell()).await;
    let state = service.agent_state().read(&desk.project).await.unwrap();
    let last = state.inbox.last().expect("the note");
    assert!(last["to"].is_null(), "{last}");
}

/// An agent outside the app works on the video: the message waits for it, and no second one starts.
/// Once nobody works there any more, the message goes to the app's own agent.
#[tokio::test]
async fn a_message_goes_to_the_agent_that_works_outside_the_app() {
    let mut desk = Desk::new("outside").await;
    let (service, project) = (desk.service.clone(), desk.project.clone());
    let send = |text: &str| UiCommand::SendChat {
        text: text.to_string(),
        frame_time: None,
    };
    let waiting = async || {
        let state = service.agent_state().read(&project).await.expect("state");
        let waits = |line: &&Value| line[outside::WAITS] == true;
        state.inbox.iter().filter(waits).count()
    };
    desk.run(send("Nobody is here")).await;
    assert_eq!(waiting().await, 0);

    let caller = cecil_agent::CallerContext {
        session_id: Some("other".to_string()),
        client: Some("some-editor".to_string()),
        ..cecil_agent::CallerContext::for_channel("mcp")
    };
    let look = json!({ "action": "list", "project": project });
    let called = service.call(ToolVerb::Notes, look.clone(), caller.clone());
    called.await.expect("its call");
    let told = desk.run(send("Louder")).await;
    assert_eq!(error_of(&told), None);
    assert_eq!(waiting().await, 1);
    let rt = tokio::runtime::Handle::current();
    let answer =
        async || outside::answer_now(&service, &rt, &project, &desk.queue, &desk.notify).await;
    assert_eq!(answer().await, Ok(false), "it still works");
    // Its next call brings the message, so nothing waits.
    let heard = service.call(ToolVerb::Notes, look, caller).await;
    assert!(heard.expect("its call").text.contains("Louder"));
    assert_eq!(answer().await, Ok(true));

    // This one was never read, and nobody works on that video.
    let new =
        json!({ "action": "new", "name": "Quiet", "width": 320, "height": 180, "duration": 1.0 });
    let made = ask_engine(&service, ToolVerb::Project, new, None).await;
    made.expect("a video");
    let quiet = service.current_project().read().expect("the new video");
    let chat = service.chat();
    let thread = chat.create_thread(&service, ProviderKind::ClaudeCode, Some(&quiet));
    thread.await.expect("a chat");
    let put = service.agent_state().update(&quiet, |state| {
        let mut line = json!({ "id": "M1", "text": "Softer" });
        line[outside::WAITS] = json!(true);
        state.inbox.push(line);
    });
    put.await.expect("saved");
    let done = outside::answer_now(&service, &rt, &quiet, &desk.queue, &desk.notify).await;
    assert_eq!(done, Ok(true));
    let state = service.agent_state().read(&quiet).await.expect("state");
    assert!(state.inbox.is_empty(), "the app's agent has it");
}
