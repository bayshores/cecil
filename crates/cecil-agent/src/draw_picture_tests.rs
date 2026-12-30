use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use cecil_store::{ApprovalAnswer, ApprovedRunReply};
use serde_json::{Value, json};

use super::draw_with;
use crate::AgentService;
use crate::test_support::{TempWorkspace, create_sample_project};
use crate::types::{AgentError, CallerContext, ToolResponse};

/// A stand-in for Codex that notes what it was sent, then does `then`.
fn codex(home: &Path, then: &str) -> HashMap<String, String> {
    let saved = home.join("generated_images").join("thread-1");
    let script = format!(
        "#!/bin/sh\necho \"$@\" >> '{home}/args'\ncat >> '{home}/words'\n\
         echo '{{\"type\":\"thread.started\",\"thread_id\":\"thread-1\"}}'\n\
         draw() {{ mkdir -p '{saved}'; cp '{home}/drawn.png' '{saved}/made.png'; }}\n{then}\n",
        home = home.display(),
        saved = saved.display()
    );
    std::fs::create_dir_all(home).expect("home");
    let program = home.join("codex");
    std::fs::write(&program, script).expect("program");
    std::fs::set_permissions(&program, PermissionsExt::from_mode(0o755)).expect("may run");
    image::RgbImage::from_pixel(64, 36, image::Rgb([20, 90, 60]))
        .save(home.join("drawn.png"))
        .expect("picture");
    HashMap::from([
        ("CECIL_CODEX".into(), program.display().to_string()),
        ("CODEX_HOME".into(), home.display().to_string()),
        ("PATH".into(), "/usr/bin:/bin".into()),
    ])
}

async fn ask(
    svc: &AgentService,
    env: &HashMap<String, String>,
    name: &str,
    options: Value,
) -> Result<ToolResponse, AgentError> {
    let input = json!({ "action": "draw", "name": name, "options": options });
    let person = CallerContext::for_channel("test");
    draw_with(svc, &input, &person, env.clone()).await
}

#[tokio::test]
async fn a_drawing_joins_the_project_and_the_next_one_can_change_it() {
    let space = TempWorkspace::new("draw");
    let svc = space.service();
    let project = create_sample_project(&svc, "Night ride").await;
    let home = space.dir.join("codex-home");
    let env = codex(&home, "draw; echo done");

    let first = ask(&svc, &env, "rider", json!({ "words": "a rider at night" })).await;
    let first = first.expect("drawn");
    assert_eq!(first.data["name"], "rider try 1", "{}", first.text);
    assert!(first.data["images"].is_array(), "the agent sees it");
    let left: Vec<_> = home.join("generated_images").read_dir().unwrap().collect();
    assert!(left.is_empty(), "nothing is left behind in Codex's folder");

    let change = json!({ "words": "a rounder helmet", "from": "rider try 1" });
    let second = ask(&svc, &env, "rider", change).await.expect("changed");
    assert_eq!(second.data["try"], 2);
    let words = std::fs::read_to_string(home.join("words")).unwrap();
    assert!(
        words.contains("Change only this:\na rounder helmet"),
        "{words}"
    );
    let args = std::fs::read_to_string(home.join("args")).unwrap();
    assert!(args.lines().last().unwrap().contains(" -i "), "{args}");
    assert!(args.contains("--disable shell_tool"), "{args}");
    let records = svc.media().read_all_records().expect("records");
    let kept = records
        .iter()
        .filter(|r| r.project_id.as_deref() == Some(&project));
    assert_eq!(kept.count(), 2);
}

#[tokio::test]
async fn the_steps_of_a_movement_are_one_work_that_plays() {
    let space = TempWorkspace::new("draw-steps");
    let svc = space.service();
    let project = create_sample_project(&svc, "Night ride").await;
    let env = codex(&space.dir.join("codex-home"), "draw; echo done");
    let works = async || {
        let state = svc.agent_state().read(&project).await.expect("state");
        let records = svc.media().read_all_records().expect("records");
        crate::making::works(svc.media(), &records, &state, &project)
    };
    // The second step first, then the first one, drawn twice.
    for (step, words) in [(2, "leans"), (1, "sits"), (1, "sits lower")] {
        let options = json!({ "words": words, "step": step });
        ask(&svc, &env, "lean", options).await.expect("drawn");
    }
    let lean = works().await.remove(0);
    let names: Vec<_> = lean.tries.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["lean step 1 try 2", "lean step 2 try 1"]);
    assert!(lean.plays.is_some());

    let change = Some("A visor. Everything else stays.");
    let listed = crate::making::under_way(&svc, &project, "Rider", None, change);
    let now = works().await;
    let rider = now.iter().find(|w| w.name == "Rider").expect("under way");
    assert_eq!(rider.under_way[0].change.as_deref(), Some("A visor"));
    assert_eq!((rider.under_way.len(), rider.tries.len()), (1, 0));
    drop(listed);
    assert_eq!(works().await.len(), 1, "an ended drawing is off the list");
}

#[tokio::test]
async fn codex_saying_no_is_an_error_with_its_words() {
    let space = TempWorkspace::new("draw-no");
    let svc = space.service();
    create_sample_project(&svc, "Night ride").await;
    let said = r#"echo '{"type":"item.completed","item":{"type":"agent_message","text":"I cannot draw that person."}}'"#;
    let env = codex(&space.dir.join("codex-home"), said);
    let no = ask(&svc, &env, "rider", json!({ "words": "a rider" })).await;
    let no = no.expect_err("no picture").to_string();
    assert!(no.contains("I cannot draw that person."), "{no}");
    // Without Codex the answer says how to get it.
    let none = HashMap::from([("CECIL_CODEX".to_string(), "none".to_string())]);
    let no = ask(&svc, &none, "rider", json!({ "words": "a rider" })).await;
    let no = no.expect_err("no Codex").to_string();
    assert!(no.contains("codex login"), "{no}");
}

#[tokio::test]
async fn nothing_is_sent_before_the_person_allows_it_and_one_yes_is_enough() {
    let space = TempWorkspace::new("draw-ask");
    let svc = space.service();
    let project = create_sample_project(&svc, "Night ride").await;
    let home = space.dir.join("codex-home");
    let env = codex(&home, "draw");
    let agent = CallerContext::for_channel("mcp");
    let call = |name: &str| json!({ "action": "draw", "project": project, "name": name, "options": { "words": "a rider" } });
    let mut asked = Vec::new();
    for name in ["rider", "hall"] {
        let waits = draw_with(&svc, &call(name), &agent, env.clone()).await;
        let waits = waits.expect("an answer");
        assert_eq!(waits.data["status"], "awaiting_approval", "{}", waits.text);
        asked.push(waits.data["id"].as_str().unwrap().to_string());
    }
    assert_eq!(asked[0], asked[1], "two drawings are one question");
    assert!(!home.join("words").exists(), "nothing was sent");

    let yes = ApprovalAnswer {
        decision: "allow".to_string(),
        always: false,
        note: String::new(),
        via: "dashboard".to_string(),
        words: String::new(),
    };
    // Not the stored call: it would look for the Codex of this computer.
    let run = |_| async { ApprovedRunReply::default() };
    let answered = svc
        .dashboard_state()
        .answer_approval(&asked[0], yes, run)
        .await;
    answered.expect("allowed");
    for name in ["rider", "hall"] {
        let drawn = draw_with(&svc, &call(name), &agent, env.clone()).await;
        let drawn = drawn.expect("drawn");
        assert_eq!(drawn.data["width"], 64, "{}", drawn.text);
    }
}

#[tokio::test]
async fn stop_ends_a_drawing_and_what_codex_started() {
    let space = TempWorkspace::new("draw-stop");
    let svc = space.service();
    let project = create_sample_project(&svc, "Night ride").await;
    let home = space.dir.join("codex-home");
    let env = codex(
        &home,
        &format!("sleep 60 & echo $! > '{}/child'; wait", home.display()),
    );
    let drawing = {
        let svc = svc.clone();
        tokio::spawn(async move { ask(&svc, &env, "rider", json!({ "words": "a rider" })).await })
    };
    let child = home.join("child");
    let pid = loop {
        let said = std::fs::read_to_string(&child).unwrap_or_default();
        if let Ok(pid) = said.trim().parse::<u64>() {
            break pid;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    super::stop(&project);
    let ended = drawing.await.expect("joined").expect_err("stopped");
    assert!(ended.to_string().contains("stopped the drawing"), "{ended}");
    for _ in 0..100 {
        if !crate::render_jobs::is_alive(pid) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the program Codex started still runs");
}

#[tokio::test]
async fn a_picture_of_another_video_is_never_sent() {
    let space = TempWorkspace::new("draw-other");
    let svc = space.service();
    create_sample_project(&svc, "Private").await;
    let env = codex(&space.dir.join("codex-home"), "draw");
    let drawn = ask(&svc, &env, "face", json!({ "words": "a face" })).await;
    let src = drawn.expect("drawn").data["src"].clone();
    create_sample_project(&svc, "Night ride").await;
    let no = ask(
        &svc,
        &env,
        "rider",
        json!({ "words": "a rider", "like": [src] }),
    )
    .await;
    let no = no.expect_err("another video's").to_string();
    assert!(no.contains("no picture"), "{no}");
}
