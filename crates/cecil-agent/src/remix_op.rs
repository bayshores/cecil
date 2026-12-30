//! `remix_song`: an agent cuts a song of the video into pieces and lays them in a new order.
//!
//! What is laid where is in `cecil_audio_plan::remix_song`, the sound is made in
//! `cecil_audio::remix`. Here the remix becomes a file of the media library that the song's layer
//! plays, so beats, waves, loudness and renders read it like any other song. The pieces stay on
//! the layer, and beside the file for its four parts (`song_parts`).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use cecil_audio::remix_chords::Clash;
use cecil_audio::remix_faults::Sung;
use cecil_audio::remix_shape::Shape;
use cecil_audio_plan::common::{is_effect, round3};
use cecil_audio_plan::mix_song::{song_of, without_mixes};
use cecil_audio_plan::music::SongShape;
use cecil_audio_plan::remix_song::{SaidPiece, SongBars, even_bars, lay};
use cecil_audio_plan::{SongPart, TranscriptWord, is_move_layer};
use cecil_schema::{
    Document, Layer, LayerType, MediaFreeze, RemixFault, RemixFaultKind, Scene, SongRemix,
};
use cecil_store::AgentState;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::AgentService;
use crate::numbers::{clock, num, round};
use crate::reach_ops::Reached;
use crate::types::ToolResponse;

/// The part of the video a remix plays through before the person is asked about it.
const FILLED: f64 = 0.9;
const ASK: &str =
    ". It fills the video. When it is done, let the person pick by ear: notes try, kind sound";

/// What comes after an edit of the sound: the person's pick, once a remix is done. When only sound
/// changed, its picture shows where it fell.
pub(crate) fn next_call(ops: &[Value], doc: &Document, state: &AgentState) -> Option<String> {
    let laid = |op: &Value| op["op"] == "remix_song" && op["pieces"].is_array();
    if ops.iter().any(laid)
        && let Some((_, call)) = crate::two_mixes::pick_due(state, doc)
    {
        return Some(crate::brief_save::call_text(&call));
    }
    let sound =
        |op: &Value| laid(op) || matches!(op["op"].as_str(), Some("make_sound" | "place_sounds"));
    (ops.iter().all(sound)).then(|| r#"look {"mode":"audio"}"#.to_string())
}

/// A remix in `scene` that plays through the video and has nothing wrong with its sound.
pub(crate) fn is_done(scene: &Scene) -> bool {
    (scene.layers.iter()).any(|layer| {
        layer.remix.as_ref().is_some_and(|remix| {
            remix.faults.is_empty() && fills(scene, layer.media_start, remix.seconds())
        })
    })
}

fn fills(scene: &Scene, start: f64, seconds: f64) -> bool {
    start + seconds >= scene.duration * FILLED
}

pub(crate) const HELP: &str = "remix_song {layer?, pieces?: [{parts?, from | off:true, bars | steps, at?, hits?, gain?, reverse?, speed?, echo?, filter?, clean?, why}], drop?: [\"p3\"], start?: s, original?: true}: cuts a song into pieces and lays them in a new order, in its own tempo. Without pieces it answers a map of the song: its bars, sections, which parts play, the words. parts: drums, bass, vocals, other (default all four). from is a bar of the song (9, or \"9:13\" for step 13 of 16), at a bar of the remix (default: after the last piece). A later piece takes the place of what its parts played there; off:true makes them silent. hits [[step it plays at, step of the piece it takes, steps long, gain?], ...] chop the piece up: bass notes ring until the next hit, hats go on under drum hits. gain: 1 is as recorded, or [start, end]. speed changes the pitch too. echo 0 to 1. filter {above: Hz} keeps what is higher, {below: Hz} what is lower; [start, end] sweeps. clean:true takes out what leaked into the singing. Each edit adds to the remix; drop takes pieces out by id; original:true puts the song back.";

/// Under this share of the song's loudest moment a part is not heard.
const HEARD: f32 = 0.03;
const MOST_WORDS: usize = 220;

pub(crate) async fn apply(
    svc: &AgentService,
    doc: &Document,
    op: &Value,
) -> Result<Reached, String> {
    let said = |why: &str| format!("remix_song: {why}");
    let scene_id = op["sceneId"].as_str().unwrap_or_default();
    let scene = (doc.scenes.iter().find(|s| s.id == scene_id)).ok_or(said("needs a scene."))?;
    let song = match op["layerId"].as_str() {
        Some(id) => scene.layers.iter().find(|layer| layer.id == id),
        None => song_of(scene, &[]),
    };
    let song = song
        .filter(|layer| layer.layer_type == LayerType::Audio && !layer.src.is_empty())
        .ok_or(said(
            "found no song of 8 s or more; name its audio layer with layer.",
        ))?;
    let given = |key: &str| op.get(key).filter(|value| !value.is_null());
    if given("original") == Some(&json!(true)) {
        let mut next = doc.clone();
        let remix = song.remix.as_ref().ok_or(said("this song is no remix."))?;
        swap(
            &mut next,
            scene_id,
            std::slice::from_ref(&song.id),
            remix.before.clone(),
        );
        let note = format!("\"{}\" plays as recorded again", song.name);
        return Ok(reached(next, note));
    }

    let recording = song.remix.as_ref().map_or(&song.src, |remix| &remix.song);
    let working = crate::song_work::begins(svc, &doc.id, recording, !only_asks(op));
    let bed = Bed::of(svc, scene, song).await?;
    let pieces: Vec<SaidPiece> = match given("pieces") {
        None => Vec::new(),
        Some(pieces) => serde_json::from_value(pieces.clone()).map_err(|e| {
            said(&format!(
                "pieces is a list of {{parts, from, at, bars, why}}: {e}."
            ))
        })?,
    };
    let dropped: Vec<String> = match given("drop") {
        None => Vec::new(),
        Some(ids) => Vec::deserialize(ids).map_err(|_| said("drop is a list of piece ids."))?,
    };
    if only_asks(op) {
        let map = map_of(svc, doc, &song.name, &bed).await?;
        working.done();
        return Ok(reached(doc.clone(), map));
    }

    let mut remix = bed.remix.clone();
    for id in &dropped {
        let at = remix.pieces.iter().position(|piece| piece.id == *id);
        let at = at.ok_or_else(|| said(&format!("there is no piece {id}.")))?;
        remix.pieces.remove(at);
    }
    let made = lay(&mut remix, &pieces).map_err(|e| e.to_string())?;
    if remix.pieces.is_empty() {
        return Err(said("no piece is left; original:true puts the song back."));
    }
    let start = match given("start") {
        None => bed.start,
        Some(start) => (start.as_f64())
            .filter(|at| (0.0..scene.duration).contains(at))
            .ok_or(said("start is a second of the scene."))?,
    };
    let (parts, rough) = crate::song_parts::get(svc, &bed.file, None).await?;
    let crate::song_parts::Remixed {
        made: made_sound,
        faults,
        clashes,
        sung,
        shape,
    } = {
        let (remix, words) = (
            remix.clone(),
            sung_words(doc, &parts.of(SongPart::Vocals), &remix.song),
        );
        let work = move || crate::song_parts::remixed(&parts, &remix, &words);
        tokio::task::spawn_blocking(work)
            .await
            .map_err(|e| said(&format!("stopped: {e}")))??
    };
    remix.faults = faults;
    if rough.is_some() {
        // Other parts still sound in the singing, so where a word ends is not known.
        let known = |fault: &RemixFault| fault.kind != RemixFaultKind::CutWord;
        remix.faults.retain(known);
    }
    let seconds = round3(made_sound[0].duration_seconds());
    let src = if svc.is_dry_run() {
        song.src.clone()
    } else {
        crate::song_parts::keep_remix(svc, doc, song, &remix, made_sound).await?
    };

    let mut next = doc.clone();
    let mut layer = song.clone();
    layer.src = src;
    layer.media_start = start;
    layer.media_offset = 0.0;
    layer.media_duration = round3(seconds.min(scene.duration - start));
    layer.media_source_duration = seconds;
    layer.media_freeze = MediaFreeze::None;
    (layer.media_speed, layer.media_reverse) = (None, None);
    layer.extra.remove("fitMusic");
    if song.remix.is_none() {
        // They were made for the song in its old order.
        without_mixes(&mut layer);
        remix.before = bed.layers.clone();
    }
    let mut note = receipt(&layer, &remix, &made, scene.duration - start, rough);
    if doc.rhythm.is_some() || doc.cues.as_ref().is_some_and(|cues| !cues.is_empty()) {
        note.push_str(". Its beats moved: when it is done, detect_beats once for the cues");
    }
    note.push_str(&faults_told(&remix, sung));
    note.push_str(&clashes_told(&remix, &clashes));
    note.push_str(&shape_told(&shape));
    if fills(scene, start, seconds) {
        note.push_str(ASK);
    }
    layer.remix = Some(Box::new(remix));
    let old: Vec<String> = bed.layers.iter().map(|layer| layer.id.clone()).collect();
    let old = if song.remix.is_some() {
        vec![song.id.clone()]
    } else {
        old
    };
    swap(&mut next, scene_id, &old, vec![layer]);
    working.done();
    Ok(reached(next, note))
}

/// The answer to an edit that only asked for the map of a song: it makes no new revision.
pub(crate) fn told(
    ops: &[Value],
    notes: &[String],
    project: &str,
    rev: u64,
) -> Option<ToolResponse> {
    (!ops.is_empty() && ops.iter().all(only_asks)).then(|| {
        ToolResponse::ok(
            json!({ "project": project, "rev": rev, "notes": notes }),
            format!("{}\n(still rev {rev})", notes.join("\n")),
        )
    })
}

/// The op changes nothing: it asks for the map of the song.
fn only_asks(op: &Value) -> bool {
    let none = |key: &str| match &op[key] {
        Value::Null | Value::Bool(false) => true,
        Value::Array(list) => list.is_empty(),
        _ => false,
    };
    op["type"] == "remix_song"
        && ["pieces", "drop", "start", "original"]
            .into_iter()
            .all(none)
}

fn reached(document: Document, note: String) -> Reached {
    Reached {
        document,
        notes: vec![note],
    }
}

/// Puts `new` where the first of the layers `old` is, and takes those out.
fn swap(doc: &mut Document, scene: &str, old: &[String], new: Vec<Layer>) {
    let Some(scene) = doc.scenes.iter_mut().find(|s| s.id == scene) else {
        return;
    };
    let is_old = |layer: &Layer| old.contains(&layer.id);
    let at = scene.layers.iter().position(is_old).unwrap_or(0);
    scene.layers.retain(|layer| !is_old(layer));
    scene.layers.splice(at..at, new);
}

/// The recording under a remix, or under one that starts now.
struct Bed {
    file: PathBuf,
    remix: SongRemix,
    /// The layers that play it now.
    layers: Vec<Layer>,
    start: f64,
}

impl Bed {
    async fn of(svc: &AgentService, scene: &Scene, song: &Layer) -> Result<Self, String> {
        if let Some(remix) = &song.remix {
            let mut old = song.clone();
            old.src.clone_from(&remix.song);
            return Ok(Self {
                file: crate::audio_measure::library_file_or_refuse(svc, &old)?,
                remix: remix.as_ref().clone(),
                layers: vec![song.clone()],
                start: song.media_start,
            });
        }
        let file = crate::audio_measure::library_file_or_refuse(svc, song)?;
        let layers: Vec<Layer> = (scene.layers.iter())
            .filter(|l| l.layer_type == LayerType::Audio && l.src == song.src)
            .filter(|l| l.id == song.id || is_move_layer(l) || !is_effect(l))
            .cloned()
            .collect();
        let start = layers
            .iter()
            .map(|l| l.media_start)
            .fold(f64::MAX, f64::min);
        let (analysis, _) = crate::audio_measure::measured(file.clone(), true).await?;
        let SongBars { first, beat } = even_bars(&analysis).map_err(|e| e.to_string())?;
        let remix = SongRemix {
            song: song.src.clone(),
            song_seconds: round3(analysis.duration),
            first_bar: first,
            beat,
            ..SongRemix::default()
        };
        Ok(Self {
            file,
            remix,
            layers,
            start,
        })
    }
}

fn receipt(
    layer: &Layer,
    remix: &SongRemix,
    made: &[String],
    room: f64,
    rough: Option<String>,
) -> String {
    let bar = remix.bar();
    let bars = round(remix.seconds() / bar, 2);
    let mut note = format!(
        "remix of \"{}\": {} pieces, {} bars, {}",
        layer.name,
        remix.pieces.len(),
        num(bars),
        clock(remix.seconds())
    );
    let left = |id: &&String| remix.pieces.iter().any(|piece| piece.id == **id);
    let laid: Vec<&str> = made.iter().filter(left).map(String::as_str).collect();
    if let [first, .., last] = laid.as_slice() {
        let _ = write!(note, "; laid {first} to {last}");
    } else if let [one] = laid.as_slice() {
        let _ = write!(note, "; laid {one}");
    }
    if made.len() > laid.len() {
        let gone = made.len() - laid.len();
        let _ = write!(note, "; {gone} more were covered whole by later pieces");
    }
    if remix.seconds() > room + 0.05 {
        let last = round(room / bar + 1.0, 1);
        let _ = write!(note, "; the video ends at bar {} of it", num(last));
    }
    if let Some(rough) = rough {
        let _ = write!(note, ". {rough}");
    }
    note
}

/// What is wrong with the sound of a remix and where, and how much of it is singing.
fn faults_told(remix: &SongRemix, sung: Sung) -> String {
    /// More of them are told by `check`.
    const MOST: usize = 6;
    let mut told = String::new();
    let place = |time: f64| num(round(time / remix.bar() + 1.0, 2));
    for fault in remix.faults.iter().take(MOST) {
        let what = match fault.kind {
            RemixFaultKind::Hole => "nearly silent, and the song is not: lay a part there",
            RemixFaultKind::CutWord => "a word is cut off: move the edge of that piece",
            RemixFaultKind::TooLoud => "louder than the song ever gets: lower gain",
        };
        let (at, seconds) = (num(fault.at), num(fault.seconds));
        let _ = write!(
            told,
            "\nfix at {at} s (bar {}, {seconds} s): {what}",
            place(fault.at)
        );
    }
    if remix.faults.len() > MOST {
        let _ = write!(told, "\nand {} more: check", remix.faults.len() - MOST);
    }
    if sung.again >= 1.0 {
        let _ = write!(
            told,
            "\nsinging is heard for {} of {} s, {} s of it a line that was heard before",
            num(sung.seconds.round()),
            num(remix.seconds().round()),
            num(sung.again.round()),
        );
    }
    told
}

/// Where parts from two places of the song are in different chords, and the bar that fits.
fn clashes_told(remix: &SongRemix, clashes: &[Clash]) -> String {
    /// The rest is found once these are moved.
    const MOST: usize = 4;
    let bar = |time: f64, first: f64| num(round((time - first) / remix.bar() + 1.0, 2));
    let mut told = String::new();
    for clash in clashes.iter().take(MOST) {
        let song = |time: f64| bar(time, remix.first_bar);
        let _ = write!(
            told,
            "\nchords clash at bar {}: {} from {} over {} from {}. From {} it fits",
            bar(clash.at, 0.0),
            clash.part.name(),
            song(clash.from),
            clash.under.name(),
            song(clash.under_from),
            song(clash.fits_from),
        );
    }
    told
}

/// The shape of the remix in numbers. Every one is a fact to work with, not a fault to fix.
fn shape_told(shape: &Shape) -> String {
    /// More bars than this are told as one number for every two.
    const EACH: usize = 48;
    /// A lead that ends this much louder or brighter than it begins rises, in dB.
    const RISES: f32 = 3.0;
    let Some(loudest) = shape.bars.iter().map(|bar| bar.all).reduce(f32::max) else {
        return String::new();
    };
    let list = |some: &[f32]| {
        let said: Vec<String> = some
            .iter()
            .map(|db| (db.round() as i64).to_string())
            .collect();
        said.join(" ")
    };
    let every = if shape.bars.len() > EACH { 2 } else { 1 };
    let bars: Vec<f32> = (shape.bars.chunks(every))
        .map(|some| {
            some.iter()
                .map(|bar| bar.all - loudest)
                .fold(f32::MIN, f32::max)
        })
        .collect();
    let mut told = format!(
        "\nloudness (dB, 0 is the loudest) of {}: {}",
        if every == 1 {
            "each bar"
        } else {
            "every 2 bars"
        },
        list(&bars)
    );
    for jump in &shape.jumps {
        let lead = shape.lead(*jump);
        let (Some(first), Some(last)) = (lead.first(), lead.last()) else {
            continue;
        };
        let all: Vec<f32> = lead.iter().map(|bar| bar.all - loudest).collect();
        let bright: Vec<f32> = lead.iter().map(|bar| bar.bright - first.bright).collect();
        let rises = last.all - first.all >= RISES || last.bright - first.bright >= RISES;
        let _ = write!(
            told,
            "\nit jumps at bar {}; the bars before it: loudness {}, brightness {}: {}",
            jump + 1,
            list(&all),
            list(&bright),
            if rises {
                "it rises into it"
            } else {
                "nothing rises into it"
            }
        );
    }
    if let Some(from) = shape.falls_from {
        let _ = write!(
            told,
            "\nthe ending falls: from bar {} the last {} bars are far quieter than what came before. After a \
             loud part that sounds like the song broke off. To end it loud: a last hit that rings (echo), or \
             the parts leaving one by one",
            from + 1,
            shape.bars.len() - from
        );
    }
    told
}

/// The song's phrases are this many bars.
const PHRASE: i64 = 4;

/// The bar each section of the song begins with. It is measured where the music changes, and the
/// last beats before a phrase often lead into it, so it goes to the start of the phrase beside it.
/// Also the bar the first phrase starts with, when most sections agree on it.
fn section_bars(measured: &[f64]) -> (Vec<i64>, Option<i64>) {
    let near = |bar: f64| bar.round() as i64;
    let mut votes = [0_usize; PHRASE as usize];
    // The first one is the start of the file.
    for bar in measured
        .iter()
        .skip(1)
        .filter(|bar| (*bar - bar.round()).abs() < 0.3)
    {
        votes[near(*bar).rem_euclid(PHRASE) as usize] += 1;
    }
    let most = votes.iter().copied().max().unwrap_or(0);
    let phase = (0..PHRASE).find(|phase| votes[*phase as usize] == most);
    let agreed = most >= 2 && votes.iter().filter(|votes| **votes == most).count() == 1;
    let phase = phase.filter(|_| agreed);
    let Some(phase) = phase else {
        return (measured.iter().map(|bar| near(*bar).max(1)).collect(), None);
    };
    let to_phrase = |bar: f64| {
        let phrases = ((bar - phase as f64) / PHRASE as f64).round() as i64;
        let start = phrases * PHRASE + phase;
        match (start as f64 - bar).abs() < 0.8 {
            true => start,
            false => near(bar),
        }
    };
    let bars = measured.iter().map(|bar| to_phrase(*bar).max(1)).collect();
    (bars, Some(if phase == 0 { PHRASE } else { phase }))
}

/// The sections of a song with the bar each begins with, and the bar of the first phrase.
fn sections_of(song: &Path, bar_of: impl Fn(f64) -> f64) -> (Vec<(String, i64)>, Option<i64>) {
    let shape = crate::timeline_ops::saved_song_shape(song)
        .and_then(|shape| serde_json::from_value::<SongShape>(shape).ok());
    if let Some(shape) = shape.filter(|shape| !shape.sections.is_empty()) {
        let measured: Vec<f64> = shape.sections.iter().map(|s| bar_of(s.at)).collect();
        let (bars, first) = section_bars(&measured);
        let kinds = shape.sections.into_iter().map(|section| section.kind);
        return (kinds.zip(bars).collect(), first);
    }
    // The music map has them in whole bars, so they say nothing about the phrases.
    let map = crate::music_maps::saved_map(song);
    let sections = map.iter().flat_map(|map| &map.sections);
    let bars = sections.map(|s| (s.kind.clone(), bar_of(s.from).round() as i64));
    (bars.collect(), None)
}

/// How loud the song is, one number for each phrase of bars, as a line of the map.
fn song_levels(song: &Path, bar_of: impl Fn(f64) -> f64) -> Option<String> {
    /// This far under the loudest nothing is heard.
    const SILENT_DB: f64 = -60.0;
    let shape = crate::timeline_ops::saved_song_shape(song)?;
    let bars = serde_json::from_value::<SongShape>(shape).ok()?.bars?;
    let mut phrases = std::collections::BTreeMap::<i64, Vec<f64>>::new();
    for (at, level) in bars.lines.iter().zip(&bars.all) {
        let phrase = (bar_of(*at).round() as i64 - 1).div_euclid(PHRASE);
        phrases.entry(phrase).or_default().push(*level);
    }
    let mean = |some: &Vec<f64>| some.iter().sum::<f64>() / some.len() as f64;
    let loudest = phrases.values().map(mean).reduce(f64::max)?;
    let said: Vec<String> = (phrases.values().map(|some| mean(some) - loudest))
        .map(|db| match db < SILENT_DB {
            true => "silent".to_string(),
            false => (db.round() as i64).to_string(),
        })
        .collect();
    Some(format!(
        "\nloudness (dB, 0 is the loudest) of every {PHRASE} bars from bar 1: {}",
        said.join(" ")
    ))
}

/// Which steps the drums strike in the first bar of each section: a chop needs to know what it takes.
async fn drums_told(drums: &Path, remix: &SongRemix, sections: &[(String, i64)]) -> String {
    let (drums, bar) = (drums.to_path_buf(), remix.bar());
    let bars: Vec<i64> = sections.iter().map(|(_, bar)| *bar).collect();
    let starts = bars
        .iter()
        .map(|at| remix.first_bar + (at - 1) as f64 * bar);
    let starts: Vec<f64> = starts.collect();
    let work = move || {
        let sound = cecil_audio::decode_file(&drums, None).ok()?;
        Some(cecil_audio::remix_shape::drum_steps(&sound, &starts, bar))
    };
    let steps = tokio::task::spawn_blocking(work).await.ok().flatten();
    let list = |steps: &[usize]| {
        let said: Vec<String> = steps.iter().map(usize::to_string).collect();
        said.join(" ")
    };
    let mut told = String::new();
    for (bar, steps) in bars.iter().zip(steps.unwrap_or_default()) {
        let kinds = [("kick", &steps.kick), ("snare", &steps.snare)];
        let said: Vec<String> = (kinds.iter())
            .filter(|(_, steps)| !steps.is_empty())
            .map(|(kind, steps)| format!("{kind} {}", list(steps)))
            .collect();
        if !said.is_empty() {
            let _ = write!(told, "; bar {bar}: {}", said.join(", "));
        }
    }
    match told.strip_prefix("; ") {
        Some(told) => format!("\ndrum steps of 16: {told}"),
        None => told,
    }
}

/// The song in words: what an agent needs to know to cut it.
async fn map_of(
    svc: &AgentService,
    doc: &Document,
    name: &str,
    bed: &Bed,
) -> Result<String, String> {
    let remix = &bed.remix;
    let bar = remix.bar();
    let count = ((remix.song_seconds - remix.first_bar) / bar)
        .floor()
        .max(1.0) as usize;
    let mut map = format!(
        "\"{name}\" {}: {} bpm, {count} bars of {} s, bar 1 at {} s",
        clock(remix.song_seconds),
        num(round(60.0 / remix.beat, 2)),
        num(round(bar, 3)),
        num(round(remix.first_bar, 2)),
    );
    let bar_of = |time: f64| ((time - remix.first_bar) / bar + 1.0).max(1.0);
    let (sections, first) = sections_of(&bed.file, bar_of);
    if !sections.is_empty() {
        let said: Vec<String> = (sections.iter())
            .map(|(kind, bar)| format!("{kind} {bar}"))
            .collect();
        let _ = write!(map, "\nsections from bar: {}", said.join(", "));
    }
    if let Some(first) = first {
        let _ = write!(
            map,
            "\nphrases of {PHRASE} bars start at bar {first}, {}, {} and so on: parts from different places fit together when they start at the same bar of a phrase",
            first + PHRASE,
            first + PHRASE * 2
        );
    }
    map.extend(song_levels(&bed.file, bar_of));
    let (parts, rough) = crate::song_parts::get(svc, &bed.file, None).await?;
    let singing = parts.of(SongPart::Vocals);
    map.push_str(&drums_told(&parts.of(SongPart::Drums), remix, &sections).await);
    let mut sung = Vec::new();
    if let Some(peaks) = crate::audio_peaks::peaks_of_parts(parts).await {
        let loudest = (peaks.iter().flat_map(|p| &p.peaks)).fold(0.0_f32, |a, b| a.max(*b));
        for (part, peaks) in SongPart::ALL.into_iter().zip(&peaks) {
            let each = peaks.seconds_per_peak.max(1e-6);
            let heard = |index: &usize| {
                let from = remix.first_bar + *index as f64 * bar;
                let from = (from / each) as usize;
                let some = peaks.peaks.get(from..(from + (bar / each) as usize));
                // A quarter of the bar, so what rings over from the bar before does not count.
                let loud = |some: &[f32]| some.iter().filter(|p| **p > loudest * HEARD).count();
                some.is_some_and(|some| loud(some) * 4 > some.len())
            };
            let bars: Vec<usize> = (0..count).filter(heard).map(|index| index + 1).collect();
            let _ = write!(map, "\n{} in bars {}", part.name(), runs(&bars));
            if part == SongPart::Vocals {
                sung = bars;
            }
        }
    }
    // Where nobody sings, the speech model makes words up.
    let words = match sung.is_empty() {
        false => words_of(doc, &singing, &remix.song).await,
        true => Ok(Vec::new()),
    };
    let words = words.map(|mut words| {
        words.retain(|(at, _)| sung.contains(&(bar_of(*at).floor() as usize)));
        words
    });
    match words {
        Ok(words) if words.is_empty() => {}
        Ok(words) => {
            let mut line = String::new();
            let mut last = 0;
            for (at, word) in words.iter().take(MOST_WORDS) {
                let bar = bar_of(*at).floor() as usize;
                if bar != last {
                    let _ = write!(line, " [{bar}]");
                    last = bar;
                }
                let _ = write!(line, " {word}");
            }
            let _ = write!(map, "\nwords as heard, by bar:{line}");
            if words.len() > MOST_WORDS {
                let _ = write!(map, " (and {} more)", words.len() - MOST_WORDS);
            }
        }
        Err(why) => {
            let _ = write!(map, "\nwords: {why}");
        }
    }
    if let Some(rough) = rough {
        let _ = write!(map, "\n{rough}");
    }
    if !remix.pieces.is_empty() {
        let _ = write!(map, "\nthe remix now:");
        for piece in &remix.pieces {
            let parts: Vec<&str> = piece.parts.iter().map(|part| part.name()).collect();
            let place = |seconds: f64| num(round(seconds / bar + 1.0, 2));
            let from = piece.from.map_or("off".to_string(), |from| {
                format!("from {}", place(from - remix.first_bar))
            });
            let _ = write!(
                map,
                "\n{} {} {from} at {}, {} bars: {}",
                piece.id,
                parts.join("+"),
                place(piece.at),
                num(round(piece.seconds / bar, 2)),
                piece.why
            );
        }
    }
    Ok(map)
}

/// The words sung and when, heard in the voice alone.
async fn words_of(doc: &Document, singing: &Path, src: &str) -> Result<Vec<(f64, String)>, String> {
    let heard = Box::pin(crate::transcripts::get(singing, doc, None, src)).await?;
    let words = heard.words.into_iter();
    Ok(words
        .filter(is_sung)
        .map(|word| (word.start, word.text))
        .collect())
}

fn is_sung(word: &TranscriptWord) -> bool {
    let text = &word.text;
    !word.unclear && text.chars().any(char::is_alphabetic) && !text.starts_with('[')
}

/// From and to of each sung word, when the song was heard before (its map listens to it).
fn sung_words(doc: &Document, singing: &Path, src: &str) -> Vec<[f64; 2]> {
    let heard = crate::transcripts::saved(singing, doc, None, src, true);
    let words = heard.into_iter().flat_map(|heard| heard.words);
    (words.filter(is_sung))
        .map(|word| [word.start, word.end])
        .collect()
}

/// Bars as "1-4, 9, 13-20".
fn runs(bars: &[usize]) -> String {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for bar in bars {
        match runs.last_mut() {
            Some(last) if last.1 + 1 == *bar => last.1 = *bar,
            _ => runs.push((*bar, *bar)),
        }
    }
    let said = runs.iter().map(|(from, to)| match from == to {
        true => from.to_string(),
        false => format!("{from}-{to}"),
    });
    match runs.is_empty() {
        true => "none".into(),
        false => said.collect::<Vec<_>>().join(", "),
    }
}

/// What the record of a remix's file says besides its name: whose song it is.
pub(crate) fn record_fields(svc: &AgentService, song: &Layer) -> Map<String, Value> {
    let source = song.remix.as_ref().map_or(&song.src, |remix| &remix.song);
    let record = cecil_store::parse_media_source(source)
        .and_then(|source| svc.media().read_record(&source.id).ok().flatten());
    let credit = record.and_then(|record| record.extra.get("credit").cloned());
    credit
        .map(|credit| Map::from_iter([("credit".to_string(), credit)]))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{TempWorkspace, create_sample_project, edit_call};
    use crate::{CallerContext, ToolVerb};

    #[tokio::test]
    async fn an_agent_cuts_a_song_hears_it_changes_it_and_puts_it_back() {
        let ws = TempWorkspace::new("remix-song");
        let svc = ws.service();
        let id = "0123abcd-0000-4000-8000-0000000050a7.wav";
        let song = svc.media().media_path(id);
        std::fs::create_dir_all(song.parent().unwrap()).unwrap();
        crate::song_parts::tests::write_song(&song, 8);
        let pid = create_sample_project(&svc, "Remix").await;
        let edit = async |op: Value| {
            let said = edit_call(&svc, json!({ "project": pid, "ops": [op] })).await;
            let saved = svc
                .store()
                .get_project_readonly(&pid)
                .await
                .unwrap()
                .unwrap();
            (said, saved.document.scenes[0].clone())
        };
        let src = format!("/api/media/{id}");
        let (made, before) = edit(
            json!({ "op": "add_layer", "layerType": "audio", "name": "Song",
            "properties": { "src": src } }),
        )
        .await;
        assert!(made.ok, "{}", made.text);

        let (map, same) = edit(json!({ "op": "remix_song", "layer": "Song" })).await;
        assert!(
            map.text.contains("120 bpm") && map.text.contains("bass in bars 1-"),
            "{}",
            map.text
        );
        // What the splitter left over in a part is far too quiet to be called playing.
        assert!(map.text.contains("vocals in bars none"), "{}", map.text);
        assert_eq!(same.layers, before.layers);
        assert!(map.text.contains("still rev 2"), "{}", map.text);

        let pieces = json!([
            { "from": 3, "bars": 1, "why": "The hook comes first" },
            { "from": 1, "bars": 1, "why": "Then the start" },
            { "at": 2, "bars": 1, "parts": "bass", "off": true, "why": "Room for the voice" }
        ]);
        let (laid, scene) =
            edit(json!({ "op": "remix_song", "layer": "Song", "pieces": pieces })).await;
        assert!(
            laid.ok && laid.text.contains("3 pieces, 2 bars"),
            "{}",
            laid.text
        );
        let layer = &scene.layers[0];
        let remix = layer.remix.as_ref().unwrap();
        assert_eq!((remix.song.as_str(), remix.before.len()), (src.as_str(), 1));
        assert!(layer.src != src && (layer.media_duration - 4.0).abs() < 0.05);
        // The video plays it: the low tone stops where the bass is off, also when the parts have to
        // be made again.
        let low = |scene: &Scene, from: f64| {
            let cache = cecil_audio::DecodedClipCache::default();
            let mut heard = crate::stage_media::scene_sound(svc.media(), scene, &cache);
            assert!(heard.problems.is_empty(), "{:?}", heard.problems);
            let sound = heard.mixer.render_all(5.0).left;
            let from = (from * 48_000.0) as usize;
            let some = &sound[from..from + 14_400];
            (some.iter().map(|s| s * s).sum::<f32>() / some.len() as f32).sqrt()
        };
        let (on, off) = (low(&scene, 0.6), low(&scene, 2.6));
        assert!(off < on * 0.35, "{off} against {on}");
        let remix_file = scene.layers[0].src.trim_start_matches("/api/media/");
        crate::song_parts::tests::forget(&ws.dir, &svc.media().media_path(remix_file));
        assert!((low(&scene, 2.6) - off).abs() < 0.001);

        let (fit, _) = edit(json!({ "op": "fit_music", "layer": "Song" })).await;
        assert!(!fit.ok && fit.text.contains("is a remix"), "{}", fit.text);
        // A hole is told with its second, and gone once it is filled.
        assert!(!laid.text.contains("fix at"), "{}", laid.text);
        let stop = json!([{ "at": "1:9", "steps": 4, "off": true, "why": "A stop" }]);
        let (holed, scene) =
            edit(json!({ "op": "remix_song", "layer": "Song", "drop": ["p3"], "pieces": stop }))
                .await;
        assert!(holed.text.contains("fix at 1 s (bar 1.5"), "{}", holed.text);
        assert_eq!(scene.layers[0].remix.as_ref().unwrap().faults.len(), 1);
        assert!(low(&scene, 2.6) > on * 0.9);
        let (less, scene) =
            edit(json!({ "op": "remix_song", "layer": "Song", "drop": ["p4"] })).await;
        assert!(less.ok && less.text.contains("2 pieces"), "{}", less.text);
        assert!(scene.layers[0].remix.as_ref().unwrap().faults.is_empty());
        // It plays through the whole video now, so the check and the status say to let the person pick.
        let (short, _) =
            edit(json!({ "op": "update_scene", "properties": { "duration": 4 } })).await;
        assert!(short.ok, "{}", short.text);
        for tool in [ToolVerb::Check, ToolVerb::Status] {
            let input = json!({ "project": pid, "pixels": false });
            let said = svc.call(tool, input, CallerContext::for_channel("test"));
            let said = Box::pin(said).await.unwrap();
            let next = said.next.unwrap_or_default();
            assert!(next.contains("\"kind\":\"sound\""), "{next}: {}", said.text);
        }
        // What was measured of the song is still newer than its parts, so it is not made again.
        let parts = cecil_store::CachePruner::new(&ws.dir).stems_dir();
        let mut kept = 0;
        for folder in std::fs::read_dir(parts).unwrap().flatten() {
            let changed = |name: &str| {
                let file = std::fs::metadata(folder.path().join(name));
                file.and_then(|file| file.modified()).ok()
            };
            if let Some(peaks) = changed("vocals.wav.peaks") {
                assert!(changed("vocals.wav").unwrap() <= peaks);
                kept += 1;
            }
        }
        assert!(kept > 0);
        let (back, scene) =
            edit(json!({ "op": "remix_song", "layer": "Song", "original": true })).await;
        assert!(back.ok, "{}", back.text);
        assert_eq!(scene.layers, before.layers);
    }

    #[test]
    fn a_section_begins_with_the_phrase_it_leads_into() {
        // The bass of the drop comes in half a bar early, and the build with its second beat.
        let measured = [1.0, 8.38, 16.42, 49.0, 56.99, 83.9, 86.17];
        assert_eq!(
            section_bars(&measured),
            (vec![1, 9, 17, 49, 57, 84, 86], Some(1))
        );
        let later = [1.0, 7.94, 15.98, 21.39, 23.76, 35.83];
        assert_eq!(section_bars(&later), (vec![1, 8, 16, 21, 24, 36], Some(4)));
        assert_eq!(section_bars(&[1.0, 5.1, 10.0]), (vec![1, 5, 10], None));
    }

    #[test]
    fn a_remix_that_fills_the_video_is_offered_as_a_pick() {
        let mut doc = cecil_schema::create_document();
        doc.scenes[0].duration = 10.0;
        let mut song = cecil_schema::create_layer_with_id(LayerType::Audio, "song");
        let mut remix = SongRemix {
            beat: 0.5,
            ..SongRemix::default()
        };
        let mut lay_bars = |bars: u32| {
            let said = json!([{ "from": 1, "bars": bars, "why": "The start" }]);
            remix.song_seconds = 60.0;
            lay(
                &mut remix,
                &serde_json::from_value::<Vec<SaidPiece>>(said).unwrap(),
            )
            .unwrap();
            song.remix = Some(Box::new(remix.clone()));
            doc.scenes[0].layers = vec![song.clone()];
            let ops = [json!({ "op": "remix_song", "pieces": [] })];
            next_call(&ops, &doc, &AgentState::default())
        };
        assert!(lay_bars(2).unwrap().contains("audio"));
        assert!(lay_bars(3).unwrap().contains("\"kind\":\"sound\""));
    }
}
