use std::os::unix::fs::PermissionsExt;

use super::*;
use crate::provider_models::ProviderModel;
use crate::test_support::{TempWorkspace, create_sample_project};

fn models() -> ModelCache {
    let model = |id: &str, name: &str, hears: bool| ProviderModel {
        id: id.into(),
        name: name.into(),
        efforts: Vec::new(),
        variants: Vec::new(),
        watches_video: hears,
    };
    let entry = ModelListEntry {
        key: BinaryKey::of(&std::env::current_exe().unwrap()).unwrap(),
        fetched_at: 0,
        models: vec![
            model("gemini-neon", "Gemini Neon", true),
            model("gemini-helium", "Gemini Helium", true),
            model("other-1", "Other 1", false),
        ],
        default_efforts: Vec::new(),
        version: 0,
    };
    let mut cache = ModelCache::default();
    cache.entries.insert("agy".to_string(), entry);
    cache
}

#[test]
fn the_person_picks_who_listens_and_only_models_that_hear_are_offered() {
    let cache = models();
    let offers = |models: &[(&str, &str, bool)]| -> Vec<String> {
        let offered = hearing_models(models.iter().copied());
        offered.into_iter().map(|(id, _)| id).collect()
    };
    let new = ("gemini-9", "Gemini 9", true);
    let known = [
        new,
        ("a-neon", "Neon", true),
        ("b-helium", "Helium", true),
        ("c", "C", false),
    ];
    assert_eq!(offers(&known), ["b-helium", "a-neon"]);
    assert_eq!(
        offers(&[new, ("pro-orchestrator-neon", "O", true)]),
        ["gemini-9"]
    );
    let on_mac = |apps: &[&'static str]| -> BTreeMap<&'static str, PathBuf> {
        (apps.iter())
            .map(|app| (*app, PathBuf::from("/bin").join(app)))
            .collect()
    };
    let agy = on_mac(&["agy"]);
    let who = |setting: &str| pick(setting, None, &cache, &agy).map(|ear| ear.name);
    assert_eq!(
        who("").unwrap(),
        "Gemini Helium",
        "the fast one, unless picked"
    );
    assert_eq!(who("gemini-neon").unwrap(), "Gemini Neon");
    // Codex watches too: when it is picked, when it leads, and when it is the only one here.
    let mut both = cache.clone();
    let mut entry = cache.entries["agy"].clone();
    entry.models.retain(|model| !model.watches_video);
    entry.models.push(ProviderModel {
        id: "gpt-6.3-astra".into(),
        watches_video: true,
        ..entry.models[0].clone()
    });
    both.entries.insert("codex".into(), entry);
    let who = |setting: &str, own, apps: &[&'static str]| {
        let ear = pick(setting, own, &both, &on_mac(apps)).unwrap();
        (ear.app, ear.name)
    };
    let codex = (ProviderKind::Codex, "Codex".to_string());
    let all = ["agy", "codex"];
    assert_eq!(who("", None, &all).0, ProviderKind::Agy);
    assert_eq!(who("gpt-6.3-astra", None, &all), codex);
    assert_eq!(who("gemini-neon", Some(ProviderKind::Codex), &all), codex);
    // What the person picked is gone: nothing goes to another company unasked.
    let gone = pick("gemini-neon", None, &both, &on_mac(&["codex"]));
    assert_eq!(gone, Err(GONE));
    assert_eq!(who("", None, &["codex"]), codex);
    // Nobody holds for an agent that cannot watch, and one that can still watches by itself.
    assert!(pick(NOBODY, None, &both, &on_mac(&all)).is_err());
    assert_eq!(who(NOBODY, Some(ProviderKind::Codex), &all), codex);
    let unknown = pick("", None, &ModelCache::default(), &agy);
    assert_eq!(unknown, Err(NO_MODEL), "never a model that may not hear");
}

#[test]
fn a_sound_is_a_wav_file_of_half_the_rate() {
    let file = wav(&[0.5; 48_000], 48_000.0);
    assert_eq!(&file[..4], b"RIFF");
    assert_eq!(u32::from_le_bytes(file[24..28].try_into().unwrap()), 24_000);
    assert_eq!(file.len(), 44 + 48_000);
}

/// A stand-in for `agy acp` that answers a prompt with these lines.
fn stub(ws: &TempWorkspace, updates: &str) -> Ear {
    let program = ws.dir.join("agy");
    let script = format!(
        r#"#!/bin/sh
while read -r line; do
  case "$line" in
    *'"initialize"'*) echo '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1}}}}';;
    *'"session/new"'*) echo "$line" > "$0.opened"; echo "$CECIL_DATA_DIR" > "$0.folder"; echo '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s1"}}}}';;
    *'"session/prompt"'*) echo "$line" > "$0.asked"
{updates}
      echo '{{"jsonrpc":"2.0","id":3,"result":{{"stopReason":"end_turn"}}}}';;
  esac
done
"#
    );
    std::fs::create_dir_all(&ws.dir).unwrap();
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    Ear {
        app: ProviderKind::Agy,
        name: "Gemini Helium".into(),
        model: None,
        effort: None,
        program,
    }
}

fn update(update: Value) -> String {
    let line =
        json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "update": update } });
    format!("      echo '{line}'")
}

#[tokio::test]
async fn the_ear_gets_the_sound_and_the_question_and_no_tool() {
    let ws = TempWorkspace::new("listener");
    let env = BTreeMap::from([("PATH".to_string(), "/usr/bin:/bin".to_string())]);
    let says = json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "2 s: a bell" } });
    let ear = stub(&ws, &update(says));
    let mut opened = String::new();
    let given = Given {
        picture: Some(vec![4, 5]),
        sheets: Vec::new(),
        sound: Some(vec![1, 2, 3]),
    };
    let heard = listen(&ear, &env, given, "What rings?", |event| {
        if let ChatStreamEvent::Session { id } = event {
            opened.clone_from(id)
        }
    })
    .await;
    assert_eq!(heard.unwrap(), "2 s: a bell");
    assert_eq!(opened, "s1", "its tokens are counted");
    let line = |name: &str| -> Value {
        let text = std::fs::read_to_string(ws.dir.join(name)).unwrap();
        serde_json::from_str(&text).unwrap()
    };
    assert_eq!(line("agy.opened")["params"]["mcpServers"], json!([]));
    let folder = std::fs::read_to_string(ws.dir.join("agy.folder")).unwrap();
    assert!(
        folder.contains("cecil-listen-"),
        "never a folder with videos: {folder}"
    );
    let parts = line("agy.asked")["params"]["prompt"].clone();
    assert_eq!(parts[0]["resource"]["mimeType"], "video/mp4");
    assert_eq!(parts[1]["mimeType"], "audio/wav");
    assert_eq!(parts[2]["text"], "What rings?", "no rules of the chat");

    let reaches =
        json!({ "sessionUpdate": "tool_call", "name": "read_file", "status": "in_progress" });
    let ear = stub(&ws, &update(reaches));
    let ended = listen(&ear, &env, Given::default(), "What rings?", |_| {}).await;
    assert!(ended.unwrap_err().contains("wanted to use a tool"));
}

#[tokio::test]
async fn without_an_ear_the_agent_gets_what_cecil_measured_and_reads_that_nobody_listened() {
    let ws = TempWorkspace::new("listener-none");
    let svc = ws.service();
    let project = create_sample_project(&svc, "Quiet").await;
    // A cecil in a test reaches nothing outside.
    let look = |mode: &str, ask: &str| {
        let input = json!({ "project": project, "mode": mode, "ask": ask });
        svc.call(ToolVerb::Look, input, CallerContext::for_channel("mcp"))
    };
    let answer = look("audio", "Is there a bell?").await.unwrap().text;
    assert!(answer.contains("nothing sounds here") && answer.contains("Nobody listened"));
    let answer = look("video", "What moves?").await.unwrap().text;
    assert!(answer.starts_with("Nobody watched"), "{answer}");
    assert!(look("video", &"a".repeat(500)).await.is_err());
}

#[test]
fn who_asked_says_the_short_answer_of_the_model() {
    let said = |text: &str| in_short(&json!({ "heard": { "text": text } }));
    let short = said("\n The title comes first.\n- 4.80 to 5.40 s: The title.");
    assert_eq!(short.as_deref(), Some("The title comes first."));
    assert_eq!(said(" \n"), None);
    assert_eq!(in_short(&json!({ "heard": null })), None);
}

#[tokio::test]
async fn a_watcher_gets_a_file_with_one_still_for_each_second_of_it() {
    let ws = TempWorkspace::new("watcher");
    let svc = ws.service();
    let project = create_sample_project(&svc, "Seen").await;
    let entry = svc.store().get_project_readonly(&project).await.unwrap();
    let doc = &entry.unwrap().document;
    let made = crate::watcher::stills(&svc, doc, &doc.scenes[0], (0.0, 0.5), Shape::Film).await;
    let made = made.unwrap();
    let file = ws.dir.join("stills.mp4");
    std::fs::write(&file, made.film.unwrap()).unwrap();
    let probed = cecil_render_gpu::ffmpeg_pipe::probe_media(&Default::default(), &file).unwrap();
    assert_eq!(made.a_second, 12.0);
    let seconds = probed.duration_secs.unwrap();
    assert!(
        (seconds - 6.0).abs() < 0.1,
        "half a second is six stills: {seconds}"
    );
}

#[tokio::test]
async fn codex_gets_sheets_of_stills_with_the_sound_and_no_tool() {
    let ws = TempWorkspace::new("watcher-codex");
    let svc = ws.service();
    let project = create_sample_project(&svc, "Seen").await;
    let entry = svc.store().get_project_readonly(&project).await.unwrap();
    let doc = &entry.unwrap().document;
    let made = crate::watcher::stills(&svc, doc, &doc.scenes[0], (0.0, 1.5), Shape::Sheets).await;
    let made = made.unwrap();
    assert!(made.film.is_none());
    assert_eq!(
        made.sheets.len(),
        2,
        "18 stills are a full sheet and a half"
    );

    let program = ws.dir.join("codex");
    let stub = |item: &str| {
        let script = format!(
            r#"#!/bin/sh
while read -r line; do
  case "$line" in
    *'"thread/start"'*) echo "$line" > "$0.opened"; echo '{{"id":2,"result":{{"thread":{{"id":"t1"}}}}}}';;
    *'"turn/start"'*) echo "$line" > "$0.asked"
      echo '{{"method":"item/started","params":{{"item":{{"type":"{item}"}}}}}}'
      echo '{{"method":"item/completed","params":{{"item":{{"type":"agentMessage","text":"A ball falls."}}}}}}'
      echo '{{"method":"turn/completed","params":{{"turn":{{"status":"completed"}}}}}}';;
  esac
done
"#
        );
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        Ear {
            app: ProviderKind::Codex,
            name: "Codex".into(),
            model: Some("gpt-6.3-astra".into()),
            effort: None,
            program: program.clone(),
        }
    };
    let env = BTreeMap::from([("PATH".to_string(), "/usr/bin:/bin".to_string())]);
    let given = || Given {
        picture: None,
        sheets: made.sheets.clone(),
        sound: Some(vec![1, 2, 3]),
    };
    let heard = listen(&stub("reasoning"), &env, given(), "What falls?", |_| {}).await;
    assert_eq!(heard.unwrap(), "A ball falls.");
    let line = |name: &str| -> Value {
        let text = std::fs::read_to_string(ws.dir.join(name)).unwrap();
        serde_json::from_str(&text).unwrap()
    };
    assert_eq!(line("codex.opened")["params"]["sandbox"], "read-only");
    let parts = line("codex.asked")["params"]["input"].clone();
    let kinds: Vec<&str> = (parts.as_array().unwrap().iter())
        .filter_map(|part| part["type"].as_str())
        .collect();
    assert_eq!(kinds, ["localImage", "localImage", "localAudio", "text"]);
    assert_eq!(parts[3]["text"], "What falls?");

    let ended = listen(&stub("mcpToolCall"), &env, given(), "What falls?", |_| {}).await;
    assert!(ended.unwrap_err().contains("wanted to use a tool"));
}
