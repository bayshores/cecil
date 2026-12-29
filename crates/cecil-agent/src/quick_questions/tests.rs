use serde_json::{Value, json};

use super::can_change;
use crate::ToolVerb;
use crate::test_support::Film;

/// A new video with only `ask` said.
async fn asked_for(tag: &str, ask: &str) -> Film {
    let film = Film::briefed(tag, 30.0, json!({})).await;
    let fresh = |state: &mut cecil_store::AgentState| state.brief = None;
    let store = film.svc.agent_state();
    store.update(&film.id, fresh).await.expect("no brief");
    let brief = json!({ "action": "brief", "ask": ask });
    let saved = film.agent(ToolVerb::Notes, brief).await;
    assert!(saved.ok, "{}", saved.text);
    film
}

/// The questions the agent sends: who, what to show, and nothing that needs a clip.
fn questions() -> Value {
    json!({ "action": "ask", "questions": [
        { "for": "message", "question": "Who is this video for?",
            "options": ["People who build apps", "People who post videos"] },
        { "for": "key_moment", "question": "What should the video show?", "several": true,
            "options": ["Someone typing one line", "The app asking questions", "The finished video"] },
    ] })
}

async fn next(film: &Film) -> String {
    let status = film.agent(ToolVerb::Status, json!({})).await;
    status.next.unwrap_or_default()
}

/// A short request is asked about before any other work; one that says enough, or "just start", is
/// not.
#[tokio::test]
async fn only_a_short_request_is_asked_about() {
    let short = asked_for("quick-short", "make me a trailer for the bell tower").await;
    let asks = next(&short).await;
    assert!(
        asks.starts_with(r#"notes {"action":"ask","questions":["#),
        "{asks}"
    );
    assert!(asks.contains(r#""feel":"calm""#), "{asks}");

    let long = "make a trailer for the bell tower, for people who climb it on Sundays. ".repeat(4);
    let said = asked_for("quick-long", &long).await;
    let goes_on = next(&said).await;
    assert!(!goes_on.contains("questions"), "{goes_on}");

    let film = asked_for("quick-start", "make a bell trailer, just start").await;
    let start = json!({ "action": "brief", "no_playback": "just start: make a bell trailer" });
    assert!(film.agent(ToolVerb::Notes, start).await.ok);
    let goes_on = next(&film).await;
    assert!(!goes_on.contains("questions"), "{goes_on}");
}

/// The person answers one after another, the agent hears all of it at once, and each answer is in
/// the brief as their words. Changing one asks it again.
#[tokio::test]
async fn answers_are_the_persons_words_and_can_change() {
    let mut film = asked_for("quick-answers", "make me a bell trailer").await;
    film.cwd = None;
    let asked = film.agent(ToolVerb::Notes, questions()).await;
    assert!(asked.ok, "{}", asked.text);
    assert_eq!(
        asked.next.as_deref(),
        Some(r#"notes {"action":"wait","id":"T2"}"#)
    );
    let wait = json!({ "action": "wait", "id": "T1", "seconds": 0 });
    let pick = |id: &str, pick: Value| json!({ "action": "pick", "id": id, "pick": pick });

    let open =
        |state: &cecil_store::AgentState| super::open_round(state).map(|round| round["id"].clone());
    assert_eq!(
        open(&film.state().await),
        Some(json!("T1")),
        "the first asked comes first"
    );
    let who = film.person(ToolVerb::Notes, pick("T1", json!("A"))).await;
    assert!(who.ok, "{}", who.text);
    assert_eq!(open(&film.state().await), Some(json!("T2")));
    let still = film.agent(ToolVerb::Notes, wait.clone()).await;
    assert_eq!(
        still.data["status"], "waiting",
        "one is left: {}",
        still.text
    );
    let show = film
        .person(ToolVerb::Notes, pick("T2", json!(["C", "A"])))
        .await;
    assert!(show.ok, "{}", show.text);

    let heard = film.agent(ToolVerb::Notes, wait.clone()).await;
    assert!(
        heard
            .text
            .contains("T1: the answer is A (People who build apps)."),
        "{}",
        heard.text
    );
    let both = "T2: the answer is A (Someone typing one line) and C (The finished video).";
    assert!(heard.text.contains(both), "{}", heard.text);
    let line = |state: &cecil_store::AgentState, name: &str| {
        state.brief.as_ref().expect("a brief")["fields"][name].clone()
    };
    let state = film.state().await;
    assert_eq!(line(&state, "message")["by"], "you");
    assert_eq!(line(&state, "message")["text"], "People who build apps");
    assert_eq!(
        line(&state, "key_moment")["quote"],
        "Someone typing one line, The finished video"
    );
    assert!(
        !next(&film).await.contains("questions"),
        "nothing is asked twice"
    );

    let entry = film.svc.store().get_project_readonly(&film.id).await;
    let doc = entry.expect("read").expect("the project").document;
    assert!(can_change(&state, &doc));
    let said = |state: &cecil_store::AgentState| -> Vec<Option<String>> {
        super::asked(state)
            .iter()
            .map(super::Asked::as_said)
            .collect()
    };
    let show = "What should the video show? Someone typing one line, The finished video";
    assert_eq!(said(&state)[1].as_deref(), Some(show));

    let again = json!({ "action": "tries", "id": "T1", "again": true });
    assert!(
        !film.agent(ToolVerb::Notes, again.clone()).await.ok,
        "only the person changes it"
    );
    assert!(film.person(ToolVerb::Notes, again).await.ok);
    assert_eq!(said(&film.state().await)[0], None, "it waits again");
    let own = json!({ "action": "pick", "id": "T1", "pick": "other", "words": "bell ringers" });
    assert!(film.person(ToolVerb::Notes, own).await.ok);
    let heard = film.agent(ToolVerb::Notes, wait).await;
    let changed = "\"bell ringers\" (they changed it: it was A (People who build apps))";
    assert!(heard.text.contains(changed), "{}", heard.text);
    assert_eq!(line(&film.state().await, "message")["text"], "bell ringers");
}

/// A refused question refuses the whole call, and a look is drawn by cecil without touching the
/// video.
#[tokio::test]
async fn a_look_is_a_clip_and_a_wrong_question_saves_none() {
    let film = asked_for("quick-looks", "make me a bell trailer").await;
    let mut wrong = questions();
    wrong["questions"][1]["options"] = json!(["only one"]);
    wrong["project"] = json!(film.id);
    let caller = crate::CallerContext::for_channel("mcp");
    let refused = film.svc.call(ToolVerb::Notes, wrong, caller).await;
    assert!(refused.is_err(), "one answer is nothing to pick from");
    assert!(crate::tries::list_tries(&film.state().await).is_empty());

    let feels: Vec<Value> = (super::FEELS.iter().take(4))
        .map(|feel| json!({ "name": feel.name, "feel": feel.name }))
        .collect();
    let look = json!({ "action": "ask", "questions": [{ "for": "look_sound",
        "question": "How should the video feel?", "word": "the bell", "options": feels }] });
    let asked = film.agent(ToolVerb::Notes, look).await;
    assert!(asked.ok, "{}", asked.text);
    let round = &asked.data["rounds"][0];
    assert_eq!(
        (&round["kind"], &round["status"]),
        (&json!("question"), &json!("rendering"))
    );
    let entry = film.svc.store().get_project_readonly(&film.id).await;
    let before = entry.expect("read").expect("the project").revision;
    let picked = json!({ "action": "pick", "id": "T1", "pick": "B" });
    assert!(film.person(ToolVerb::Notes, picked).await.ok);
    let entry = film.svc.store().get_project_readonly(&film.id).await;
    assert_eq!(entry.expect("read").expect("the project").revision, before);
    assert_eq!(
        film.state().await.brief.expect("a brief")["fields"]["look_sound"]["text"],
        "loud"
    );
}

#[test]
fn a_long_word_still_fits_its_picture() {
    let word = super::feel_word(&json!({ "word": "Lighthouse keepers of the north" }));
    assert_eq!(word, "Lighthouse");
    for feel in &super::FEELS {
        let ops = feel.ops(&word, (1080.0, 1920.0));
        let font = ops[1]["properties"]["fontSize"].as_f64().expect("a size");
        assert!(
            font * 10.0 * feel.font.2 <= 1080.0 * 0.81,
            "{}: {font}",
            feel.name
        );
    }
}
