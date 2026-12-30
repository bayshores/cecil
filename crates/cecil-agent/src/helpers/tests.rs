use serde_json::json;

use super::*;
use crate::providers::{ChatStreamEvent, parse_claude_stream_line};
use crate::test_support::{TempWorkspace, create_sample_project};
use crate::types::ToolVerb;

/// Lines as Claude Code 2.1 writes them: two helpers, one is stopped, the other hands back.
fn saved_lines() -> Vec<Value> {
    let call = |id: &str, name: &str, helper: Option<&str>| {
        json!({
            "type": "assistant", "agent_id": helper, "parent_tool_use_id": helper.map(|_| "call-1"),
            "message": { "content": [
                { "type": "text", "text": format!("words of {}", helper.unwrap_or("the agent")) },
                { "type": "tool_use", "id": id, "name": name, "input": {} },
            ]},
        })
    };
    let started = |id: &str, job: &str| {
        json!({ "type": "system", "subtype": "task_started", "task_id": id, "description": job,
            "task_type": "local_agent", "tool_use_id": "call-1" })
    };
    let ended = |id: &str, status: &str| json!({ "type": "system", "subtype": "task_notification", "task_id": id, "status": status });
    vec![
        call("call-1", "Agent", None),
        started("h1", "Making the letters brighter"),
        started("h2", "Pulling the camera back a bit"),
        call("call-2", "mcp__cecil__look", Some("h1")),
        ended("h2", "stopped"),
        json!({ "type": "system", "subtype": "task_progress", "task_id": "h1" }),
        json!({ "type": "system", "subtype": "something_new", "task_id": "h1" }),
        ended("h1", "completed"),
    ]
}

fn news() -> Vec<HelperNews> {
    saved_lines().iter().flat_map(claude_news).collect()
}

#[test]
fn the_stream_says_which_helpers_work_and_whose_a_call_is() {
    let registry = HelperRegistry::default();
    let (now, later) = (news(), news());
    now[..4].iter().for_each(|one| registry.hear("chat", one));
    let states = |registry: &HelperRegistry| -> Vec<(String, HelperState)> {
        let known = registry.inner();
        let all = known.helpers.iter().map(|known| &known.helper);
        all.map(|helper| (helper.job.clone(), helper.state))
            .collect()
    };
    let (letters, camera) = (
        "Making the letters brighter".to_string(),
        "Pulling the camera back a bit".to_string(),
    );
    let working = HelperState::Working;
    let both = [(letters.clone(), working), (camera.clone(), working)];
    assert_eq!(states(&registry), both);
    assert_eq!(registry.caller_of("call-1"), Some(None), "the agent's own");
    let whose = registry.caller_of("call-2").flatten().map(|h| h.job);
    assert_eq!(whose.as_ref(), Some(&letters));
    assert_eq!(registry.caller_of("call-9"), None, "nobody said it yet");
    later[4..].iter().for_each(|one| registry.hear("chat", one));
    let ends = [(letters, HelperState::Done), (camera, HelperState::Stopped)];
    assert_eq!(states(&registry), ends);
    // A run that ends takes the helpers along that still worked.
    registry.hear("chat", &now[1]);
    registry.run_ended("chat");
    assert!(states(&registry).iter().all(|(_, state)| *state != working));
}

#[test]
fn a_helpers_words_never_stand_in_the_chat() {
    let lines = saved_lines();
    let events: Vec<ChatStreamEvent> = (lines.iter())
        .flat_map(|line| parse_claude_stream_line(&line.to_string()))
        .collect();
    let said: Vec<&str> = (events.iter())
        .filter_map(|event| match event {
            ChatStreamEvent::Said { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(said, ["words of the agent"]);
    let tools = |event: &&ChatStreamEvent| matches!(event, ChatStreamEvent::Tool { .. });
    assert_eq!(events.iter().filter(tools).count(), 1);
}

#[tokio::test]
async fn a_helper_calls_as_itself_and_leaves_its_leaders_notes() {
    let ws = TempWorkspace::new("helper-calls");
    let svc = ws.service();
    let pid = create_sample_project(&svc, "Helper Calls").await;
    let news = news();
    news[..3]
        .iter()
        .for_each(|one| svc.helpers().hear("chat", one));
    let caller = |call: &str| CallerContext {
        session_id: Some("lead".into()),
        call_id: Some(call.into()),
        ..CallerContext::for_channel("mcp")
    };
    let list = json!({ "action": "list", "project": pid });
    let add = |text: &str, to: Option<&str>| {
        let note = json!({ "action": "add", "project": pid, "text": text, "to": to });
        svc.call(ToolVerb::Notes, note, CallerContext::for_channel("desktop"))
    };
    add("Make it louder", Some("lead")).await.unwrap();
    add("Make the lamp blue", Some("lead/h1")).await.unwrap();
    // The call comes first, the line that says whose it is a moment later.
    let late = async {
        tokio::time::sleep(Duration::from_millis(20)).await;
        svc.helpers().hear("chat", &news[3]);
    };
    let call = svc.call(ToolVerb::Notes, list.clone(), caller("call-2"));
    let helper = tokio::join!(call, late).0.unwrap().text;
    assert!(
        helper.contains("lamp") && !helper.contains("louder"),
        "{helper}"
    );
    // A call nobody claims is the leader's.
    let lead = svc.call(ToolVerb::Notes, list, caller("call-9")).await;
    let lead = lead.unwrap().text;
    assert!(lead.contains("louder") && !lead.contains("lamp"), "{lead}");
    let jobs = || -> Vec<String> {
        let live = svc.crew().snapshot().live;
        live.into_iter().filter_map(|agent| agent.role).collect()
    };
    let before = svc.crew().snapshot().live.len();
    assert_eq!(jobs(), ["Making the letters brighter"]);
    // Done, it is gone at once. An agent that only thinks stays.
    svc.hear_helper("chat", &news[5]);
    assert!(jobs().is_empty());
    let snap = svc.crew().snapshot();
    assert_eq!((snap.live.len(), snap.left.len()), (before - 1, 1));
    assert!(!snap.left[0].cut_off);
}

#[tokio::test]
async fn a_helper_that_breaks_off_does_not_leave_as_one_that_is_done() {
    let ws = TempWorkspace::new("helper-breaks-off");
    let svc = ws.service();
    let pid = create_sample_project(&svc, "Helper Breaks Off").await;
    let news = news();
    let caller = || CallerContext {
        session_id: Some("lead".into()),
        call_id: Some("call-2".into()),
        ..CallerContext::for_channel("mcp")
    };
    let failed = json!({
        "type": "system", "subtype": "task_notification", "task_id": "h1", "status": "failed"
    });
    // Its app says that it failed, or the whole run ends while it works.
    for run_ends in [false, true] {
        (news[..4].iter()).for_each(|one| svc.hear_helper("chat", one));
        let list = json!({ "action": "list", "project": pid });
        svc.call(ToolVerb::Notes, list, caller()).await.unwrap();
        match run_ends {
            true => svc.helpers_ended("chat"),
            false => (claude_news(&failed).iter()).for_each(|one| svc.hear_helper("chat", one)),
        }
        let left = svc.crew().snapshot().left;
        assert!(left.last().unwrap().cut_off, "run ends: {run_ends}");
    }
}

#[tokio::test]
async fn a_helper_the_person_stopped_makes_no_more_calls_and_its_leader_goes_on() {
    let ws = TempWorkspace::new("helper-stops");
    let svc = ws.service();
    let pid = create_sample_project(&svc, "Helper Stops").await;
    let news = news();
    (news[..4].iter()).for_each(|one| svc.helpers().hear("chat", one));
    let calls = |call: &str| {
        let caller = CallerContext {
            session_id: Some("lead".into()),
            call_id: Some(call.into()),
            ..CallerContext::for_channel("mcp")
        };
        let list = json!({ "action": "list", "project": pid });
        svc.call(ToolVerb::Notes, list, caller)
    };
    calls("call-2").await.unwrap();
    calls("call-1").await.unwrap();
    let live = || svc.crew().snapshot().live;
    let is_helper = |agent: &crate::crew::LivePresence| agent.role.is_some();
    let (helper, leader) = (
        live().into_iter().find(is_helper).unwrap().agent_id,
        live().into_iter().find(|a| !is_helper(a)).unwrap().agent_id,
    );
    let known = svc.helper_at_work(&helper).unwrap();
    assert_eq!(known, ("h1".to_string(), Some(leader.clone())));
    assert!(!svc.stop_helper(&leader), "only a helper is stopped alone");
    assert!(svc.stop_helper(&helper));
    assert!(!svc.stop_helper(&helper), "it is stopped already");
    let snap = svc.crew().snapshot();
    assert!(!snap.live.iter().any(is_helper) && snap.left.is_empty());
    // Refused although no other helper works: it is not taken for its leader.
    svc.hear_helper("chat", &news[4]);
    let refused = calls("call-2").await.unwrap_err();
    assert!(refused.to_string().contains("stopped you"), "{refused}");
    calls("call-1").await.unwrap();
    assert!(!live().iter().any(is_helper));
}

#[test]
fn so_many_helpers_work_beside_the_agent_that_leads() {
    let helpers = [1, 2, 5, 6].map(beside_leader);
    assert_eq!(helpers, [0, 1, 4, 4]);
}

#[test]
fn swarm_asks_the_agent_for_helpers_and_the_words_stay() {
    for said in [
        "/swarm faster cuts",
        "[0:02] /swarm faster cuts",
        "[Selected on timeline: \"Logo\" (layer:l1)]\n/swarm faster cuts",
    ] {
        let told = told_agent(said, 4);
        // Its app takes a message that starts with a slash for a command of its own.
        assert!(told.starts_with("The person wrote /swarm") && told.ends_with(said));
        assert!(told.contains("at most 4 at once"), "{told}");
        assert!(told_agent(said, 0).contains("Do the work alone"));
        assert!(without_swarm(said).ends_with("faster cuts"));
        assert!(!without_swarm(said).contains("swarm"));
    }
    for said in ["faster cuts", "/swarms of bees", "what does /swarm do?"] {
        assert_eq!(told_agent(said, 4), said);
        assert_eq!(without_swarm(said), said);
    }
}

#[tokio::test]
async fn a_note_for_a_helper_reaches_it_or_the_agent_that_leads() {
    let ws = TempWorkspace::new("helper-notes");
    let svc = ws.service();
    let pid = create_sample_project(&svc, "Helper Notes").await;
    let news = news();
    for one in &news[..4] {
        svc.hear_helper("chat", one);
    }
    let list = |call: &str| {
        let caller = CallerContext {
            session_id: Some("lead".into()),
            call_id: Some(call.into()),
            ..CallerContext::for_channel("mcp")
        };
        let input = json!({ "action": "list", "project": pid });
        async { svc.call(ToolVerb::Notes, input, caller).await.unwrap().text }
    };
    // Its first call makes it known; what it said about itself is not in the way.
    list("call-2").await;
    let known = svc.crew().snapshot().live;
    let helper = known.iter().find(|agent| agent.role.is_some()).unwrap();
    let helper = helper.agent_id.clone();
    let tell = |words: &str| svc.tell_helper(&pid, &helper, json!({ "text": words, "time": 1.0 }));
    let waiting = || async {
        let state = svc.agent_state().read(&pid).await.unwrap();
        svc.notes_on_the_way(&state).remove(&helper)
    };

    assert!(tell("Make the lamp blue").await.unwrap().unwrap().ok);
    assert_eq!(waiting().await.as_deref(), Some("Make the lamp blue"));
    // The app that saved it is no agent at work.
    let mut live = svc.crew().snapshot().live;
    live.retain(|agent| agent.name != crate::service::THE_APP);
    assert_eq!(live.len(), known.len());
    let lead = list("call-1").await;
    assert!(lead.contains("told your helper \"Making the letters brighter\": Make the lamp blue"));
    assert!(!lead.contains("[inbox] N1"), "{lead}");
    assert!(waiting().await.is_some(), "the helper has not called yet");
    let own = list("call-2").await;
    let words = "[inbox] N1: Make the lamp blue (at 1 s). The person wrote this to you";
    assert!(own.contains(words), "{own}");
    assert_eq!(waiting().await, None);

    // It ends before it reads the next two: one goes to the leader's next call, one to its next turn.
    tell("Slower").await.unwrap();
    svc.hear_helper("chat", &news[5]);
    let lead = list("call-1").await;
    assert!(
        lead.contains("ended before it read this: N2: Slower"),
        "{lead}"
    );
    assert!(tell("Too late").await.unwrap().is_none(), "nobody reads it");
    svc.hear_helper("chat", &news[1]);
    list("call-2").await;
    tell("Warmer").await.unwrap();
    svc.helpers_ended("chat");
    let seen = svc.unread_of_helpers(&pid).await.unwrap();
    let left = svc.take_unread_of_helpers(&pid).await.unwrap();
    assert_eq!(seen, left);
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].ends_with("N3: Warmer (at 1 s)"), "{left:?}");
    assert!(svc.take_unread_of_helpers(&pid).await.unwrap().is_empty());
}

/// The logs of two Codex helpers in a folder of its own, the first one done.
fn codex_logs(ws: &TempWorkspace, ids: [&str; 2]) -> LogHomes {
    let homes = LogHomes {
        claude: ws.dir.join("claude"),
        codex: ws.dir.join("codex"),
        agy: ws.dir.join("agy"),
    };
    for (id, name, last) in [
        (ids[0], "making_the_letters_brighter", "task_complete"),
        (ids[1], "slowing_the_boat_down", "token_count"),
    ] {
        let begun = i64::from_str_radix(&id.replace('-', "")[..12], 16).unwrap();
        let day = cecil_store::usage::day_of(begun).replace('-', "/");
        let folder = homes.codex.join(day);
        std::fs::create_dir_all(&folder).unwrap();
        let first =
            json!({ "type": "session_meta", "payload": { "agent_path": format!("/root/{name}") } });
        let last = json!({ "type": "event_msg", "payload": { "type": last } });
        let text = format!("{first}\n{last}\n");
        std::fs::write(folder.join(format!("rollout-{id}.jsonl")), text).unwrap();
    }
    homes
}

#[tokio::test]
async fn a_codex_helper_is_known_by_its_own_conversation() {
    let ws = TempWorkspace::new("codex-helpers");
    let (lead, one, two) = (
        "01a2c40c-dba8-78e1-8814-b0a40c39ca70",
        "01a2c40d-1fb3-7740-8c0f-58d1a554f416",
        "01a2c40d-3c31-7210-807c-e86400e5c8e8",
    );
    let logs = codex_logs(&ws, [one, two]);
    let registry = HelperRegistry::default();
    let spawned = |id: &str| {
        json!({ "type": "item.completed", "item": { "type": "collab_tool_call",
            "tool": "spawn_agent", "sender_thread_id": lead, "receiver_thread_ids": [id] } })
    };
    for id in [one, two] {
        let news = codex_news(&spawned(id));
        assert_eq!(news.len(), 1);
        registry.hear("chat", &news[0]);
    }
    // Every conversation has its own cecil, so the sessions say nothing about each other.
    let calls = |thread: &str, session: &str| {
        let log = crate::usage_logs::AgentLog {
            app: UsageApp::Codex,
            by: cecil_store::usage::StartedBy::Cecil,
            session: Some(thread.to_string()),
        };
        let caller = CallerContext {
            session_id: Some(session.into()),
            log: Some(log),
            ..CallerContext::for_channel("mcp")
        };
        registry.as_who_calls(caller, &logs)
    };
    let first = calls(one, "s1").await.unwrap();
    assert_eq!(
        first.agent_name.as_deref(),
        Some("Making the letters brighter")
    );
    let leader = calls(lead, "s0").await.unwrap();
    assert!(leader.leader.is_none() && leader.agent_name.is_none());
    assert_eq!(
        first.leader, leader.session_id,
        "it called before its leader"
    );
    let second = calls(two, "s2").await.unwrap();
    assert_eq!(second.leader, leader.session_id);
    assert_ne!(second.session_id, first.session_id);
    // Codex says that one ended. The logs say which.
    let ended = json!({ "type": "item.completed",
        "item": { "type": "sub_agent_activity", "kind": "completed" } });
    assert_eq!(codex_news(&ended), [HelperNews::SeeLogs { by: None }]);
    let gone = registry.see_logs("chat", None, &logs);
    let done = HelperNews::Ended {
        id: one.into(),
        state: HelperState::Done,
    };
    assert_eq!(gone, [done]);
    registry.hear("chat", &gone[0]);
    assert!(registry.see_logs("chat", None, &logs).is_empty());
    // More work brings it back; Stop refuses its next call.
    calls(one, "s1").await.unwrap();
    assert_eq!(registry.stop(one).as_deref(), Some("chat"));
    let refused = calls(one, "s1").await.unwrap_err();
    assert!(refused.to_string().contains("stopped you"), "{refused}");
    // The next turn of the chat has a new cecil.
    registry.run_ended("chat");
    let later = calls(lead, "s9").await.unwrap();
    assert_eq!(later.session_id.as_deref(), Some("s9"));
}

#[test]
fn every_app_is_told_how_many_helpers_it_may_start() {
    let rules = helper_rules(ProviderKind::Codex, 3);
    assert!(rules.contains("collaboration.spawn_agent") && rules.contains("at most 3 at once"));
    assert!(helper_rules(ProviderKind::Agy, 3).contains("invoke_subagent"));
    assert!(helper_rules(ProviderKind::ClaudeCode, 3).contains("with the Agent tool"));
    assert_eq!(helper_rules(ProviderKind::Codex, 0), "");
}

#[tokio::test]
async fn antigravity_helpers_are_found_in_its_files_and_one_too_many_is_turned_away() {
    let ws = TempWorkspace::new("agy-helpers");
    let logs = codex_logs(&ws, ["01a2c40d-1fb3-7740", "01a2c40d-3c31-7210"]);
    let folder = |id: &str| ws.dir.join("brain").join(id).join(".system_generated");
    let says = |id: &str, last: Value| {
        let logs = folder(id).join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("transcript.jsonl"), format!("{{}}\n{last}\n")).unwrap();
    };
    let works = json!({ "type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [{}] });
    let done = json!({ "type": "PLANNER_RESPONSE", "status": "DONE", "content": "Done." });
    let (lead, one, two, old) = ("aaaaaaaa-1", "bbbbbbbb-1", "bbbbbbbb-2", "bbbbbbbb-0");
    let started = folder(lead).join("subagents");
    std::fs::create_dir_all(&started).unwrap();
    for (id, role, last) in [
        (old, "Last week", &done),
        (one, "Making the letters brighter", &works),
        (two, "Slowing the boat down", &works),
    ] {
        let file = json!({ "conversationId": id, "subagentDescriptor": { "role": role } });
        std::fs::write(started.join(format!("{id}.json")), file.to_string()).unwrap();
        says(id, last.clone());
    }
    let registry = HelperRegistry::default();
    let look = || {
        let news = registry.see_logs("chat", Some(lead), &logs);
        for one in &news {
            registry.hear("chat", one);
            if let HelperNews::Started { id, .. } = one {
                registry.turn_away_above(1, id);
            }
        }
        news.len()
    };
    assert_eq!(look(), 2, "the one of an earlier turn is over");
    assert_eq!(look(), 0);
    let calls = |id: &str| {
        let caller = CallerContext {
            session_id: Some("s0".into()),
            log: Some(crate::usage_logs::AgentLog {
                app: UsageApp::Agy,
                by: cecil_store::usage::StartedBy::Cecil,
                session: Some(id.to_string()),
            }),
            ..CallerContext::for_channel("mcp")
        };
        registry.as_who_calls(caller, &logs)
    };
    let first = calls(one).await.unwrap();
    assert_eq!(
        first.agent_name.as_deref(),
        Some("Making the letters brighter")
    );
    assert_eq!(first.leader.as_deref(), Some("s0"));
    assert_eq!(calls(lead).await.unwrap().session_id.as_deref(), Some("s0"));
    let refused = calls(two).await.unwrap_err();
    assert!(refused.to_string().contains("enough others"), "{refused}");
    says(one, done);
    assert_eq!(look(), 1);
    assert!(registry.job_of(&format!("s0/{one}")).is_none(), "it left");
}
