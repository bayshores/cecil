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
    cache.entries.insert(APP.as_str().to_string(), entry);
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
    let agy = || PathBuf::from("/bin/agy");
    let who = |setting: &str| pick(setting, &cache, agy()).map(|ear| ear.name);
    assert_eq!(
        who("").unwrap(),
        "Gemini Helium",
        "the fast one, unless picked"
    );
    assert_eq!(who("gemini-neon").unwrap(), "Gemini Neon");
    let unknown = pick("", &ModelCache::default(), agy());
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

#[tokio::test]
async fn a_watcher_gets_a_file_with_one_still_for_each_second_of_it() {
    let ws = TempWorkspace::new("watcher");
    let svc = ws.service();
    let project = create_sample_project(&svc, "Seen").await;
    let entry = svc.store().get_project_readonly(&project).await.unwrap();
    let doc = &entry.unwrap().document;
    let made = crate::watcher::stills(&svc, doc, &doc.scenes[0], (0.0, 0.5)).await;
    let made = made.unwrap();
    let file = ws.dir.join("stills.mp4");
    std::fs::write(&file, &made.file).unwrap();
    let probed = cecil_render_gpu::ffmpeg_pipe::probe_media(&Default::default(), &file).unwrap();
    assert_eq!(made.a_second, 12.0);
    let seconds = probed.duration_secs.unwrap();
    assert!(
        (seconds - 6.0).abs() < 0.1,
        "half a second is six stills: {seconds}"
    );
}
