//! Tests of `note` through whole agent calls.

use serde_json::json;

use crate::test_support::{TempWorkspace, create_sample_project};
use crate::{CallerContext, ToolVerb};

#[tokio::test]
async fn a_note_goes_working_fixed_and_back_and_always_holds_for_later_edits() {
    let ws = TempWorkspace::new("note-life");
    let svc = ws.service();
    let you = CallerContext::for_channel("desktop");
    let agent = CallerContext::for_channel("mcp");
    let pid = create_sample_project(&svc, "Note Life").await;
    let notes = |input: serde_json::Value, caller: CallerContext| {
        let svc = &svc;
        let mut input = input;
        input["project"] = json!(pid);
        async move { svc.call(ToolVerb::Notes, input, caller).await }
    };
    let note_of = |state: &cecil_store::AgentState| state.notes[0].clone();
    notes(
        json!({ "action": "add", "text": "Bigger logo", "time": 1.0 }),
        you.clone(),
    )
    .await
    .expect("add");
    svc.agent_state()
        .update(&pid, |s| {
            s.inbox.push(json!({ "text": "N1", "noteId": "N1" }))
        })
        .await
        .expect("inbox");
    // The agent's next call reads the note: working.
    notes(json!({ "action": "list" }), agent.clone())
        .await
        .expect("list");
    let state = svc.agent_state().read(&pid).await.expect("state");
    assert_eq!(note_of(&state)["status"], "seen");
    // Its reply says fixed; Not yet sends it back with an inbox line the person's call keeps.
    notes(
        json!({ "action": "reply", "id": "N1", "text": "Done" }),
        agent.clone(),
    )
    .await
    .expect("reply");
    let state = svc.agent_state().read(&pid).await.expect("state");
    assert_eq!(note_of(&state)["status"], "addressed");
    // A note about a pointed range keeps [start, end] and starts at its time.
    let ranged = notes(
        json!({ "action": "add", "text": "Too slow here", "range": [2.1, 3.4] }),
        you.clone(),
    )
    .await
    .expect("range note");
    assert_eq!(ranged.data["note"]["range"], json!([2.1, 3.4]));
    assert_eq!(ranged.data["note"]["time"], json!(2.1));
    assert!(ranged.text.contains("@2.1-3.4"), "{}", ranged.text);
    let backwards = notes(
        json!({ "action": "add", "text": "x", "range": [3.0, 1.0] }),
        you.clone(),
    )
    .await;
    assert!(backwards.is_err());
    // A note pinned on the frame keeps its spot, and the agent reads where it points.
    let pinned = notes(
        json!({ "action": "add", "text": "Logo too big", "time": 1.0,
                "area": { "x": 640, "y": 360, "width": 1, "height": 1 } }),
        you.clone(),
    )
    .await
    .expect("pinned note");
    assert_eq!(pinned.data["note"]["point"], json!({ "x": 640, "y": 360 }));
    assert!(pinned.text.contains("area 640,360 1×1"), "{}", pinned.text);
    let listed = notes(json!({ "action": "list" }), agent.clone())
        .await
        .expect("list pinned");
    assert!(listed.text.contains("area 640,360 1×1"), "{}", listed.text);
    let bad_area = notes(
        json!({ "action": "add", "text": "x", "area": { "x": 1, "y": 1, "width": 0, "height": 1 } }),
        you.clone(),
    )
    .await;
    assert!(bad_area.is_err());
    notes(json!({ "action": "reopen", "id": "N1" }), you.clone())
        .await
        .expect("reopen");
    let state = svc.agent_state().read(&pid).await.expect("state");
    assert_eq!(note_of(&state)["status"], "open");
    assert!(state.inbox.iter().any(|i| i["text"] == "N1 not fixed yet"));
    // Always is the person's switch; Looks good closes the note and ends always.
    let refused = notes(
        json!({ "action": "always", "id": "N1", "on": true }),
        agent.clone(),
    )
    .await;
    assert!(refused.is_err());
    notes(
        json!({ "action": "always", "id": "N1", "on": true }),
        you.clone(),
    )
    .await
    .expect("always");
    let state = svc.agent_state().read(&pid).await.expect("state");
    assert_eq!(note_of(&state)["always"], true);
    notes(json!({ "action": "resolve", "id": "N1" }), you.clone())
        .await
        .expect("resolve");
    let state = svc.agent_state().read(&pid).await.expect("state");
    assert_eq!(note_of(&state)["status"], "resolved");
    assert_eq!(note_of(&state)["always"], false);
}

#[tokio::test]
async fn a_note_for_one_agent_reaches_only_that_agent() {
    let ws = TempWorkspace::new("note-for-one");
    let svc = ws.service();
    let pid = create_sample_project(&svc, "Note For One").await;
    let agent = |session: &str| CallerContext {
        session_id: Some(session.to_string()),
        ..CallerContext::for_channel("mcp")
    };
    let call = |input: serde_json::Value, caller: CallerContext| {
        let svc = &svc;
        let mut input = input;
        input["project"] = json!(pid);
        async move { svc.call(ToolVerb::Notes, input, caller).await }
    };
    let list = json!({ "action": "list" });
    let you = CallerContext::for_channel("desktop");
    let add = json!({ "action": "add", "text": "Make the lamp blue", "to": "team-light" });
    // Only the person says who a note is for.
    assert!(call(add.clone(), agent("team-sound")).await.is_err());
    call(add.clone(), you.clone()).await.expect("add");
    let other = call(list.clone(), agent("team-sound")).await.unwrap();
    assert!(!other.text.contains("lamp"), "{}", other.text);
    let state = svc.agent_state().read(&pid).await.unwrap();
    assert_eq!(state.notes[0]["status"], "open", "nobody read it yet");
    // Clearing the inbox leaves the lines of others.
    call(json!({ "action": "ack" }), agent("team-sound"))
        .await
        .unwrap();
    let light = call(list.clone(), agent("team-light")).await.unwrap();
    assert!(
        light.text.contains("[inbox] N1: Make the lamp blue"),
        "{}",
        light.text
    );
    let state = svc.agent_state().read(&pid).await.unwrap();
    assert_eq!(state.notes[0]["status"], "seen");
    let again = call(list.clone(), agent("team-light")).await.unwrap();
    assert!(!again.text.contains("[inbox]"), "{}", again.text);
    // An agent that ended before it read a note leaves it to whoever calls next.
    call(add, you).await.expect("add again");
    svc.free_notes_for(&pid, "team-light").await.unwrap();
    let next = call(list, agent("team-sound")).await.unwrap();
    assert!(next.text.contains("[inbox] N2: "), "{}", next.text);
}
