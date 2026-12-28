//! Tests of the three stops of a new video (its ideas, its storyboard, its rough cut) through
//! whole agent calls.

use serde_json::{Value, json};

use crate::providers::ProviderKind;
use crate::test_support::{TempWorkspace, create_sample_project};
use crate::{AgentService, CallerContext, ToolResponse, ToolVerb};

/// One open project, called as its agent and as the person in the app.
struct Film {
    svc: AgentService,
    id: String,
    /// The folder the agent works in: one of cecil's own chat, once there is a chat.
    cwd: Option<String>,
    _ws: TempWorkspace,
}

impl Film {
    /// A briefed video of `seconds`, with the person's settings.
    async fn briefed(tag: &str, seconds: f64, settings: Value) -> Film {
        let ws = TempWorkspace::new(tag);
        let svc = ws.service();
        let id = create_sample_project(&svc, "Bell").await;
        let film = Film {
            svc,
            id,
            cwd: None,
            _ws: ws,
        };
        let set = film.person(
            ToolVerb::Project,
            json!({ "action": "settings", "settings": settings }),
        );
        assert!(set.await.ok);
        let long = json!([{ "op": "update_scene", "properties": { "duration": seconds } }]);
        assert!(film.edit(long).await.ok);
        let ask = format!("Make a {seconds} second film about a bell that wakes a village");
        let brief = film
            .agent(ToolVerb::Notes, json!({ "action": "brief", "ask": ask }))
            .await;
        assert!(brief.ok, "{}", brief.text);
        film
    }

    async fn call(&self, channel: &str, verb: ToolVerb, mut input: Value) -> ToolResponse {
        input["project"] = json!(self.id);
        let mut caller = CallerContext::for_channel(channel);
        caller.cwd = self.cwd.clone().filter(|_| channel == "mcp");
        self.svc.call(verb, input, caller).await.expect("an answer")
    }

    async fn agent(&self, verb: ToolVerb, input: Value) -> ToolResponse {
        self.call("mcp", verb, input).await
    }

    async fn person(&self, verb: ToolVerb, input: Value) -> ToolResponse {
        self.call("desktop", verb, input).await
    }

    async fn edit(&self, ops: Value) -> ToolResponse {
        self.agent(ToolVerb::Edit, json!({ "ops": ops })).await
    }

    /// The agent asks the person at a stop.
    async fn ask(&self, stop: &str) -> ToolResponse {
        let input = json!({ "action": "checkpoint", "id": stop, "fresh": "skipped" });
        self.agent(ToolVerb::Notes, input).await
    }

    /// Two sketched ideas shown to the person.
    async fn show_ideas(&self) -> ToolResponse {
        let idea = |name: &str, x: u32| {
            json!({ "name": name, "ops": [{ "op": "add_layer", "layerType": "rectangle",
                "name": name, "properties": { "x": x, "y": 80, "width": 200, "height": 200 } }] })
        };
        let round = json!({ "action": "tries", "kind": "sketch", "from": 0, "to": 1,
            "question": "Which idea do I build?",
            "options": [idea("The bell cracks", 80), idea("The rope burns", 600)] });
        self.agent(ToolVerb::Notes, round).await
    }

    /// The person writes `words` in cecil's chat, and the agent works for that chat from then on.
    async fn write(&mut self, words: &str) {
        let chats = self.svc.chat();
        let known = chats.thread_for_project(&self.svc, &self.id).await;
        let thread = match known.expect("chat") {
            Some(thread) => thread,
            None => chats
                .create_thread(&self.svc, ProviderKind::ClaudeCode, Some(&self.id))
                .await
                .expect("a chat"),
        };
        chats
            .append_user_message(&self.svc, &thread.id, words)
            .expect("a message");
        self.cwd = Some(format!("/data/agent/chat/{}/work", thread.id));
    }

    async fn start(&self, words: &str) -> ToolResponse {
        let reason = format!("just start: {words}");
        let input = json!({ "action": "brief", "no_playback": reason });
        self.agent(ToolVerb::Notes, input).await
    }

    async fn state(&self) -> cecil_store::AgentState {
        self.svc.agent_state().read(&self.id).await.expect("state")
    }
}

fn board(seconds: f64) -> Value {
    let half = seconds / 2.0;
    let shot = |cue: f64, why: &str| {
        json!({ "cue": cue, "dur": half, "text": "none", "sound": "none", "why": why,
            "move": { "none": "one long quiet hold" } })
    };
    json!([{ "op": "board", "music": "none",
        "shots": [shot(0.0, "the bell hangs still"), shot(half, "the village wakes")] }])
}

fn title() -> Value {
    json!([{ "op": "add_layer", "layerType": "text", "name": "Title",
        "properties": { "text": "Dawn", "x": 80, "y": 80, "width": 600, "height": 120 } }])
}

/// Auto mode covers permissions. The ideas, the storyboard and the rough cut of a new video wait
/// for the person all the same, and a storyboard's yes never approves a plan without steps.
#[tokio::test]
async fn in_auto_the_ideas_the_storyboard_and_the_rough_cut_each_wait() {
    let film = Film::briefed("three-stops-on", 54.0, json!({ "approvalMode": "auto" })).await;
    // No ban is guessed, so nothing in the storyboard's ask is the person's alone to answer.
    let none =
        json!({ "action": "brief", "fields": { "never": { "text": "none", "by": "guessed" } } });
    let brief = film.agent(ToolVerb::Notes, none).await;
    assert!(brief.ok, "{}", brief.text);

    // 1. The ideas: no storyboard and no build before the person saw some and picked.
    for ops in [board(54.0), title()] {
        let refused = film.edit(ops).await;
        assert_eq!(
            refused.error_code.as_deref(),
            Some("ideas_needed"),
            "{}",
            refused.text
        );
    }
    let status = film.agent(ToolVerb::Status, json!({})).await;
    assert!(
        status
            .text
            .contains("the ideas, the storyboard and the rough cut still wait")
    );
    let shown = film.show_ideas().await;
    assert!(shown.ok, "{}", shown.text);
    let refused = film.edit(board(54.0)).await;
    let next = refused.next.as_deref();
    assert_eq!(next, Some(r#"notes {"action":"wait","id":"T1"}"#));
    assert_eq!(
        refused.error_code.as_deref(),
        Some("ideas_needed"),
        "{}",
        refused.text
    );
    let pick = json!({ "action": "tries", "id": "T1", "pick": "A" });
    let own = film.agent(ToolVerb::Notes, pick.clone()).await;
    assert!(!own.ok, "the agent picks for the person: {}", own.text);
    let wait = json!({ "action": "wait", "id": "T1", "seconds": 0 });
    let waits = film.agent(ToolVerb::Notes, wait).await;
    assert_eq!(waits.data["status"], "waiting", "{}", waits.text);
    let picked = film.person(ToolVerb::Notes, pick).await;
    assert!(picked.ok, "{}", picked.text);

    // 2. The storyboard: the picked idea's own layers do not open the way past it.
    let early = film.edit(title()).await;
    assert_eq!(
        early.error_code.as_deref(),
        Some("board_needed"),
        "{}",
        early.text
    );
    let saved = film.edit(board(54.0)).await;
    assert!(saved.ok, "{}", saved.text);
    let asked = film.ask("board").await;
    assert_eq!(asked.data["status"], "waiting_for_you", "{}", asked.text);
    let yes = json!({ "action": "approve", "id": asked.data["id"] });
    let yes = film.person(ToolVerb::Notes, yes).await;
    assert!(yes.ok, "{}", yes.text);
    assert_eq!(
        film.state().await.plan.approved_at,
        None,
        "a plan without steps"
    );

    // 3. The rough cut: a final waits for it.
    let built = film.edit(title()).await;
    assert!(built.ok, "{}", built.text);
    let last = film
        .agent(ToolVerb::Render, json!({ "quality": "final" }))
        .await;
    assert_eq!(
        last.error_code.as_deref(),
        Some("stops_open"),
        "{}",
        last.text
    );
    let asked = film.ask("rough").await;
    assert_eq!(asked.data["status"], "waiting_for_you", "{}", asked.text);
}

/// The person's switch turns the three stops off: each goes on and none is called approved. A stop
/// they saved Allow for goes on with the three stops on, and a short video has none of them.
#[tokio::test]
async fn the_switch_and_a_saved_rule_let_stops_go_on_and_a_short_video_has_none() {
    let film = Film::briefed("three-stops-off", 54.0, json!({ "threeStops": "off" })).await;
    let shown = film.show_ideas().await;
    assert_eq!(shown.data["round"]["status"], "allowed", "{}", shown.text);
    assert!(film.edit(board(54.0)).await.ok);
    for stop in ["board", "rough"] {
        let gone_on = film.ask(stop).await;
        assert_eq!(gone_on.data["status"], "allowed", "{}", gone_on.text);
        assert_eq!(
            film.state().await.stops.last().expect("a stop")["allowedBy"],
            "switch"
        );
        assert!(!gone_on.text.contains("approved"), "{}", gone_on.text);
    }
    let status = film.agent(ToolVerb::Status, json!({})).await;
    assert!(!status.text.contains("approved"), "{}", status.text);

    let saved = json!({ "approvals": { "checkpoint-rough": "allow" } });
    let film = Film::briefed("three-stops-saved", 54.0, saved).await;
    assert_eq!(film.ask("rough").await.data["status"], "allowed");
    assert_eq!(film.state().await.stops[0]["allowedBy"], "settings");

    let film = Film::briefed("three-stops-short", 5.0, json!({ "approvalMode": "auto" })).await;
    for ops in [board(5.0), title()] {
        let built = film.edit(ops).await;
        assert!(built.ok, "{}", built.text);
    }
}

/// "Try another" asks for new ideas, "just start" says there is nothing to pick, and turning the
/// stops off lets go on what waits. A job nobody can answer goes on as not seen.
#[tokio::test]
async fn the_ideas_go_on_by_a_pick_a_start_the_switch_or_nobody_there() {
    let film = Film::briefed("ideas-again", 54.0, json!({})).await;
    film.show_ideas().await;
    let none = json!({ "action": "pick", "id": "T1", "pick": "none" });
    film.person(ToolVerb::Notes, none).await;
    let refused = film.edit(board(54.0)).await;
    assert_eq!(
        refused.error_code.as_deref(),
        Some("ideas_needed"),
        "{}",
        refused.text
    );
    film.show_ideas().await;
    // The switch, as the app sends it.
    let off = json!({ "action": "settings", "settings": { "threeStops": "off" } });
    assert!(film.person(ToolVerb::Project, off).await.ok);
    assert_eq!(film.state().await.extra["tries"][1]["allowedBy"], "switch");
    let own = json!({ "action": "tries", "id": "T2", "pick": "B" });
    assert!(film.agent(ToolVerb::Notes, own).await.ok);
    let round = film.state().await.extra["tries"][1].clone();
    assert_eq!(
        (&round["status"], &round["agentPick"]),
        (&json!("allowed"), &json!("B"))
    );
    assert!(film.edit(board(54.0)).await.ok);

    let film = Film::briefed("ideas-start", 54.0, json!({})).await;
    // cecil sees no chat of this agent's, so what the person said is only its word for it.
    assert!(film.start("film the bell from below").await.ok);
    assert!(film.edit(board(54.0)).await.ok);
    let status = film.agent(ToolVerb::Status, json!({})).await.text;
    let last = crate::stops::unseen_note(&film.state().await, None);
    for text in [status, last] {
        assert!(
            text.contains("\"film the bell from below\" (the agent's word for it"),
            "{text}"
        );
    }
    // What they typed in the app is theirs, whichever agent quotes it.
    let typed = json!({ "action": "brief", "ask": "Open on the rope, nothing else" });
    assert!(film.person(ToolVerb::Notes, typed).await.ok);
    assert!(film.start("open on the rope").await.ok);
    let last = crate::stops::unseen_note(&film.state().await, None);
    assert_eq!(last, "");

    let film = Film::briefed("ideas-nobody", 54.0, json!({})).await;
    film.show_ideas().await;
    let nobody = json!({ "action": "answer", "id": "T1", "read_as": "no_person",
        "words": "nobody can answer during this run" });
    let gone_on = film.agent(ToolVerb::Notes, nobody).await;
    assert!(gone_on.text.contains("never approved"), "{}", gone_on.text);
    assert_eq!(
        crate::stops::unseen_stops(&film.state().await),
        ["ideas (T1)"]
    );
    assert!(film.edit(board(54.0)).await.ok);
}

/// In cecil's own chat, "just start" and an agent's pick count only with words the person wrote
/// there: any case and punctuation, two words or more to start, and a pick after they saw the ideas.
#[tokio::test]
async fn in_cecils_chat_only_the_persons_own_words_skip_or_pick_the_ideas() {
    let mut film = Film::briefed("ideas-quote", 54.0, json!({})).await;
    film.write("Just start. Film the bell from BELOW, please!")
        .await;
    for made_up in ["burn the rope", "bell"] {
        let refused = film.start(made_up).await;
        assert_eq!(
            refused.error_code.as_deref(),
            Some("quote_not_said"),
            "{}",
            refused.text
        );
        let next = refused.next.expect("a next call");
        assert!(next.starts_with("look {\"mode\":\"variants\""), "{next}");
    }
    assert!(!film.edit(board(54.0)).await.ok);
    let quoted = film.start("film the bell,  from below").await;
    assert!(quoted.ok, "{}", quoted.text);
    assert!(film.edit(board(54.0)).await.ok);
    assert_eq!(crate::stops::unseen_note(&film.state().await, None), "");

    let mut film = Film::briefed("ideas-reply", 54.0, json!({})).await;
    film.write("A bell film, take the second one").await;
    film.show_ideas().await;
    let pick = json!({ "action": "tries", "id": "T1", "pick": "B", "words": "the second one" });
    let early = film.agent(ToolVerb::Notes, pick.clone()).await;
    assert_eq!(
        early.error_code.as_deref(),
        Some("their_pick"),
        "written before they saw the ideas: {}",
        early.text
    );
    let shown = (chrono::Utc::now() - chrono::Duration::seconds(20)).to_rfc3339();
    let earlier = film.svc.agent_state().update(&film.id, |state| {
        let rounds = state.extra.get_mut("tries").expect("rounds");
        rounds[0]["createdAt"] = json!(shown);
    });
    earlier.await.expect("saved");
    film.write("The second one!").await;
    let picked = film.agent(ToolVerb::Notes, pick).await;
    assert!(picked.ok, "{}", picked.text);
}
