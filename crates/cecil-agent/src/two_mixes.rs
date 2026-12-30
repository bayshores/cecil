//! The song as recorded beside the agent's remix of it, for `notes {action:"try", kind:"sound"}`:
//! both play over the same picture, equally loud, and the person picks by ear. The remix is the
//! agent's own `ops`; cecil has none ready. What earlier videos did is remembered, so an agent sees
//! when it is about to do the same again.

use cecil_audio_plan::mix_song::{PartMix, song_mixes, song_of};
use cecil_schema::{Document, Layer, LayerType, Scene, SongPart};
use cecil_store::{AgentState, HouseMemoryRecord};
use serde_json::{Value, json};

use crate::AgentService;
use crate::types::AgentError;

/// The seconds heard before the first change and after the last.
const AROUND: f64 = 4.0;
/// A longer stretch is cut here: the person hears it twice.
const LONGEST: f64 = 40.0;
/// A song that was cut up is heard whole, up to this long.
const LONGEST_REMIX: f64 = 120.0;
/// A stretch of a remix shorter than this many bars has no name over the wave.
const NAMED_BARS: f64 = 2.0;
/// Where a house record keeps the mixes of its video, and how many.
pub(crate) const FIELD: &str = "songMixes";
const MOST_KEPT: usize = 8;
/// Earlier videos an agent is told about.
const MOST_TOLD: usize = 3;

/// Whether `scene` has a song to mix.
fn has_song(scene: &Scene) -> bool {
    song_of(scene, &[]).is_some()
}

/// The song of `scene` that was cut up and laid in a new order.
fn cut_up(scene: &Scene) -> Option<&Layer> {
    scene.layers.iter().find(|layer| layer.remix.is_some())
}

/// Which section of the recording the longer stretches of a remix come from, each where it begins
/// in the video.
fn sections_heard(svc: &AgentService, layer: &Layer) -> Vec<Value> {
    let Some(remix) = &layer.remix else {
        return Vec::new();
    };
    let file = cecil_store::parse_media_source(&remix.song)
        .map(|source| svc.media().media_path(&source.id));
    let Some(map) = file.and_then(|file| crate::music_maps::saved_map(&file)) else {
        return Vec::new();
    };
    // Of the pieces that begin together, the drums say what is heard, then the bass. Chops do not.
    let mut pieces: Vec<_> = (remix.pieces.iter())
        .filter(|piece| piece.seconds >= remix.bar() * NAMED_BARS && piece.hits.is_empty())
        .filter_map(|piece| {
            let leads = SongPart::ALL
                .iter()
                .position(|part| piece.parts.contains(part))?;
            Some((piece.at, leads, piece.from?))
        })
        .collect();
    pieces.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    pieces.dedup_by(|next, first| (next.0 - first.0).abs() < 0.01);
    let mut heard: Vec<Value> = Vec::new();
    for (at, _, from) in pieces {
        let Some(section) =
            (map.sections.iter()).find(|s| s.from <= from + 0.1 && from + 0.1 < s.to)
        else {
            continue;
        };
        let at = layer.media_start + at - layer.media_offset;
        if (heard.last()).is_none_or(|last| last["section"] != json!(section.kind)) && at >= 0.0 {
            heard.push(json!({ "section": section.kind, "from": at }));
        }
    }
    heard
}

/// The changes of the song in `scene`, one list for all its pieces: each piece holds them all.
fn mixes_of(scene: &Scene) -> Vec<PartMix> {
    let audio = |l: &&cecil_schema::Layer| l.layer_type == LayerType::Audio;
    (scene.layers.iter().filter(audio))
        .map(song_mixes)
        .find(|mixes| !mixes.is_empty())
        .unwrap_or_default()
}

/// What a mix does to its part: "off", "louder" or "quieter".
fn change_of(mix: &PartMix) -> &'static str {
    let levels = || mix.points.iter().map(|p| p.1);
    if levels().any(|level| level < 0.01) {
        "off"
    } else if levels().any(|level| level > 1.0) {
        "louder"
    } else {
        "quieter"
    }
}

/// What the house keeps of the mixes of `doc`; `None` when its song plays as recorded. Parts that
/// change together are one entry.
pub(crate) fn remembered(doc: &Document) -> Option<Value> {
    let mut kept: Vec<Value> = Vec::new();
    for scene in doc.scenes.iter().filter(|s| !s.is_component) {
        for mix in mixes_of(scene) {
            let percent = (mix.from() / scene.duration.max(0.1) * 100.0).round() as i64;
            let entry = json!({ "how": change_of(&mix), "at": percent, "why": mix.why });
            let same = |k: &&mut Value| ["how", "at", "why"].iter().all(|f| k[f] == entry[f]);
            if let Some(together) = kept.iter_mut().find(same) {
                let parts = together["parts"].as_str().unwrap_or_default();
                together["parts"] = json!(format!("{parts} and {}", mix.part.name()));
            } else if kept.len() < MOST_KEPT {
                kept.push(entry);
                kept.last_mut().expect("just added")["parts"] = json!(mix.part.name());
            }
        }
    }
    (!kept.is_empty()).then(|| json!(kept))
}

/// What the last videos did with their songs, for the agent to do something else.
fn earlier(mut house: Vec<HouseMemoryRecord>) -> String {
    house.retain(|record| record.extra.get(FIELD).is_some_and(Value::is_array));
    house.sort_by(|a, b| b.saved_at.cmp(&a.saved_at));
    let told: Vec<String> = (house.iter().take(MOST_TOLD))
        .map(|record| {
            let mixes = record.extra[FIELD].as_array().into_iter().flatten();
            let mixes = mixes.map(|mix| {
                let text = |key: &str| mix[key].as_str().unwrap_or_default();
                let (parts, how) = (text("parts"), text("how"));
                format!("{parts} {how} at {}% ({})", mix["at"], text("why"))
            });
            mixes.collect::<Vec<_>>().join(", ")
        })
        .collect();
    if told.is_empty() {
        return String::new();
    }
    format!(
        " Your last remixes, so this one is not the same again: {}.",
        told.join(" | ")
    )
}

/// Under this share of the song's loudest moment a part is not heard.
const HEARD: f32 = 0.06;
/// A part that rests shorter than this plays on.
const REST: f64 = 2.0;

/// When each part of the song in `scene` is heard: "drums 0 to 52.5 s; no bass, no vocals".
/// `None` while the song is not split yet.
async fn what_plays(svc: &AgentService, scene: &Scene) -> Option<String> {
    let song = song_of(scene, &[])?;
    let parts = crate::song_parts::kept_or_later(svc, &song.src).await?;
    let peaks = crate::audio_peaks::peaks_of_parts(parts).await?;
    let loudest = (peaks.iter().flat_map(|p| &p.peaks)).fold(0.0_f32, |a, b| a.max(*b));
    let range = cecil_anim::media_playback_range(song, scene.duration)?;
    let mut playing = Vec::new();
    let mut silent = Vec::new();
    for (part, peaks) in SongPart::ALL.into_iter().zip(&peaks) {
        let each = peaks.seconds_per_peak.max(1e-6);
        let mut spans: Vec<(f64, f64)> = Vec::new();
        let mut at = range.start;
        while at < range.end {
            let index = (cecil_anim::media_sound_time(song, at) / each).max(0.0) as usize;
            if peaks.peaks.get(index).is_some_and(|p| *p > loudest * HEARD) {
                match spans.last_mut() {
                    Some(last) if at - last.1 < REST => last.1 = at,
                    _ => spans.push((at, at)),
                }
            }
            at += 0.1;
        }
        spans.retain(|(from, to)| to - from > 0.3);
        if spans.is_empty() {
            silent.push(format!("no {}", part.name()));
        } else {
            let spans = spans
                .iter()
                .map(|(from, to)| format!("{from:.1} to {to:.1}"));
            let spans: Vec<_> = spans.take(12).collect();
            playing.push(format!("{} {} s", part.name(), spans.join(", ")));
        }
    }
    let silent = (!silent.is_empty()).then(|| silent.join(", "));
    playing.extend(silent);
    Some(playing.join("; "))
}

/// The remix as an agent sends it, with the places it fills in.
fn example() -> Value {
    json!({ "action": "try", "kind": "sound", "ops": [{ "op": "mix_song", "from": "bar <n>",
        "to": "bar <n>", "lanes": { "<drums, bass, vocals or other>": "<0 to 4>" },
        "why": "<what the picture does there>" }] })
}

/// The person has been asked about the song of this video.
fn was_asked(state: &AgentState) -> bool {
    let tries = state.extra.get("tries").and_then(Value::as_array);
    (tries.into_iter().flatten()).any(|round| round["kind"] == "sound")
}

/// The step that lets the person pick by ear: a remix is done and nobody was asked about it.
pub(crate) fn pick_due(state: &AgentState, doc: &Document) -> Option<(String, Value)> {
    let done = doc.scenes.iter().any(crate::remix_op::is_done);
    (done && !was_asked(state)).then(|| {
        let call = json!({ "tool": "notes", "input": { "action": "try", "kind": "sound",
            "detail": "<what the person hears in the remix, in plain words>" } });
        let words = "let the person pick between the song as recorded and your remix of it";
        (words.to_string(), call)
    })
}

/// The next step of a cut whose song still plays as recorded and that nobody chose about: write
/// the remix. `None` for a video with speech, which keeps its song clean.
pub(crate) fn step(
    state: &AgentState,
    doc: &Document,
    has_speech: impl Fn(&Scene) -> bool,
) -> Option<(String, Value)> {
    let scene = doc.scenes.iter().find(|scene| !scene.is_component)?;
    if was_asked(state) {
        return None;
    }
    if cut_up(scene).is_some() {
        return pick_due(state, doc);
    }
    if !has_song(scene) || !mixes_of(scene).is_empty() || has_speech(scene) {
        return None;
    }
    let call = json!({ "tool": "notes", "input": example() });
    let words = "remix the song for this picture beside the clean one (references/mixing.md), then ask rough";
    Some((words.to_string(), call))
}

/// The round of `notes {action:"try", kind:"sound", ops}`: the song as recorded, and the remix. A
/// song that is cut up in the video already needs no `ops`.
/// `note` in it is what the answer adds about the song's parts.
pub(crate) async fn round(
    svc: &AgentService,
    project_id: &str,
    input: &Value,
) -> Result<Value, AgentError> {
    let refuse = |why: String| AgentError::InvalidInput(why);
    let entry = (svc.store().get_project_readonly(project_id).await?)
        .ok_or_else(|| AgentError::NotFound(format!("Project \"{project_id}\" not found.")))?;
    let doc = &entry.document;
    let state = svc.agent_state().read(project_id).await?;
    let codes = crate::refs::assign_codes(&state.codes, doc, &Default::default());
    let scene = crate::call_target::call_scene(doc, &codes, input, doc.scenes.first())?;
    if !has_song(scene) {
        return Err(refuse(
            "kind:\"sound\" compares two mixes of the video's song, and there is no song yet: add it and place it with fit_music first.".into(),
        ));
    }
    let none = Vec::new();
    let ops = input["ops"].as_array().filter(|ops| !ops.is_empty());
    let Some(ops) = ops.or_else(|| cut_up(scene).map(|_| &none)) else {
        let plays = what_plays(svc, scene).await.map_or_else(
            || " What plays when is known in about a minute: send this again.".to_string(),
            |plays| format!(" In this video the song plays: {plays}."),
        );
        let told = earlier(svc.house().others(project_id, Some(doc.name.as_str())));
        return Err(refuse(format!(
            "The remix is yours to write: look at what the picture does and answer it with one part of the song (references/mixing.md), notes {}.{plays}{told}",
            example()
        )));
    };
    let remixed = Box::pin(crate::try_clips::document_with(
        svc, doc, &state, &scene.id, ops,
    ))
    .await
    .map_err(|why| refuse(format!("the remix was refused: {why}")))?;
    let split = Box::pin(crate::song_parts::notes(svc, doc, &remixed)).await;
    let remixed = (remixed.scenes.iter())
        .find(|s| s.id == scene.id)
        .ok_or_else(|| refuse("the remix deletes the scene it is for.".into()))?;
    let sound = |scene: &Scene| -> Vec<Value> {
        let audio = |l: &&cecil_schema::Layer| l.layer_type == LayerType::Audio;
        (scene.layers.iter().filter(audio))
            .filter_map(|l| serde_json::to_value(l).ok())
            .collect()
    };
    if !ops.is_empty() && sound(scene) == sound(remixed) {
        return Err(refuse(
            "the remix sounds like the song does now: its ops change no sound.".into(),
        ));
    }

    let mixes = mixes_of(remixed);
    let laid = cut_up(remixed);
    let (from, to) = stretch(input, &mixes, laid, remixed.duration);
    // The song as recorded, also where an earlier mix of it is in the video.
    let clean = if let Some(song) = cut_up(scene) {
        json!([{ "op": "remix_song", "layer": song.id, "original": true }])
    } else if mixes_of(scene).is_empty() {
        json!([])
    } else {
        let all: serde_json::Map<String, Value> = (SongPart::ALL.into_iter())
            .map(|part| (part.name().to_string(), json!(1)))
            .collect();
        json!([{ "op": "mix_song", "from": 0, "to": scene.duration, "snap": false, "lanes": all,
            "why": "The song as recorded" }])
    };
    let mut reasons: Vec<&str> = mixes.iter().map(|mix| mix.why.as_str()).collect();
    if let Some(remix) = laid
        .and_then(|layer| layer.remix.as_ref())
        .filter(|_| mixes.is_empty())
    {
        let mut pieces: Vec<_> = remix.pieces.iter().collect();
        pieces.sort_by(|a, b| b.seconds.total_cmp(&a.seconds));
        reasons = pieces
            .iter()
            .take(2)
            .map(|piece| piece.why.as_str())
            .collect();
    }
    reasons.dedup();
    let words = (input["detail"].as_str().map(str::to_string))
        .unwrap_or_else(|| reasons.join(". ").replace("..", "."));
    let mut marks: Vec<Value> = mixes
        .iter()
        .map(|mix| {
            json!({ "part": mix.part.name(), "how": change_of(mix), "why": mix.why,
                "from": mix.from(), "to": mix.to() })
        })
        .collect();
    marks.extend(
        laid.into_iter()
            .flat_map(|layer| sections_heard(svc, layer)),
    );
    let mut round = json!({
        "kind": "sound",
        "question": input["question"].as_str().unwrap_or("Which one sounds better?"),
        "topic": "the song",
        "from": from,
        "to": to,
        "options": [
            { "name": "Original", "detail": "The song as it was recorded.", "ops": clean },
            { "name": "Remix", "detail": words, "ops": ops, "marks": marks },
        ],
    });
    if let Some(note) = split {
        round["note"] = json!(note);
    }
    for key in ["scene", "recommend"] {
        if let Some(said) = input.get(key) {
            round[key] = said.clone();
        }
    }
    Ok(round)
}

/// The seconds both are heard: what the agent asked for, else around all that changes.
fn stretch(input: &Value, mixes: &[PartMix], laid: Option<&Layer>, seconds: f64) -> (f64, f64) {
    let first = mixes.iter().map(PartMix::from).fold(f64::MAX, f64::min);
    let last = mixes.iter().map(PartMix::to).fold(0.0, f64::max);
    let (first, last) = if let Some(song) = laid {
        // One that fills the video but for a moment is heard with the whole video.
        let end = (song.media_start + song.media_duration).min(seconds);
        let whole = |at: f64, edge: f64| if (at - edge).abs() < 0.5 { edge } else { at };
        (whole(song.media_start, 0.0), whole(end, seconds))
    } else if mixes.is_empty() {
        (0.0, seconds)
    } else {
        ((first - AROUND).max(0.0), (last + AROUND).min(seconds))
    };
    let from = input["from"].as_f64().unwrap_or(first).clamp(0.0, seconds);
    let to = input["to"].as_f64().unwrap_or(last).clamp(from, seconds);
    let longest = if laid.is_some() {
        LONGEST_REMIX
    } else {
        LONGEST
    };
    (from, to.min(from + longest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{TempWorkspace, create_sample_project};
    use crate::types::{CallerContext, ToolResponse, ToolVerb};

    fn level(clip: &std::path::Path, from: f64, to: f64) -> f64 {
        let sound = cecil_audio::decode_media_sound(clip, 48_000).expect("the clip");
        let sound = sound.expect("its sound");
        let at = |t: f64| (t * 48_000.0) as usize;
        let part = &sound.left[at(from)..at(to)];
        (part.iter().map(|s| f64::from(s * s)).sum::<f64>() / part.len() as f64).sqrt()
    }

    #[tokio::test]
    async fn the_original_and_the_remix_play_over_one_picture_and_the_pick_is_in_the_video() {
        let ws = TempWorkspace::new("two-mixes");
        let svc = ws.service();
        let pid = create_sample_project(&svc, "Two mixes").await;
        let call = async |tool: ToolVerb, mut input: Value| -> Result<ToolResponse, String> {
            input["project"] = json!(pid);
            let made = svc.call(tool, input, CallerContext::for_channel("test"));
            match Box::pin(made).await {
                Ok(said) if said.ok => Ok(said),
                Ok(said) => Err(said.text),
                Err(why) => Err(why.to_string()),
            }
        };
        let ask = json!({ "action": "try", "kind": "sound" });
        let none = call(ToolVerb::Notes, ask.clone()).await.unwrap_err();
        assert!(none.contains("there is no song yet"), "{none}");

        let id = "0123abcd-0000-4000-8000-0000000050a7.wav";
        let song = svc.media().media_path(id);
        std::fs::create_dir_all(song.parent().expect("media")).expect("media");
        crate::song_parts::tests::write_song(&song, 9);
        let add = json!({ "ops": [
            { "op": "update_scene", "properties": { "duration": 9 } },
            { "op": "add_layer", "layerType": "audio", "name": "Song",
              "properties": { "src": format!("/api/media/{id}") } }] });
        call(ToolVerb::Edit, add).await.expect("a song");
        let open = call(ToolVerb::Notes, ask.clone()).await.unwrap_err();
        assert!(open.contains("yours to write"), "{open}");
        assert!(open.contains("send this again"), "not split yet: {open}");
        crate::song_parts::split(&ws.dir, &song, None).expect("split");
        let open = call(ToolVerb::Notes, json!({ "action": "try", "kind": "sound" })).await;
        let open = open.unwrap_err();
        assert!(open.contains("the song plays: drums 0.0 to"), "{open}");

        let mut remix = ask;
        remix["ops"] = json!([{ "op": "mix_song", "from": 1, "to": 2, "snap": false,
            "lanes": { "bass": 0, "other": 0, "vocals": 0 }, "why": "The room goes silent" }]);
        let made = call(ToolVerb::Notes, remix).await.expect("a round");
        let round = &made.data["round"];
        let names: Vec<_> = (round["options"].as_array().into_iter().flatten())
            .map(|o| o["name"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(names, ["Original", "Remix"]);
        let mark = &round["options"][1]["marks"][0];
        assert_eq!(mark["why"], "The room goes silent");
        assert_eq!((&mark["from"], &mark["to"]), (&json!(0.97), &json!(2.0)));

        let round_id = round["id"].as_str().expect("id");
        let mut status = Value::Null;
        for _ in 0..1_200 {
            let state = svc.agent_state().read(&pid).await.expect("state");
            status = state.extra["tries"][0].clone();
            if status["status"] != "rendering" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!(status["status"], "waiting", "{status}");
        let folder = crate::try_clips::clips_dir(&svc.config().data_dir, &pid);
        let [original, remixed] =
            ["A", "B"].map(|l| folder.join(crate::try_clips::clip_name(round_id, l)));
        let in_silence = level(&remixed, 1.2, 1.8) / level(&original, 1.2, 1.8);
        assert!(in_silence < 0.6, "the low tone stops: {in_silence}");
        let loud = [&original, &remixed].map(|c| crate::ref_heard::file_lufs(c).expect("sound"));
        assert!((loud[0] - loud[1]).abs() < 0.6, "equally loud: {loud:?}");

        // cecil closed while they rendered: the next one that shows the project makes them.
        let leave = |state: &mut AgentState| {
            let round = &mut state.extra.get_mut("tries").expect("rounds")[0];
            round["status"] = json!("rendering");
            round["maker"] = json!(0);
        };
        svc.agent_state().update(&pid, leave).await.expect("left");
        std::fs::remove_file(&remixed).expect("a clip");
        let state = svc.agent_state().read(&pid).await.expect("state");
        crate::left_tries::finish(&svc, &pid, &state).await;
        for _ in 0..1_200 {
            let state = svc.agent_state().read(&pid).await.expect("state");
            if state.extra["tries"][0]["status"] == "waiting" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(remixed.is_file(), "made again");

        // Whoever picks it has it in the video, and the next video's agent hears of it.
        let pick = json!({ "action": "pick", "pick": "B" });
        call(ToolVerb::Notes, pick).await.expect("picked");
        let saved = svc.store().get_project_readonly(&pid).await;
        let saved = saved.expect("read").expect("project");
        let mixes = mixes_of(&saved.document.scenes[0]);
        assert_eq!(mixes.len(), 3);

        // A song that is cut up in the video is asked about as it is.
        let pieces = json!([{ "from": 3, "bars": 2, "why": "The middle comes first" }]);
        let cut = json!({ "ops": [{ "op": "remix_song", "pieces": pieces }] });
        call(ToolVerb::Edit, cut).await.expect("a remix");
        // The tool's form has no line for `kind`, so an agent may send it in `fields`.
        let ask = json!({ "action": "try", "fields": { "kind": "sound" } });
        let made = call(ToolVerb::Notes, ask).await.expect("a round");
        let round = &made.data["round"];
        assert_eq!(round["options"][0]["ops"][0]["original"], true);
        assert_eq!(round["options"][1]["ops"], json!([]));
        assert_eq!(round["options"][1]["detail"], "The middle comes first");
        assert_eq!((&round["from"], &round["to"]), (&json!(0.0), &json!(4.0)));

        let mut extra = std::collections::BTreeMap::new();
        extra.insert(
            FIELD.to_string(),
            remembered(&saved.document).expect("kept"),
        );
        let record = json!({ "projectId": "other", "name": "Other", "family": "other", "rev": 1,
            "sigVersion": 1, "savedAt": "2026-12-29", "moments": [] });
        let mut record: HouseMemoryRecord = serde_json::from_value(record).expect("record");
        record.extra = extra;
        let told = earlier(vec![record]);
        let together = "bass and vocals and other off at 11% (The room goes silent)";
        assert!(told.contains(together), "{told}");
    }

    #[test]
    fn a_cut_to_music_gets_its_remix_before_the_rough_cut_and_a_talking_one_does_not() {
        let mut doc = cecil_schema::create_document();
        let state = AgentState::default();
        assert!(step(&state, &doc, |_| false).is_none(), "no song");
        doc.scenes[0].duration = 20.0;
        let mut song = cecil_schema::create_layer_with_id(LayerType::Audio, "song");
        song.src = "/api/media/song.mp3".to_string();
        song.media_duration = 20.0;
        doc.scenes[0].layers.push(song);
        let (words, call) = step(&state, &doc, |_| false).expect("a step");
        assert!(words.contains("remix"), "{words}");
        assert_eq!(call["input"]["kind"], "sound");
        assert!(step(&state, &doc, |_| true).is_none(), "someone talks");
    }
}
