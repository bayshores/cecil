//! A look the approved storyboard did not have, through whole agent calls.

use cecil_schema::Document;
use serde_json::{Value, json};

use super::{LookAnswer, answer_look, waiting};
use crate::ToolVerb;
use crate::test_support::{Film, idea_picked};

const RING: &str = "fn paint(uv: vec2f) -> vec4f { let far = distance(uv, vec2f(0.5)); return vec4f(1.0, 0.8, 0.4, 1.0) * smoothstep(0.02, 0.0, abs(far - progress)); }";

/// The effect the storyboard has: a sun that comes up.
const SUN: &str = "fn paint(uv: vec2f) -> vec4f { return vec4f(1.0, 0.9, 0.6, 1.0) * step(uv.y, progress * 0.4); }";

fn title(text: &str) -> Value {
    json!({ "text": text, "family": "Inter", "weight": 700, "size": 90, "y": 50, "fill": "#141418" })
}

/// A 54 s film whose storyboard, two shots with words and one with its own effect, a person
/// approved in cecil.
async fn approved(tag: &str) -> Film {
    let film = Film::briefed(tag, 54.0, json!({})).await;
    idea_picked(&film.svc, &film.id).await;
    let shot = |cue: f64, text: &str| {
        json!({ "cue": cue, "dur": 27, "text": title(text), "sound": "none", "why": "it opens",
            "move": { "none": "one long quiet hold" } })
    };
    let mut opens = shot(0.0, "Open daily");
    opens["move"] = json!({ "kind": "drawn", "own": "a sun comes up behind the words" });
    opens["ops"] = json!([{ "op": "add_layer", "layerType": "rectangle", "name": "sun",
        "start": 0, "end": 20, "properties": { "x": 0, "y": 0, "width": 1280, "height": 720 },
        "animations": [{ "effect": "program", "code": SUN, "start": 0, "duration": 20 }] }]);
    opens["alts"] = json!([{ "name": "Closed", "text": title("Closed on Monday"), "ops": [],
        "why": "calmer" }]);
    let board = json!([{ "op": "board", "music": "none",
        "shots": [opens, shot(27.0, "Come and ring it")] }]);
    let saved = film.edit(board).await;
    assert!(saved.ok, "{}", saved.text);
    let asked = film.ask("board").await;
    let yes = json!({ "action": "approve", "id": asked.data["id"] });
    let yes = film.person(ToolVerb::Notes, yes).await;
    assert!(yes.ok, "{}", yes.text);
    film
}

async fn build(film: &Film) {
    let built = film
        .edit(json!([{ "op": "compose", "from": "board" }]))
        .await;
    assert!(built.ok, "{}", built.text);
    assert!(built.data.get("look").is_none(), "{}", built.text);
}

async fn doc(film: &Film) -> Document {
    let entry = film.svc.store().get_project_readonly(&film.id).await;
    (*entry.expect("read").expect("project").document).clone()
}

fn text_layer(doc: &Document, text: &str) -> cecil_schema::Layer {
    let mut layers = doc.scenes[0].layers.iter();
    layers
        .find(|layer| layer.text == text)
        .expect("text")
        .clone()
}

/// A box right behind the first words of the film.
fn box_behind(words: &cecil_schema::Layer) -> Value {
    json!([
        { "op": "add_layer", "layerType": "rectangle", "name": "Panel_01", "start": 3, "end": 5,
            "properties": { "x": words.x, "y": words.y, "width": words.width,
                "height": words.height, "fill": "#202020" } },
        { "op": "move_layers", "layers": ["Panel_01"], "position": "below", "referenceId": words.id }
    ])
}

fn ring() -> Value {
    json!([{ "op": "add_layer", "layerType": "rectangle", "name": "a light that spreads out",
        "start": 24, "end": 26, "properties": { "x": 0, "y": 0, "width": 1280, "height": 720 },
        "animations": [{ "effect": "program", "code": RING, "start": 24, "duration": 2 }] }])
}

async fn answer(film: &Film, answer: LookAnswer, words: &str) {
    let state = film.state().await;
    let id = waiting(&state).expect("a question")["id"].as_str().unwrap();
    answer_look(&film.svc, &film.id, id, answer, Some(words))
        .await
        .expect("answered");
}

/// The approved storyboard built as it is asks nothing, nor do later nudges, a grade and a
/// smaller cut. A box and a light do: one question, in plain words with their times. Work goes on
/// while it waits, a final render does not, and "leave it out" takes out those two only, as one
/// edit the person can undo.
#[tokio::test]
async fn a_look_the_storyboard_did_not_have_is_asked_once_and_goes_out_again() {
    let film = approved("look-out").await;
    build(&film).await;
    let words = text_layer(&doc(&film).await, "Open daily");
    let nudged = film
        .edit(json!([
            { "op": "update_layer", "layer": words.id, "properties": { "y": words.y + 12.0, "fontSize": 80 } },
            { "op": "add_animation", "layer": words.id, "effect": "color-grade", "to": { "stops": -0.5 } }
        ]))
        .await;
    assert!(nudged.ok, "{}", nudged.text);
    assert!(nudged.data.get("look").is_none(), "{}", nudged.text);

    let words = text_layer(&doc(&film).await, "Open daily");
    let boxed = film.edit(box_behind(&words)).await;
    assert_eq!(
        boxed.data["look"]["status"], "waiting_for_you",
        "{}",
        boxed.text
    );
    let lit = film.edit(ring()).await;
    let ask = lit.data["look"]["ask"].as_str().expect("the question");
    assert!(
        ask.contains("a box behind the words at 0:03 and a light that spreads out at 0:24"),
        "{ask}"
    );
    assert_eq!(lit.data["look"]["id"], boxed.data["look"]["id"]);

    // Something else changes while it waits, and the final render waits with it.
    let moved =
        json!([{ "op": "update_layer", "layer": words.id, "properties": { "x": words.x + 9.0 } }]);
    let moved = film.edit(moved).await;
    assert!(
        moved.ok && moved.data.get("look").is_none(),
        "{}",
        moved.text
    );
    let last = film
        .agent(ToolVerb::Render, json!({ "quality": "final" }))
        .await;
    assert_eq!(
        last.error_code.as_deref(),
        Some("stops_open"),
        "{}",
        last.text
    );
    assert!(last.text.contains("look ("), "{}", last.text);

    let before = doc(&film).await.scenes[0].layers.len();
    answer(&film, LookAnswer::LeaveOut, "").await;
    let after = doc(&film).await;
    assert_eq!(after.scenes[0].layers.len(), before - 2);
    assert_eq!(text_layer(&after, "Open daily").x, words.x + 9.0);
    let told = film.agent(ToolVerb::Status, json!({})).await;
    assert!(
        told.text.contains("does not want a box behind the words"),
        "{}",
        told.text
    );

    // The person takes that back: what they brought back needs no question.
    let undo = film
        .person(ToolVerb::History, json!({ "action": "undo" }))
        .await;
    assert!(undo.ok, "{}", undo.text);
    assert_eq!(doc(&film).await.scenes[0].layers.len(), before);
    let next = json!([{ "op": "update_layer", "layer": words.id, "properties": { "x": words.x } }]);
    let next = film.edit(next).await;
    assert!(next.data.get("look").is_none(), "{}", next.text);
}

/// Kept, a look belongs to the approved ones. "Try another" puts back what an approved text had
/// and gives the agent the person's words. A chat reply is recorded for the question it answers.
#[tokio::test]
async fn a_kept_look_is_not_asked_again_and_another_try_gets_the_words() {
    let film = approved("look-keep").await;
    build(&film).await;
    let lit = film.edit(ring()).await;
    assert!(lit.data["look"].is_object(), "{}", lit.text);
    answer(&film, LookAnswer::Keep, "").await;
    let again = film.edit(ring()).await;
    assert!(
        again.ok && again.data.get("look").is_none(),
        "{}",
        again.text
    );

    let words = text_layer(&doc(&film).await, "Open daily");
    let restyle = |properties: Value| json!([{ "op": "update_layer", "layer": words.id, "properties": properties }]);
    let red = film.edit(restyle(json!({ "fill": "#e02020" }))).await;
    let ask = red.data["look"]["ask"].as_str().expect("asked");
    assert!(
        ask.contains("red letters on \"Open daily\" at 0:00"),
        "{ask}"
    );
    // A second new color in its place: what goes back is the approved one.
    film.edit(restyle(json!({ "fill": "#20c040" }))).await;
    answer(&film, LookAnswer::TryAnother, "calmer, please").await;
    assert_eq!(text_layer(&doc(&film).await, "Open daily").fill, words.fill);
    let told = film.agent(ToolVerb::Status, json!({})).await;
    assert!(told.text.contains("calmer, please"), "{}", told.text);

    let new = film.edit(restyle(json!({ "text": "Closed" }))).await;
    let look = &new.data["look"];
    assert!(
        look["ask"]
            .as_str()
            .unwrap()
            .contains("the words \"Closed\""),
        "{}",
        new.text
    );
    let mut reply = json!({ "action": "answer", "id": look["id"], "rev": new.data["rev"],
        "words": "no, leave that out", "read_as": "leave out" });
    // Asked just now, however slow this computer is.
    let asked_at = async |at: String| {
        let state = film.svc.agent_state();
        let set = |state: &mut cecil_store::AgentState| {
            state.stops.last_mut().unwrap()["askedAt"] = json!(at);
        };
        state.update(&film.id, set).await.unwrap();
    };
    let soon = chrono::Utc::now() + chrono::Duration::seconds(60);
    asked_at(soon.to_rfc3339()).await;
    let early = film.agent(ToolVerb::Notes, reply.clone()).await;
    assert_eq!(
        early.error_code.as_deref(),
        Some("too_fast"),
        "{}",
        early.text
    );
    asked_at("2026-01-01T00:00:00Z".to_string()).await;
    reply["words"] = json!("leave that out");
    let out = film.agent(ToolVerb::Notes, reply).await;
    assert!(out.ok, "{}", out.text);
    text_layer(&doc(&film).await, "Open daily");
}

/// Left out, an approved effect that was rewritten is the approved one again; a change between two
/// shots and a drawing behind everything are gone.
#[tokio::test]
async fn what_changed_in_place_goes_back_to_what_was_approved() {
    let film = approved("look-back").await;
    build(&film).await;
    let was = doc(&film).await;
    let sun = |doc: &Document| {
        let mut layers = doc.scenes[0].layers.iter();
        let layer = layers
            .find(|layer| layer.name.ends_with("sun"))
            .expect("sun");
        layer.animations.clone()
    };
    let layer = (was.scenes[0].layers.iter()).find(|layer| layer.name.ends_with("sun"));
    let made = sun(&was);
    let mut made = made.iter();
    let program = made.find(|made| made.kind_str() == "effect").unwrap();
    let (first, second) = (
        text_layer(&was, "Open daily"),
        text_layer(&was, "Come and ring it"),
    );
    let changed = film
        .edit(json!([
            { "op": "update_animation", "layer": layer.unwrap().id, "animation": program.id(),
                "properties": { "code": RING } },
            { "op": "move", "name": "zoom-blur", "from": first.id, "to": second.id, "at": 27 },
            { "op": "add_layer", "layerType": "rectangle", "name": "back_1", "start": 30, "end": 50,
                "properties": { "x": 0, "y": 0, "width": 1280, "height": 720 },
                "animations": [{ "effect": "program", "code": RING, "start": 30, "duration": 20 }] },
            { "op": "move_layers", "layers": ["back_1"], "position": "bottom" }
        ]))
        .await;
    assert!(changed.ok, "{}", changed.text);
    assert_ne!(sun(&doc(&film).await), sun(&was), "{}", changed.text);
    let ask = changed.data["look"]["ask"].as_str().expect("asked");
    assert!(
        ask.contains("a special change between two shots (zoom blur) (2 times"),
        "{ask}"
    );
    assert!(ask.contains("a moving drawing"), "{ask}");
    let new = doc(&film).await;
    answer(&film, LookAnswer::LeaveOut, "").await;
    let round = film.state().await.stops.last().cloned().expect("the round");
    assert!(round["left"].is_null(), "{round}");
    let now = doc(&film).await;
    assert_eq!(sun(&now), sun(&was));
    assert_eq!(now.scenes[0].layers.len(), was.scenes[0].layers.len());
    for text in ["Open daily", "Come and ring it"] {
        let animations = |doc: &Document| text_layer(doc, text).animations;
        assert_eq!(animations(&now), animations(&was));
    }
    let undo = json!({ "action": "undo" });
    assert!(film.person(ToolVerb::History, undo).await.ok);
    assert_eq!(doc(&film).await.scenes, new.scenes);
}

/// Another version of a shot that the person picks after their yes is approved too: neither the shot
/// still in the film nor the new one once it is built is asked about. A light is, and it goes out
/// when they say so right after that pick.
#[tokio::test]
async fn a_version_the_person_picks_later_is_not_new() {
    let film = approved("look-version").await;
    build(&film).await;
    film.edit(ring()).await;
    let shot = doc(&film).await.board.expect("a storyboard").shots[0]
        .id
        .clone();
    (crate::board_film::use_version(&film.svc, &film.id, &shot, 'B').await).expect("used");
    let lights = |doc: &Document| {
        let mut layers = doc.scenes[0].layers.iter();
        layers.any(|layer| layer.name == "a light that spreads out")
    };
    assert!(lights(&doc(&film).await));
    answer(&film, LookAnswer::LeaveOut, "").await;
    assert!(!lights(&doc(&film).await));
    let words = text_layer(&doc(&film).await, "Come and ring it");
    let moved =
        json!([{ "op": "update_layer", "layer": words.id, "properties": { "x": words.x + 9.0 } }]);
    let moved = film.edit(moved).await;
    assert!(
        moved.ok && moved.data.get("look").is_none(),
        "{}",
        moved.text
    );
    build(&film).await;
    text_layer(&doc(&film).await, "Closed on Monday");
    let lit = film.edit(ring()).await;
    assert!(lit.data["look"].is_object(), "{}", lit.text);
}

/// A storyboard with a clip, a camera move on it and a shot's own ring asks nothing once it is built,
/// nor does trimming the clip. Another ring, away from every word, is asked about; so is a second
/// clip put in the place of the first. Left out, all is as it was, and the person can undo that.
#[tokio::test]
async fn footage_a_camera_move_and_a_shots_own_ring_are_approved_and_another_ring_is_not() {
    let film = Film::briefed("look-footage", 9.0, json!({})).await;
    idea_picked(&film.svc, &film.id).await;
    let (Some(bell), Some(other)) = (clip(&film, "0x406080").await, clip(&film, "0x804020").await)
    else {
        println!("skipped: ffmpeg is not on this computer");
        return;
    };
    let ring = |name: &str, x: u32, from: f64| {
        json!({ "op": "add_layer", "layerType": "ellipse", "name": name, "start": from,
            "duration": 1.5, "properties": { "x": x, "y": 80, "width": 90, "height": 90,
            "fillEnabled": false, "stroke": "#ffd400", "strokeWidth": 6 },
            "animations": [{ "kind": "custom", "start": from, "duration": 1.5,
                "from": { "scaleX": 1, "scaleY": 1 }, "to": { "scaleX": 4, "scaleY": 4 } }] })
    };
    let shots = json!([
        { "cue": 0, "dur": 5, "pacing": "free", "media": bell["name"], "in": 0, "crop": "whole",
            "subject": "none", "follow": "steady", "sound": "none", "text": "none",
            "why": "the bell", "move": "push" },
        { "cue": 5, "dur": 4, "text": title("Dawn"), "sound": "none", "why": "it rings",
            "move": { "kind": "drawn", "own": "a ring leaves the bell" },
            "ops": [ring("ring", 200, 5.5)] } ]);
    let board = json!([{ "op": "board", "music": "none", "shots": shots }]);
    let saved = film.edit(board).await;
    assert!(saved.ok, "{}", saved.text);
    let asked = film.ask("board").await;
    let yes = json!({ "action": "approve", "id": asked.data["id"] });
    let yes = film.person(ToolVerb::Notes, yes).await;
    assert!(yes.ok, "{}", yes.text);
    build(&film).await;

    let was = doc(&film).await;
    let video = |doc: &Document| {
        let mut layers = doc.scenes[0].layers.iter();
        let video = layers.find(|layer| layer.layer_type == cecil_schema::LayerType::Video);
        video.expect("the clip").clone()
    };
    let shot = video(&was);
    let trimmed = json!([{ "op": "update_layer", "layer": shot.id,
        "properties": { "mediaDuration": 4.5, "x": shot.x - 6.0 } }]);
    let trimmed = film.edit(trimmed).await;
    assert!(
        trimmed.ok && trimmed.data.get("look").is_none(),
        "{}",
        trimmed.text
    );
    let was = doc(&film).await;

    let changed = film
        .edit(json!([ring("ring_02", 900, 6.0),
            { "op": "update_layer", "layer": shot.id, "properties": { "src": other["src"] } }]))
        .await;
    let ask = changed.data["look"]["ask"].as_str().expect(&changed.text);
    assert!(
        ask.contains("a clip at 0:00 and a yellow ring that grows at 0:06"),
        "{ask}"
    );
    let new = doc(&film).await;
    answer(&film, LookAnswer::LeaveOut, "").await;
    assert_eq!(doc(&film).await.scenes, was.scenes);
    let undo = json!({ "action": "undo" });
    assert!(film.person(ToolVerb::History, undo).await.ok);
    assert_eq!(doc(&film).await.scenes, new.scenes);
}

/// The final take in a shot's place is that shot: the person sees it in the rough cut, so nothing is
/// asked. A light they never approved is, by the name of its shot, and it does not hold up the rough
/// cut: that shows it too, and their yes to it is a yes to the light.
#[tokio::test]
async fn a_shots_final_take_asks_nothing_and_the_rough_cut_never_waits() {
    let film = Film::briefed("look-takes", 54.0, json!({})).await;
    idea_picked(&film.svc, &film.id).await;
    let (Some(draft), Some(take)) = (clip(&film, "0x406080").await, clip(&film, "0x804020").await)
    else {
        println!("skipped: ffmpeg is not on this computer");
        return;
    };
    let shots = json!([
        { "name": "The bell", "cue": 0, "dur": 5, "pacing": "free", "media": draft["name"], "in": 0,
            "crop": "whole", "subject": "none", "follow": "steady", "sound": "none", "text": "none",
            "why": "the bell", "move": "push" },
        { "name": "The door", "cue": 5, "dur": 49, "text": title("Dawn"), "sound": "none",
            "why": "it opens", "move": { "none": "one long quiet hold" } }]);
    let board = json!([{ "op": "board", "music": "none", "shots": shots }]);
    let saved = film.edit(board).await;
    assert!(saved.ok, "{}", saved.text);
    let asked = film.ask("board").await;
    let yes = json!({ "action": "approve", "id": asked.data["id"] });
    assert!(film.person(ToolVerb::Notes, yes).await.ok);
    build(&film).await;

    let built = doc(&film).await;
    let mut layers = built.scenes[0].layers.iter();
    let shot = layers.find(|layer| layer.layer_type == cecil_schema::LayerType::Video);
    let shot = shot.expect("the clip").id.clone();
    let swap =
        json!([{ "op": "update_layer", "layer": shot, "properties": { "src": take["src"] } }]);
    let swapped = film.edit(swap).await;
    assert!(
        swapped.ok && swapped.data.get("look").is_none(),
        "{}",
        swapped.text
    );

    let lit = film.edit(ring()).await;
    let ask = lit.data["look"]["ask"].as_str().expect(&lit.text);
    assert!(
        ask.contains("a light that spreads out at 0:24 in \"The door\""),
        "{ask}"
    );
    let rough = film.ask("rough").await;
    assert_eq!(rough.data["kind"], "rough", "{}", rough.text);
    assert!(waiting(&film.state().await).is_none());
    let yes = json!({ "action": "approve", "id": rough.data["id"] });
    let yes = film.person(ToolVerb::Notes, yes).await;
    assert!(yes.ok, "{}", yes.text);
    let words = text_layer(&doc(&film).await, "Dawn");
    let nudge =
        json!([{ "op": "update_layer", "layer": words.id, "properties": { "y": words.y + 9.0 } }]);
    let nudged = film.edit(nudge).await;
    assert!(
        nudged.ok && nudged.data.get("look").is_none(),
        "{}",
        nudged.text
    );
}

/// A five-second clip in the film's media: a plain color. `None` without ffmpeg.
async fn clip(film: &Film, color: &str) -> Option<Value> {
    let file = std::env::temp_dir().join(format!("look-{}-{color}.mp4", film.id));
    let picture = format!("color=c={color}:s=160x90:d=5");
    let made = std::process::Command::new("ffmpeg")
        .args([
            "-v", "error", "-f", "lavfi", "-i", &picture, "-pix_fmt", "yuv420p",
        ])
        .arg(&file)
        .status()
        .is_ok_and(|status| status.success());
    if !made {
        return None;
    }
    let import = json!({ "action": "import", "file": file });
    let imported = film.agent(ToolVerb::Project, import).await;
    let _ = std::fs::remove_file(&file);
    assert!(imported.ok, "{}", imported.text);
    Some(imported.data["media"].clone())
}

/// What cecil cannot take out it says: the agent hears what is still there, never that it is gone.
#[tokio::test]
async fn what_stays_in_the_video_is_said() {
    let film = approved("look-stays").await;
    build(&film).await;
    film.edit(ring()).await;
    // A way back that brings nothing back.
    let lose = |state: &mut cecil_store::AgentState| {
        state.stops.last_mut().unwrap()["undo"][0]["back"] = json!({ "properties": {} });
        state.stops.last_mut().unwrap()["undo"][0]["part"] = json!("layer");
    };
    (film.svc.agent_state().update(&film.id, lose).await).unwrap();
    answer(&film, LookAnswer::LeaveOut, "").await;
    let told = film.agent(ToolVerb::Status, json!({})).await;
    let still = "a light that spreads out at 0:24 is still in the video";
    assert!(told.text.contains(still), "{}", told.text);
}

/// Turning the three stops off lets the question go on, never as approved, and nothing is asked
/// from then on; nor is it when no person approved the storyboard.
#[tokio::test]
async fn no_question_with_the_stops_off_or_without_a_persons_approval() {
    let film = approved("look-off").await;
    build(&film).await;
    let lit = film.edit(ring()).await;
    assert!(lit.data["look"].is_object(), "{}", lit.text);
    let off = json!({ "action": "settings", "settings": { "threeStops": "off" } });
    assert!(film.person(ToolVerb::Project, off).await.ok);
    let round = film.state().await.stops.last().unwrap().clone();
    assert_eq!(
        (&round["status"], &round["allowedBy"]),
        (&json!("allowed"), &json!("switch"))
    );
    let words = text_layer(&doc(&film).await, "Open daily");
    let boxed = film.edit(box_behind(&words)).await;
    assert!(
        boxed.ok && boxed.data.get("look").is_none(),
        "{}",
        boxed.text
    );

    let film = approved("look-unseen").await;
    (film.svc.agent_state())
        .update(&film.id, |state| state.boards[0]["by"] = json!("settings"))
        .await
        .unwrap();
    build(&film).await;
    let lit = film.edit(ring()).await;
    assert!(lit.ok && lit.data.get("look").is_none(), "{}", lit.text);
}
