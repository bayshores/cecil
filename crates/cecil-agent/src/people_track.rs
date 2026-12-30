//! `track {layer, people}`: everyone who matters in a clip, each followed as a track of their own.
//!
//! The cecil-cutout helper (`--people`) finds heads with Apple Vision and follows each person with
//! EdgeTAM (the model `cut_out {points}` uses), so two people who cross keep their own tracks. That
//! takes a while: it goes on in the background, a call past its wait says so, and the same call
//! again gets the finished answer, which is kept on disk.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use cecil_anim::playback::{MediaPlaybackRange, media_frame_state};
use cecil_schema::{Document, Layer, Scene, SceneTrack};
use serde_json::{Value, json};
use tokio::process::Command;
use tokio::sync::watch;

use crate::AgentService;
use crate::cutout_follow::FOLLOWER;
use crate::file_cache::{cache_key, file_stamp, prune};
use crate::reach_ops::Reached;
use crate::track_op::{
    MAX_CACHED_TRACKS, cutout_helper, decode_command, file_box_at, finished, keep_track, label,
    low_runs, round, scene_of, subject_on_scene, track_size,
};

/// The most people one track follows, and how many `people: true` takes.
const MOST: u64 = 12;
const USUAL: u64 = 8;
/// Pictures a second: enough for a walk or a dance, as each one costs time for each person.
const FPS: f64 = 10.0;
const MAX_SECONDS: f64 = 30.0;
/// Where a person's track keeps the head's box in the file at its `at`, in shares of the picture.
const HEAD: &str = "personHead";
/// Raise it when the helper answers the same clip differently.
const FORMAT: u32 = 1;
/// How long a call waits before it answers "still being followed".
const WAIT: Duration = Duration::from_secs(50);

/// Everyone followed: each one's rows `[file second, x, y, w, h, confidence]` of the head, in shares
/// of the picture.
pub(crate) type People = Vec<Vec<[f64; 6]>>;
type Answer = Result<Arc<People>, String>;
/// When it began, and where its answer comes.
type Running = (Instant, watch::Receiver<Option<Answer>>);

/// The clips being followed, by the key of their answer: a call sent again joins the one running.
static RUNNING: LazyLock<Mutex<HashMap<String, Running>>> = LazyLock::new(Default::default);
/// One at a time: two share the graphics chip and both take twice as long.
static TURN: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

/// What to say on a Mac too old for this, where a newer cecil.app would not help.
pub(crate) fn old_mac(version: &str) -> Option<String> {
    let major: u32 = version.split('.').next()?.parse().ok()?;
    (major < 15).then(|| {
        format!(
            "Following people needs macOS 15 or newer, and this Mac has {version}. track {{at, point}} follows one person here."
        )
    })
}

/// The op's `people`: how many at most.
pub(crate) fn asked(op: &Value) -> Result<Option<u64>, String> {
    match op.get("people") {
        None | Some(Value::Null | Value::Bool(false)) => Ok(None),
        Some(Value::Bool(true)) => Ok(Some(USUAL)),
        Some(n) => match n.as_u64().filter(|n| (1..=MOST).contains(n)) {
            Some(n) => Ok(Some(n)),
            None => Err(format!(
                "track people is true (up to {USUAL}) or the most people to follow, 1 to {MOST}."
            )),
        },
    }
}

/// Follows everyone in file seconds `from` to `to`, or says how far it is.
pub(crate) async fn follow(
    svc: &AgentService,
    name: &str,
    file: PathBuf,
    video: (u32, u32),
    [from, to]: [f64; 2],
    most: u64,
) -> Result<Arc<People>, String> {
    if to - from > MAX_SECONDS {
        return Err(format!(
            "People are followed for at most {MAX_SECONDS} s of a clip, and \"{name}\" plays {} s: split it and track the part that carries tags.",
            round(to - from, 1)
        ));
    }
    let (helper, info) = cutout_helper(svc, "Following people", "people")?;
    crate::local_models::ready(&FOLLOWER, svc.config())
        .await
        .map_err(|e| e.words(FOLLOWER.name))?;
    let (bytes, modified) = file_stamp(&file);
    let key = cache_key(&json!({
        "people": FORMAT, "file": [bytes, modified.to_string()], "from": round(from, 3),
        "to": round(to, 3), "most": most, "macOS": info.mac_os.split('.').next(),
    }));
    let dir = svc.config().data_dir.join("cache").join("tracks");
    let kept = dir.join(format!("{key}.json"));
    if let Some(people) = (std::fs::read_to_string(&kept).ok())
        .and_then(|text| serde_json::from_str::<People>(&text).ok())
    {
        return Ok(Arc::new(people));
    }
    let models = FOLLOWER.home(&svc.config().data_dir);
    let (began, mut told) = {
        let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(found) = running.get(&key) {
            found.clone()
        } else {
            let (tell, told) = watch::channel(None);
            running.insert(key.clone(), (Instant::now(), told.clone()));
            crate::background::spawn(async move {
                let _turn = TURN.acquire().await;
                let work = async {
                    let people = run(&helper, &models, &file, video, [from, to], most).await?;
                    let _ = std::fs::create_dir_all(&dir);
                    // Followed again next time when it cannot be kept.
                    let _ = cecil_store::atomic::write_atomic_fast(
                        &kept,
                        json!(people).to_string().as_bytes(),
                        cecil_store::atomic::FILE_MODE,
                    );
                    prune(&dir, MAX_CACHED_TRACKS);
                    Ok(Arc::new(people))
                };
                let made = work.await;
                let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
                running.remove(&key);
                let _ = tell.send(Some(made));
            });
            (Instant::now(), told)
        }
    };
    let wait = crate::background::patience(WAIT);
    match tokio::time::timeout(wait, told.wait_for(Option::is_some)).await {
        Ok(Ok(answer)) => answer.clone().unwrap_or_else(|| Err("nothing".into())),
        Ok(Err(_)) => Err("Following the people stopped before it was finished.".into()),
        Err(_) => Err(format!(
            "the people of \"{name}\" are still being followed ({} s so far; a second of film takes about 3 s, and 3 more for each person); nothing was changed. Send the same edit again in half a minute: it goes on, and the finished answer is kept.",
            began.elapsed().as_secs()
        )),
    }
}

async fn run(
    helper: &Path,
    models: &Path,
    file: &Path,
    video: (u32, u32),
    [from, to]: [f64; 2],
    most: u64,
) -> Result<People, String> {
    let size = track_size(video.0, video.1);
    let frames = (((to - from) * FPS).round() as usize + 1).max(1);
    let mut decode = decode_command(file, from, frames, FPS, size);
    decode.arg("pipe:1");
    let mut decode = Command::from(decode)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("FFmpeg did not start: {e}"))?;
    let pipe = decode.stdout.take().ok_or("FFmpeg gave no output.")?;
    let pipe: Stdio = pipe.try_into().map_err(|e| format!("FFmpeg: {e}"))?;
    let answered = Command::new(helper)
        .args(["--people", "--width", &size.0.to_string()])
        .args(["--height", &size.1.to_string()])
        .args(["--fps", &FPS.to_string(), "--most", &most.to_string()])
        .arg("--models")
        .arg(models)
        .stdin(pipe)
        .kill_on_drop(true)
        .output();
    // Twice what it takes: past that it hangs, and the next clip waits for it. Both stop then.
    let limit = Duration::from_secs_f64(120.0 + (to - from) * 6.0 * (most as f64 + 1.0));
    let both = async { tokio::join!(answered, decode.wait_with_output()) };
    let (answered, decoded) = tokio::time::timeout(limit, both).await.map_err(|_| {
        format!(
            "Following the people took longer than {} minutes and was stopped. Track a shorter part, or fewer people (people: 3).",
            limit.as_secs() / 60
        )
    })?;
    let answered = answered.map_err(|e| format!("The cecil-cutout helper did not start: {e}"))?;
    let answer = finished(answered, "cecil-cutout --people")?;
    finished(decoded.map_err(|e| e.to_string())?, "FFmpeg")?;
    let found: Value = serde_json::from_slice(&answer)
        .map_err(|_| "The cecil-cutout helper did not answer --people.".to_string())?;
    let people: Vec<Vec<[f64; 5]>> =
        serde_json::from_value(found["people"].clone()).map_err(|e| e.to_string())?;
    let row = |(i, [x, y, w, h, c]): (usize, &[f64; 5])| {
        [round(from + i as f64 / FPS, 3), *x, *y, *w, *h, *c]
    };
    Ok((people.iter())
        .map(|rows| rows.iter().enumerate().map(row).collect())
        .collect())
}

/// The number of a track named "<base> <number>".
fn number(name: &str, base: &str) -> Option<usize> {
    name.strip_prefix(base)?.strip_prefix(' ')?.parse().ok()
}

/// The word before the numbers: the one asked for, else the one this clip's people have, else
/// "person". Another clip's people keep their names, as their tags follow those.
fn base_name(scene: &Scene, layer: &Layer, asked: Option<&str>) -> Result<String, String> {
    let tracks = || scene.tracks.iter().flatten();
    let own = |t: &&SceneTrack| t.layer_id.as_deref() == Some(&*layer.id);
    let taken = |base: &str| tracks().any(|t| !own(&t) && number(&t.name, base).is_some());
    if let Some(base) = asked.filter(|n| !n.is_empty()) {
        if taken(base) {
            return Err(format!(
                "\"{base} 1\" is a track of another clip, and what is pinned to it would move over: give another name."
            ));
        }
        return Ok(base.to_string());
    }
    let mut earlier = tracks().filter(own).filter(|t| t.extra.contains_key(HEAD));
    if let Some((base, _)) = earlier.find_map(|t| t.name.rsplit_once(' ')) {
        return Ok(base.to_string());
    }
    let clip = format!("{} person", label(layer));
    let more = (2..).map(|n| format!("{clip} {n} person"));
    let mut names = ["person".to_string(), clip.clone()].into_iter().chain(more);
    Ok(names.find(|base| !taken(base)).unwrap_or(clip))
}

/// The number each person has: the one of an earlier look at the same clip for whoever stands where
/// that one stood, so a tag stays with its person, and free ones for the others, in their order.
fn numbers(
    people: &[&Vec<[f64; 6]>],
    earlier: &[SceneTrack],
    base: &str,
    held: &[usize],
) -> Vec<usize> {
    let mut near: Vec<(f64, usize, usize)> = Vec::new();
    for track in earlier {
        let head = track.extra.get(HEAD).cloned();
        let head = head.and_then(|v| serde_json::from_value::<[f64; 4]>(v).ok());
        let (Some(n), Some(at), Some([x, y, w, h])) = (number(&track.name, base), track.at, head)
        else {
            continue;
        };
        for (i, rows) in people.iter().enumerate() {
            let [_, x1, y1, w1, h1, sure] = file_box_at(rows, at);
            let away = |a: f64, b: f64, size: f64| (a - b).abs() / size.max(0.001);
            let off = away(x + w / 2.0, x1 + w1 / 2.0, w).max(away(y + h / 2.0, y1 + h1 / 2.0, h));
            if sure >= 0.5 && off < 0.75 {
                near.push((off, i, n));
            }
        }
    }
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut own: Vec<Option<usize>> = vec![None; people.len()];
    for (_, i, n) in near {
        if own[i].is_none() && !own.contains(&Some(n)) {
            own[i] = Some(n);
        }
    }
    let taken: Vec<usize> = own.iter().flatten().chain(held).copied().collect();
    let mut free = (1..).filter(|n| !taken.contains(n));
    (own.into_iter())
        .map(|n| n.or_else(|| free.next()).unwrap_or(0))
        .collect()
}

/// Places the people on the scene, each as a track: "<name> 1" is the leftmost at the moment most
/// of them show, and whoever is not there then follows. Followed again, each keeps their name.
pub(crate) fn keep(
    mut document: Document,
    op: &Value,
    index: usize,
    source: (f64, f64),
    range: &MediaPlaybackRange,
    people: &People,
) -> Result<Reached, String> {
    let scene = scene_of(&mut document, op)?;
    let layer = scene.layers[index].clone();
    if people.is_empty() {
        return Err(format!(
            "No one stands out in \"{}\" whose head could be followed: people far away or cut off at the head are left out. track {{at, point}} follows any one thing.",
            label(&layer)
        ));
    }
    let seen = |rows: &[[f64; 6]], i: usize| rows.get(i).is_some_and(|r| r[5] >= 0.5);
    let looks = people.iter().map(Vec::len).max().unwrap_or(0);
    let together = |i: &usize| people.iter().filter(|rows| seen(rows, *i)).count();
    // The first of the best moments.
    let best = (0..looks).rev().max_by_key(together).unwrap_or(0);
    let mut order: Vec<&Vec<[f64; 6]>> = people.iter().collect();
    order.sort_by(|a, b| {
        let place = |rows: &[[f64; 6]]| (!seen(rows, best), rows.get(best).map_or(0.0, |r| r[1]));
        let ((a_gone, a_x), (b_gone, b_x)) = (place(a), place(b));
        a_gone.cmp(&b_gone).then(a_x.total_cmp(&b_x))
    });
    let base = base_name(scene, &layer, op.get("name").and_then(Value::as_str))?;
    let source_at = |t: f64| media_frame_state(&layer, t).source_time;
    let count = ((range.end - range.start) * FPS).floor() as usize + 1;
    // People of an earlier look at this layer that nothing is pinned to.
    let pinned: Vec<String> = (scene.layers.iter())
        .filter_map(|l| Some(l.pin.as_ref()?.track.clone()))
        .collect();
    let old =
        |t: &SceneTrack| t.extra.contains_key(HEAD) && t.layer_id.as_deref() == Some(&*layer.id);
    let tracks = scene.tracks.iter().flatten();
    let earlier: Vec<SceneTrack> = (tracks
        .filter(|t| old(t) && t.src.as_ref() == Some(&layer.src)))
    .cloned()
    .collect();
    let held: Vec<usize> = pinned.iter().filter_map(|n| number(n, &base)).collect();
    let numbers = numbers(&order, &earlier, &base, &held);
    if let Some(tracks) = &mut scene.tracks {
        tracks.retain(|t| !old(t) || pinned.contains(&t.name));
    }
    let (mut told, mut moved) = (Vec::new(), Vec::new());
    for (rows, n) in order.iter().zip(&numbers) {
        let name = format!("{base} {n}");
        let samples: Vec<[f64; 6]> = (0..count)
            .filter_map(|i| {
                let t = range.start + i as f64 / FPS;
                let [_, x, y, w, h, sure] = file_box_at(rows, source_at(t));
                let share = [x, y, w, h].map(|v| v * 100.0);
                let [x0, y0, x1, y1] = subject_on_scene(scene, &layer, t, share, source)?;
                let at = [(x0 + x1) / 2.0, (y0 + y1) / 2.0, x1 - x0, y1 - y0];
                let [cx, cy, w, h] = at.map(|v| round(v, 1));
                Some([round(t, 3), cx, cy, w, h, round(sure, 2)])
            })
            .collect();
        if samples.is_empty() {
            return Err(format!("\"{}\" has no size on the scene.", label(&layer)));
        }
        let clear = if seen(rows, best) {
            best
        } else {
            (0..rows.len()).find(|i| seen(rows, *i)).unwrap_or(0)
        };
        let [second, x, y, w, h, _] = rows[clear];
        let away = low_runs(&samples, 0.3);
        told.push(format!(
            "\"{name}\" head at [{}, {}] at {second} s{}",
            round((x + w / 2.0) * 100.0, 0),
            round((y + h / 2.0) * 100.0, 0),
            if away.is_empty() {
                String::new()
            } else {
                format!(" (hidden or away {})", away.join(", "))
            }
        ));
        moved.extend(keep_track(
            scene,
            SceneTrack {
                name,
                layer_id: Some(layer.id.clone()),
                src: Some(layer.src.clone()),
                at: Some(second),
                samples,
                surface: None,
                page: None,
                camera: None,
                extra: [(HEAD.to_string(), json!([x, y, w, h]))].into(),
            },
        )?);
    }
    let mut note = format!(
        "track: {} followed, one track each, left to right ([x, y] in % of the source frame, file seconds): {}; pin {{layer, to:\"{base} {}\", above:true}} makes a name tag; see who is who with look {{mode:\"source\", layer, t}}",
        match order.len() {
            1 => "1 person".to_string(),
            n => format!("{n} people"),
        },
        told.join(", "),
        numbers[0]
    );
    let gone = |n: &&usize| !numbers.contains(n);
    let gone: Vec<String> = (held.iter().filter(gone))
        .map(|n| format!("\"{base} {n}\""))
        .collect();
    if !gone.is_empty() {
        note.push_str(&format!(
            "; {} not found this time: what is pinned there keeps its earlier path",
            gone.join(", ")
        ));
    }
    if !moved.is_empty() {
        note.push_str(&format!("; pinned {} follow them", moved.join(", ")));
    }
    Ok(Reached {
        document,
        notes: vec![note],
    })
}

#[cfg(test)]
mod tests {
    use cecil_anim::playback::media_playback_range;
    use cecil_schema::{LayerType, create_document, create_layer};

    use super::*;

    /// Two people found the wrong way round, and one who comes later: named left to right, kept as
    /// tracks on the scene; a new look replaces them and moves the tag pinned to one.
    #[test]
    fn people_become_tracks_named_from_the_left() {
        let mut doc = create_document();
        let scene = &mut doc.scenes[0];
        (scene.width, scene.height, scene.duration) = (1000.0, 500.0, 2.0);
        let mut clip = create_layer(LayerType::Video);
        (clip.x, clip.y, clip.width, clip.height) = (0.0, 0.0, 1000.0, 500.0);
        let scene_clip = clip.clone();
        let mut tag = create_layer(LayerType::Rectangle);
        tag.name = "Sara".into();
        let tag_id = tag.id.clone();
        scene.layers = vec![clip, tag];
        let scene_id = scene.id.clone();
        let line = |x: f64, seen: std::ops::Range<usize>| -> Vec<[f64; 6]> {
            let sure = |i: usize| f64::from(u8::from(seen.contains(&i)));
            let row = |i: usize| [i as f64 / FPS, x, 0.2, 0.1, 0.2, sure(i)];
            (0..21).map(row).collect()
        };
        let people = vec![line(0.7, 0..21), line(0.1, 0..21), line(0.4, 15..21)];
        let op = json!({ "sceneId": scene_id, "people": true });
        let range = media_playback_range(&scene_clip, 2.0).expect("it plays");
        let done = |doc: Document, people: &People| {
            keep(doc, &op, 0, (1000.0, 500.0), &range, people).expect("kept")
        };
        let first = done(doc, &people);
        let said = &first.notes[0];
        assert!(
            said.contains("3 people") && said.contains("\"person 1\" head at [15, 30]"),
            "{said}"
        );
        let tracks = first.document.scenes[0].tracks.clone().expect("tracks");
        let middles: Vec<f64> = tracks.iter().map(|t| t.samples[20][1]).collect();
        assert_eq!(middles, [150.0, 450.0, 750.0], "everyone shows at the end");
        assert_eq!(tracks[1].samples[3][5], 0.0, "not there yet");

        let pin =
            json!({ "sceneId": scene_id, "layerId": tag_id, "to": "person 2", "above": true });
        let mut grown = pin.clone();
        grown["scale"] = json!(true);
        assert!(
            crate::track_op::pin(&first.document, &grown).is_err(),
            "it keeps its size"
        );
        let pinned = crate::track_op::pin(&first.document, &pin)
            .expect("pinned")
            .document;
        let fewer = vec![line(0.2, 0..21)];
        let again = done(pinned, &fewer);
        let names: Vec<_> = (again.document.scenes[0].tracks.iter().flatten())
            .map(|t| t.name.clone())
            .collect();
        assert_eq!(
            names,
            ["person 2", "person 1"],
            "the one a tag needs stays, the others go"
        );
        let back = done(again.document, &people);
        assert!(back.notes[0].contains("pinned \"Sara\""));

        // Someone comes in on the left: everyone else keeps their name, so Sara's tag stays hers.
        let more = vec![
            line(0.7, 0..21),
            line(0.0, 0..21),
            line(0.1, 0..21),
            line(0.4, 0..21),
        ];
        let joined = done(back.document, &more).document;
        let middle = |doc: &Document, name: &str| {
            let mut tracks = doc.scenes[0].tracks.iter().flatten();
            tracks.find(|t| t.name == name).expect(name).samples[20][1]
        };
        assert_eq!(middle(&joined, "person 2"), 450.0);

        // Another clip's people get names of their own.
        let mut two = joined;
        let mut clip = two.scenes[0].layers[0].clone();
        (clip.id, clip.name) = ("second".into(), "Dance".into());
        two.scenes[0].layers.push(clip);
        let place = |op: &Value| {
            keep(
                two.clone(),
                op,
                2,
                (1000.0, 500.0),
                &range,
                &vec![line(0.8, 0..21)],
            )
        };
        let both = place(&op).expect("kept").document;
        assert_eq!(middle(&both, "Dance person 1"), 850.0);
        assert_eq!(middle(&both, "person 2"), 450.0);
        let mut same = op.clone();
        same["name"] = json!("person");
        assert!(place(&same).is_err(), "a name of the other clip");
    }

    #[test]
    fn people_is_true_or_how_many() {
        let ask = |v: Value| asked(&json!({ "people": v }));
        assert_eq!(ask(json!(true)), Ok(Some(USUAL)));
        assert_eq!((ask(json!(3)), ask(json!(false))), (Ok(Some(3)), Ok(None)));
        assert!(old_mac("14.6.1").is_some() && old_mac("15.0").is_none());
        assert!(ask(json!(0)).is_err() && ask(json!("all")).is_err());
    }
}
