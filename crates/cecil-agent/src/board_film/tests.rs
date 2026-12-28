//! The storyboard played as a rough video, through whole agent calls.

use serde_json::{Value, json};

use super::person::{Room, without_shot};
use super::*;
use crate::test_support::{TempWorkspace, create_sample_project, idea_picked};
use crate::{CallerContext, ToolResponse, ToolVerb};

/// A 9 s video with its idea picked: three shots of words, each 3 s.
struct Video {
    svc: AgentService,
    id: String,
    _ws: TempWorkspace,
}

impl Video {
    async fn new(tag: &str) -> Video {
        let ws = TempWorkspace::new(tag);
        let svc = ws.service();
        let id = create_sample_project(&svc, "Bell").await;
        let video = Video { svc, id, _ws: ws };
        let long = json!([{ "op": "update_scene", "properties": { "duration": 9 } }]);
        assert!(video.edit(long).await.ok);
        let ask = "Make a 9 second film about a bell that wakes a village";
        let brief = json!({ "action": "brief", "ask": ask });
        assert!(video.call("mcp", ToolVerb::Notes, brief).await.ok);
        idea_picked(&video.svc, &video.id).await;
        video
    }

    async fn call(&self, channel: &str, verb: ToolVerb, mut input: Value) -> ToolResponse {
        input["project"] = json!(self.id);
        let mut caller = CallerContext::for_channel(channel);
        // As the app calls: a question to the person does not hold the person.
        caller.force_stop = channel == "desktop";
        self.svc.call(verb, input, caller).await.expect("an answer")
    }

    async fn edit(&self, ops: Value) -> ToolResponse {
        self.call("mcp", ToolVerb::Edit, json!({ "ops": ops }))
            .await
    }

    async fn ask(&self) -> ToolResponse {
        let input = json!({ "action": "checkpoint", "id": "board", "fresh": "skipped" });
        self.call("mcp", ToolVerb::Notes, input).await
    }

    async fn film(&self) -> BoardFilm {
        let film = board_film(&self.svc, &self.id).await.expect("a film");
        film.expect("a storyboard")
    }

    async fn saved(&self) -> (u64, Arc<Document>) {
        let entry = self.svc.store().get_project_readonly(&self.id).await;
        let entry = entry.expect("read").expect("project");
        (entry.revision, entry.document)
    }

    async fn state(&self) -> AgentState {
        self.svc.agent_state().read(&self.id).await.expect("state")
    }
}

/// The bell rings: a ring of light the shot's own ops draw.
fn ring() -> Value {
    json!([{ "op": "add_layer", "layerType": "ellipse", "name": "ring", "start": 3.5, "duration": 2,
        "properties": { "x": 500, "y": 200, "width": 280, "height": 280, "fill": "#ffcc33" } }])
}

fn storyboard(ops: Option<Value>) -> Value {
    let shot = |id: &str, cue: f64, name: &str, words: &str| {
        json!({ "id": id, "cue": cue, "dur": 3, "name": name, "text": { "text": words },
            "why": words, "move": { "none": "one long quiet hold" } })
    };
    let mut rings = shot("S2", 3.0, "The bell rings", "Dawn over the roofs");
    rings["move"] = json!({ "kind": "drawn", "own": "a ring of light leaves the bell" });
    if let Some(ops) = ops {
        rings["ops"] = ops;
    }
    rings["alts"] = json!([{ "name": "Quiet bell", "text": { "text": "The bell stays still" },
        "ops": [], "why": "calmer" }]);
    // cecil places this one itself, on a layer of its own.
    let mut windows = shot("S3", 6.0, "Windows", "Every window lights up");
    windows["move"] = json!({ "kind": "type", "name": "light-sweep", "ref": "launch@6" });
    json!([{ "op": "board", "music": "none", "shots": [
        shot("S1", 0.0, "Night", "The village sleeps tonight"), rings, windows ] }])
}

/// The main scene's layers: name, and when each is shown.
fn layers(doc: &Document) -> Vec<(String, f64, f64)> {
    let scene = &doc.scenes[0];
    let span =
        |layer: &cecil_schema::Layer| crate::timeline_edit::layer_time_span(layer, scene.duration);
    let layer = |layer: &cecil_schema::Layer| (layer.name.clone(), span(layer).0, span(layer).1);
    scene.layers.iter().map(layer).collect()
}

#[tokio::test]
async fn the_storyboard_plays_as_the_build_makes_it_and_saves_nothing() {
    let video = Video::new("film-plays").await;
    assert!(board_film(&video.svc, &video.id).await.unwrap().is_none());
    let saved = video.edit(storyboard(Some(ring()))).await;
    assert!(saved.ok, "{}", saved.text);
    let (rev, before) = video.saved().await;

    let film = video.film().await;
    assert_eq!((film.rev, video.saved().await.0), (rev, rev));
    assert_eq!(layers(&before), []);
    assert!(Arc::ptr_eq(&film.document, &video.film().await.document));
    let shot = &film.shots[1];
    assert_eq!(
        (shot.name.as_str(), shot.from, shot.to, shot.words.as_str()),
        ("The bell rings", 3.0, 6.0, "Dawn over the roofs")
    );
    assert_eq!(shot.effect, "a ring of light leaves the bell");
    let names = shot.versions.iter().map(|v| (v.letter, v.name.as_str()));
    assert_eq!(
        names.collect::<Vec<_>>(),
        [('A', "The bell rings"), ('B', "Quiet bell")]
    );
    let shown = layers(&film.document);
    assert!(
        shown.contains(&("board-S2-ring".to_string(), 3.5, 5.5)),
        "{shown:?}"
    );

    // The other version, its words and no ring, with nothing saved.
    let other = version_film(&video.svc, &video.id, "S2", 'B')
        .await
        .unwrap();
    assert!(
        !layers(&other.document)
            .iter()
            .any(|l| l.0.ends_with("ring"))
    );
    assert_eq!(video.saved().await.0, rev);

    // The build makes what the person saw, and building again makes it once.
    let state = video.state().await;
    let mut built = (*before).clone();
    for _ in 0..2 {
        let board = built.board.clone().expect("board");
        built = film_document(&video.svc, &built, &state, &board)
            .await
            .expect("built");
        assert_eq!(layers(&built), shown);
    }
}

#[tokio::test]
async fn an_effect_that_does_not_work_refuses_the_storyboard_and_names_the_shot() {
    let video = Video::new("film-refused").await;
    let broken =
        json!([{ "op": "add_animation", "layer": "no such layer", "preset": "preset-fade" }]);
    let refused = video.edit(storyboard(Some(broken))).await;
    assert!(!refused.ok);
    assert!(
        refused.text.contains("shot 2 (\"The bell rings\")"),
        "{}",
        refused.text
    );
    assert!(video.saved().await.1.board.is_none());
}

#[tokio::test]
async fn a_move_with_nothing_to_show_is_no_storyboard_to_ask_about() {
    let video = Video::new("film-needed").await;
    assert!(video.edit(storyboard(None)).await.ok);
    let refused = video.ask().await;
    assert_eq!(
        refused.error_code.as_deref(),
        Some("effect_needed"),
        "{}",
        refused.text
    );
    assert!(refused.text.contains("(S2)") && !refused.text.contains("(S1)"));
    // One call gives the shot its effect; sent again without it, the shot keeps it.
    let given = json!([{ "op": "board", "shot": "S2", "ops": ring() }]);
    let given = video.edit(given).await;
    assert!(given.ok, "{}", given.text);
    let again = video.edit(storyboard(None)).await;
    assert!(again.ok, "{}", again.text);
    let asked = video.ask().await;
    assert_eq!(asked.data["status"], "waiting_for_you", "{}", asked.text);
}

#[tokio::test]
async fn the_persons_change_keeps_the_question_waiting_and_is_one_step_of_undo() {
    let video = Video::new("film-person").await;
    assert!(video.edit(storyboard(Some(ring()))).await.ok);
    let asked = video.ask().await;
    assert_eq!(asked.data["status"], "waiting_for_you", "{}", asked.text);
    let waits = async |shots: &[&str]| {
        let (rev, doc) = video.saved().await;
        let mut state = video.state().await;
        let settings = video.svc.dashboard_state().settings();
        let work = crate::stops::work_print(&doc);
        crate::stops::settle_waiting(&mut state, &settings, Some(&doc), rev, Some(&work));
        let round = state.stops.last().expect("a question").clone();
        assert_eq!(
            (&round["status"], &round["rev"]),
            (&json!("waiting"), &json!(rev))
        );
        let ids: Vec<&str> = doc
            .board
            .as_ref()
            .unwrap()
            .shots
            .iter()
            .map(|s| &*s.id)
            .collect();
        assert_eq!((ids.as_slice(), &round["shown"]), (shots, &json!(shots)));
    };

    use_version(&video.svc, &video.id, "S2", 'B').await.unwrap();
    waits(&["S1", "S2", "S3"]).await;
    let shot = &video.film().await.shots[1];
    assert_eq!(
        (shot.name.as_str(), shot.versions[1].name.as_str()),
        ("Quiet bell", "The bell rings")
    );
    use_version(&video.svc, &video.id, "S2", 'B').await.unwrap();
    assert!(
        layers(&video.film().await.document)
            .iter()
            .any(|l| l.0 == "board-S2-ring")
    );

    remove_shot(&video.svc, &video.id, "S1").await.unwrap();
    waits(&["S2", "S3"]).await;
    let film = video.film().await;
    assert_eq!((film.shots[0].from, film.shots[0].to), (0.0, 6.0));
    // The ring still comes half a second into its shot.
    let light = layers(&film.document)
        .into_iter()
        .find(|l| l.0 == "board-S2-ring");
    assert_eq!(light.expect("ring").1, 0.5);
    let told = video.state().await.inbox;
    let last = told.last().unwrap()["text"].as_str().unwrap();
    assert!(
        last.contains("shot 1 \"Night\" was taken out") && last.contains("C1 still waits"),
        "{last}"
    );

    let undone = json!({ "action": "undo" });
    let undone = video.call("desktop", ToolVerb::History, undone).await;
    assert!(undone.ok, "{}", undone.text);
    waits(&["S1", "S2", "S3"]).await;

    // Approved, the person's own change is approved with it; the agent's is not.
    let yes = json!({ "action": "approve", "id": asked.data["id"] });
    let yes = video.call("desktop", ToolVerb::Notes, yes).await;
    assert!(yes.ok, "{}", yes.text);
    let approval = async || video.state().await.boards.last().expect("approved").clone();
    use_version(&video.svc, &video.id, "S2", 'B').await.unwrap();
    let kept = approval().await;
    assert!(kept["lapsed"].is_null(), "{kept}");
    assert_eq!(kept["copy"]["shots"][1]["name"], "Quiet bell");
    let other = json!([{ "op": "board", "shot": "S2", "ops": ring() }]);
    assert!(video.edit(other).await.ok);
    assert_eq!(
        approval().await["lapsed"]["why"],
        json!(["shot 2 effect changed"])
    );
}

#[test]
fn a_shot_goes_only_when_its_neighbors_can_fill_its_time() {
    let shot = |id: &str, cue: f64, at: f64| {
        json!({ "id": id, "cue": cue, "dur": 2.0, "pacing": "free", "media": "/api/media/a.mp4",
            "in": at, "crop": "whole", "subject": "none", "follow": "steady", "text": "none",
            "sound": "none", "why": "w" })
    };
    let shots = [
        shot("S1", 0.0, 1.0),
        shot("S2", 2.0, 0.0),
        shot("S3", 4.0, 5.0),
    ];
    let board: Board = serde_json::from_value(json!({ "rev": 1, "music": "none", "shots": shots }))
        .expect("board");
    let room = |after: f64, before: f64| {
        move |shot: &BoardShot| {
            let first = shot.id == "S1";
            let (after, before) = if first { (after, 0.0) } else { (0.0, before) };
            Room {
                before,
                after,
                before_cut: before,
                after_cut: after,
            }
        }
    };
    let times = |board: &Board| -> Vec<(f64, f64, BoardInPoint)> {
        (board.shots.iter())
            .map(|s| (s.cue, s.dur, s.in_point.clone()))
            .collect()
    };
    let (next, _) = without_shot(&board, "S2", &room(1.5, 3.0)).expect("room for both");
    assert_eq!(
        times(&next),
        [
            (0.0, 3.5, BoardInPoint::Seconds(1.0)),
            (3.5, 2.5, BoardInPoint::Seconds(4.5))
        ]
    );
    let refused = without_shot(&board, "S2", &room(1.0, 0.5)).expect_err("too short");
    let why = |name: &str, between| Refused::NoFill {
        name: name.to_string(),
        seconds: 2.0,
        between,
    };
    assert_eq!(refused, why("Shot 2", true));
    let refused = without_shot(&board, "S3", &room(1.0, 0.5)).expect_err("one clip beside it");
    assert_eq!(refused, why("Shot 3", false));
    let endless = |_: &BoardShot| Room::ENDLESS;
    // A shot with its own effect starts earlier as a whole, or stays.
    let mut own = board.clone();
    let effect = |at: f64| json!([{ "op": "keep_line", "layer": "board-S3", "from": at }]);
    own.shots[2].ops = serde_json::from_value(effect(4.5)).unwrap();
    let whole = |shot: &BoardShot| match shot.id.as_str() {
        "S3" => Room::ENDLESS,
        _ => room(0.0, 0.0)(shot),
    };
    let (next, _) = without_shot(&own, "S2", &whole).expect("room at its end");
    assert_eq!(times(&next)[1], (2.0, 4.0, BoardInPoint::Seconds(5.0)));
    assert_eq!(json!(next.shots[1].ops), effect(2.5));
    own.shots[2].ops = Some(vec![json!({ "op": "fit_music" })]);
    let refused = without_shot(&own, "S2", &whole).expect_err("timed to the song");
    let stays = |name: &str, next: &str| Refused::NextStays {
        name: name.to_string(),
        next: next.to_string(),
    };
    assert_eq!(refused, stays("Shot 2", "Shot 3"));
    // A version without an effect, an empty list, does not hold its shot in place.
    let mut plain = board.clone();
    plain.shots[1].alts = serde_json::from_value(json!([{ "ops": [], "why": "w" }])).unwrap();
    without_shot(&plain, "S1", &room(0.0, 3.0)).expect("the clip starts earlier");
    // What a version nobody uses says about the shot that goes is about the one before it too.
    let mut points = board.clone();
    let light = |on: &str| json!([{ "op": "keep_line", "layer": format!("board-{on}-text") }]);
    let words = |until: &str| {
        json!({ "text": "Stay", "family": "Inter", "weight": 700, "size": 60.0, "y": 78.0,
            "fill": "#ffffff", "until": until })
    };
    let version = |on: &str| {
        let alts = json!([{ "text": words(on), "ops": light(on), "why": "w" }]);
        serde_json::from_value::<Vec<BoardAlt>>(alts).unwrap()
    };
    points.shots[0].alts = version("S2");
    let (next, _) = without_shot(&points, "S2", &endless).expect("room");
    assert_eq!(next.shots[0].alts, version("S1"));
    let (one, _) = without_shot(&board, "S1", &endless).expect("the second starts first");
    let (one, _) = without_shot(&one, "S3", &endless).expect("one is left");
    let refused = without_shot(&one, "S2", &endless).expect_err("the only one");
    assert!(matches!(refused, Refused::OnlyShot { .. }));
}

/// A shot with three clips to choose from: B says only what is different, C has no clip.
fn three_versions(ops: Value) -> Board {
    let shot = json!({ "id": "S2", "name": "Open sea", "cue": 3.0, "dur": 3.0, "pacing": "free",
        "media": "/api/media/sea.mp4", "in": 1.0, "crop": [10.0, 0.0, 50.0, 100.0],
        "subject": { "what": "the boat", "boxes": [[20.0, 30.0, 10.0, 10.0]] }, "follow": "track",
        "text": { "text": "Stay", "family": "Inter", "weight": 700, "size": 60.0, "y": 78.0,
            "fill": "#ffffff", "until": "S3" },
        "sound": { "keep": "all" }, "move": { "none": "a quiet hold" }, "why": "wide",
        "speed": 0.5, "lift": true, "ops": ops, "alts": [
            { "name": "Same sea, later", "in": 2.4, "why": "calmer" },
            { "name": "Only words", "media": "none", "text": "none", "ops": [], "why": "bold" }] });
    let mut first = shot.clone();
    first["id"] = json!("S1");
    first["cue"] = json!(0.0);
    for own in ["ops", "alts"] {
        first.as_object_mut().unwrap().remove(own);
    }
    let shots = json!([first, shot]);
    serde_json::from_value(json!({ "rev": 1, "music": "none", "shots": shots })).expect("board")
}

#[test]
fn every_version_shows_what_it_showed_before_another_was_used() {
    let shows = |board: &Board, letter: char| {
        let mut shot = with_version(board, "S2", letter).unwrap().shots.remove(1);
        shot.alts.clear();
        shot
    };
    for ops in [ring(), json!(null)] {
        let start = three_versions(ops);
        let [sea, later, words] = ['A', 'B', 'C'].map(|letter| shows(&start, letter));
        assert_eq!(
            (later.media.as_str(), later.ops.is_some()),
            ("/api/media/sea.mp4", sea.ops.is_some())
        );

        let used = with_version(&start, "S2", 'C').unwrap();
        let now = ['A', 'B', 'C'].map(|letter| shows(&used, letter));
        assert_eq!(now, [words.clone(), later.clone(), sea.clone()]);
        let back = with_version(&used, "S2", 'C').unwrap();
        let now = ['A', 'B', 'C'].map(|letter| shows(&back, letter));
        assert_eq!(now, [sea, later, words]);
        // What stands on the cards is what each shows.
        assert_eq!(
            versions_of(&back.shots[1], 2),
            versions_of(&start.shots[1], 2)
        );

        // The words alone have no effect to move, so the shot before them can go.
        let room = |_: &BoardShot| Room {
            after: 0.0,
            after_cut: 0.0,
            ..Room::ENDLESS
        };
        let gone = without_shot(&used, "S1", &room);
        assert_eq!(gone.is_ok(), start.shots[1].ops.is_none(), "{gone:?}");
    }
}

#[test]
fn an_effect_moves_with_its_shot_and_only_its_seconds_of_the_video_do() {
    let shot = |ops: Value| -> BoardShot {
        serde_json::from_value(
            json!({ "id": "S1", "cue": 6.0, "dur": 2.0, "pacing": "free",
            "media": "none", "in": "none", "crop": "none", "subject": "none", "follow": "none",
            "text": "none", "sound": "none", "why": "w", "ops": ops }),
        )
        .expect("shot")
    };
    let moved = |ops: Value| {
        let mut shot = shot(ops);
        crate::board_op::move_effects(&mut shot, -1.0).map(|()| json!(shot.ops))
    };
    let ops = |at: f64, cue: &str| {
        json!([
            { "op": "keep_line", "layer": "a", "from": at, "to": at + 1.0 },
            { "op": "cut_out", "layer": "a", "time": 6.0, "drop": [{ "point": [1, 6], "from": at }] },
            { "op": "stand", "layer": "a", "at": [6, 6] },
            { "op": "track", "layer": "a", "at": 6.0, "point": [6, 6] },
            { "op": "move", "name": "status-line", "at": at, "lines": [{ "text": "x", "at": at }] },
            { "op": "add_layer", "layerType": "group", "start": at,
                "children": [{ "layerType": "text", "start": at }] },
            { "op": "place_sounds", "at": [at, cue] },
        ])
    };
    assert_eq!(moved(ops(6.0, "cue:drop")).unwrap(), ops(5.0, "cue:drop"));
    for song in ["fit_music", "add_captions"] {
        let refused = moved(json!([{ "op": song, "layer": "a", "from": 6.0 }]));
        assert_eq!(refused.unwrap_err(), song);
    }
}

/// A dark picture with `bright` drawn on it, in the video's library: its src.
async fn picture(video: &Video, name: &str, bright: &str) -> String {
    let file = video._ws.dir.join(format!("{name}.svg"));
    let drawn = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="1280" height="720"><rect width="1280" height="720" fill="#101820"/>{bright}</svg>"##
    );
    std::fs::write(&file, drawn).expect("svg");
    let owner = Some(video.id.clone());
    let made = crate::media_import::import_for_project(&video.svc, &file, None, owner).await;
    made.expect("import").record.src.expect("a src")
}

/// Bright and dark stripes from `top` down: neither light nor dark words read on them.
fn stripes(top: usize) -> String {
    let stripe =
        |x: usize| format!(r##"<rect x="{x}" y="{top}" width="20" height="720" fill="#fff"/>"##);
    (0..1280).step_by(40).map(stripe).collect()
}

const REFLECTION: &str = r##"<rect y="480" width="1280" height="160" fill="#f4f6f8"/>"##;

/// Three shots of 3 s on `media`; `second` changes the one in the middle.
fn on_pictures(media: &str, second: Value) -> Value {
    let shot = |id: &str, cue: usize| {
        json!({ "id": id, "cue": cue, "dur": 3, "media": media, "name": format!("Sea {id}"),
            "text": { "text": "Stay a little longer", "fill": "#F5F3EE", "size": 60, "y": 78 },
            "why": "one quiet look", "move": { "none": "one long quiet hold" } })
    };
    let mut shots = json!([shot("S1", 0), shot("S2", 3), shot("S3", 6)]);
    for (key, value) in second.as_object().expect("fields") {
        shots[1][key] = value.clone();
    }
    json!([{ "op": "board", "music": "none", "shots": shots }])
}

#[tokio::test]
async fn words_that_cannot_be_read_are_repaired_before_the_question() {
    // What the repair changes, in the shot and in a version alone: a color first, then another
    // place, then a darker shot. Never a box.
    for (bright, version, changes) in [
        (REFLECTION.to_string(), None, "fill"),
        (stripes(400), None, "y"),
        (stripes(0), None, "addOps"),
        (REFLECTION.to_string(), Some("C"), "fill"),
        (stripes(0), Some("C"), "addOps"),
    ] {
        let video = Video::new("film-words").await;
        let calm = picture(&video, "calm", "").await;
        let sea = picture(&video, "sea", &bright).await;
        let second = match version {
            None => json!({ "media": sea }),
            Some(_) => json!({ "alts": [{ "name": "Same sea", "why": "as it is" },
                { "name": "Bright sea", "media": sea, "why": "brighter" }] }),
        };
        let saved = video.edit(on_pictures(&calm, second)).await;
        assert!(saved.ok, "{}", saved.text);
        let refused = video.ask().await;
        let said = &refused.text;
        assert_eq!(
            refused.error_code.as_deref(),
            Some("words_unreadable"),
            "{said}"
        );
        assert!(
            said.contains("2 \"Sea S2\" (S2)") && said.contains("it needs 3:1"),
            "{said}"
        );
        assert!(!said.contains("(S1)") && !said.contains("(S3)"), "{said}");
        let fix = refused.data["fix"].clone();
        assert_eq!(fix.as_array().map(Vec::len), Some(1), "{said}");
        assert_eq!(fix[0]["version"].as_str(), version, "{said}");
        assert!(
            !fix[0][changes].is_null() || !fix[0]["text"][changes].is_null(),
            "{said}"
        );
        assert!(!fix.to_string().contains("add_layer"), "{said}");

        let fixed = video.edit(fix).await;
        assert!(fixed.ok, "{}", fixed.text);
        let asked = video.ask().await;
        assert_eq!(asked.data["status"], "waiting_for_you", "{}", asked.text);
        // A darker picture is not something the person would call an effect.
        assert_eq!(video.film().await.shots[1].effect, "");
    }
}

#[tokio::test]
async fn words_without_a_color_get_the_one_that_reads_behind_them() {
    let video = Video::new("film-color").await;
    let calm = picture(&video, "calm", "").await;
    let reflection = picture(&video, "reflection", REFLECTION).await;
    let words = json!({ "text": "Stay a little longer", "y": 78 });
    let open = json!({ "text": words, "media": reflection,
        "alts": [{ "name": "Calm sea", "media": calm, "why": "darker" }] });
    let board = on_pictures(&calm, open);
    assert!(video.edit(board.clone()).await.ok);
    let (_, saved) = video.saved().await;
    let shot = &saved.board.as_ref().expect("board").shots[1];
    let fill = |text: &BoardText| match text {
        BoardText::Spec(text) => text.fill.clone(),
        BoardText::None(_) => String::new(),
    };
    // The picture is dark as a whole and bright behind the words; its other version is not.
    assert_eq!(fill(&shot.text), "#141418");
    assert_eq!(
        shot.alts[0].text.as_ref().map(fill).as_deref(),
        Some("#F5F3EE")
    );
    let again = video.edit(board).await;
    assert!(again.text.contains("no change"), "{}", again.text);
    let asked = video.ask().await;
    assert_eq!(asked.data["status"], "waiting_for_you", "{}", asked.text);
}

#[tokio::test]
async fn one_shot_or_version_takes_new_words_place_and_color() {
    let video = Video::new("film-one-shot").await;
    let calm = picture(&video, "calm", "").await;
    let text = json!({ "text": "Stay", "fill": "#ffffff", "y": 78,
        "more": [{ "text": "a little longer", "size": 60, "y": 88 }] });
    let second = json!({ "text": text, "alts": [{ "name": "Other", "in": "none", "why": "b" }] });
    assert!(video.edit(on_pictures(&calm, second)).await.ok);
    let change = |fields: Value| {
        let mut op = json!({ "op": "board", "shot": "S2" });
        for (key, value) in fields.as_object().expect("fields") {
            op[key] = value.clone();
        }
        json!([op])
    };
    let low = change(json!({ "text": { "line": 2, "y": 60, "fill": "#ff0" } }));
    assert!(video.edit(low).await.ok);
    let place = |text: &BoardText| match text {
        BoardText::Spec(text) => {
            let more = &text.more.as_ref().expect("a second text")[0];
            (text.y, text.fill.clone(), more.y, more.fill.clone())
        }
        BoardText::None(_) => panic!("no words"),
    };
    let white = "#ffffff".to_string();
    let shot = video.saved().await.1.board.as_ref().expect("board").shots[1].clone();
    assert_eq!(
        place(&shot.text),
        (78.0, white.clone(), 60.0, "#ffff00".to_string())
    );
    // The version was measured with the words it had, so it keeps them.
    let kept = shot.alts[0].text.as_ref().map(place);
    assert_eq!(kept, Some((78.0, white.clone(), 88.0, white)));
    for (wrong, says) in [
        (
            json!({ "version": "C", "text": { "y": 20 } }),
            "has version A, B",
        ),
        (
            json!({ "text": { "text": "Go" } }),
            "need the whole storyboard",
        ),
        (json!({ "text": { "line": 3, "y": 20 } }), "no text 3"),
    ] {
        let refused = video.edit(change(wrong)).await;
        assert!(
            !refused.ok && refused.text.contains(says),
            "{}",
            refused.text
        );
    }
}
