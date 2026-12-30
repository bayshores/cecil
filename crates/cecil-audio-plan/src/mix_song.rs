//! `mix_song`: the drums, bass, singing or the rest of a song get louder, quieter or stop for a
//! stretch, with the reason the person reads in the app.
//!
//! A mix is one keyed animation per part, in the scene's seconds, on every piece of the song, so a
//! song that is cut again keeps it. A later mix takes the place of an earlier one where both are.

use std::collections::BTreeMap;

use cecil_schema::{
    Animation, AnimationKey, Document, EasingSpec, Layer, LayerType, Scene, SongPart,
    TimedAnimation,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::AudioPlanError;
use crate::common::{is_effect, make_timed_animation, new_id, round2, round3};
use crate::music::{
    SongGrid, is_move_layer, snap_to_song, song_grid, song_layer_for, song_pieces_for_src,
};

/// How long a part takes to change, so it does not click. It is done when the beat comes.
const FADE: f64 = 0.03;
/// Two mixes this near each other in time touch: times are kept in milliseconds.
const TOUCH: f64 = 0.002;
const SHORTEST: f64 = 0.05;
const LOUDEST: f64 = 4.0;
const MOST_LEVELS: usize = 32;
const LONGEST_WHY: usize = 160;
/// Where an animation keeps the reason of its mix, and which mix it is part of.
const WHY: &str = "why";
const MIX: &str = "mix";

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MixSongOp {
    pub scene_id: String,
    #[serde(default)]
    pub layer_id: Option<String>,
    pub from: Value,
    pub to: Value,
    pub lanes: BTreeMap<String, Value>,
    #[serde(default)]
    pub why: String,
    #[serde(default)]
    pub fade: Option<f64>,
    #[serde(default)]
    pub snap: Option<bool>,
    #[serde(default)]
    pub fps: Option<f64>,
}

impl MixSongOp {
    /// `part` as recorded again from `from` to `to`, exactly there.
    pub fn original(scene: &str, part: SongPart, from: f64, to: f64) -> Self {
        Self {
            scene_id: scene.to_string(),
            layer_id: None,
            from: json!(from),
            to: json!(to),
            lanes: BTreeMap::from([(part.name().to_string(), json!(1))]),
            why: "The person put the original back".to_string(),
            fade: None,
            snap: Some(false),
            fps: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MixSongReceipt {
    pub from: f64,
    pub to: f64,
    pub layers: Vec<String>,
    pub summary: String,
}

/// One part of a song, changed for a stretch.
#[derive(Debug, Clone, PartialEq)]
pub struct PartMix {
    /// Shared by the parts one `mix_song` changed.
    pub id: String,
    pub part: SongPart,
    pub why: String,
    /// `[scene second, level]`, 1 as recorded.
    pub points: Vec<(f64, f64)>,
}

impl PartMix {
    pub fn from(&self) -> f64 {
        self.points.first().map_or(0.0, |p| p.0)
    }

    pub fn to(&self) -> f64 {
        self.points.last().map_or(0.0, |p| p.0)
    }

    fn level(&self, time: f64) -> Option<f64> {
        if time < self.from() - TOUCH || time > self.to() + TOUCH {
            return None;
        }
        let time = time.clamp(self.from(), self.to());
        let next = self.points.iter().position(|p| p.0 >= time)?;
        let (t1, l1) = self.points[next];
        if next == 0 {
            return (t1 == time).then_some(l1);
        }
        let (t0, l0) = self.points[next - 1];
        Some(l0 + (l1 - l0) * (time - t0) / (t1 - t0).max(1e-9))
    }

    /// The part of it from `from` to `to`, or `None` when next to nothing is left.
    fn between(&self, from: f64, to: f64) -> Option<Self> {
        let (from, to) = (from.max(self.from()), to.min(self.to()));
        if to - from < FADE {
            return None;
        }
        let mut points = vec![(from, self.level(from)?)];
        points.extend(self.points.iter().filter(|p| p.0 > from && p.0 < to));
        points.push((to, self.level(to)?));
        Some(Self {
            points,
            ..self.clone()
        })
    }

    fn read(animation: &Animation) -> Option<Self> {
        let Animation::Custom(moved) = animation else {
            return None;
        };
        let id = moved.extra.get(MIX)?.as_str()?;
        let keys = moved.keys.as_ref()?;
        let named = |part: &SongPart| keys.iter().all(|k| k.value.contains_key(part.name()));
        let part = SongPart::ALL.into_iter().find(named)?;
        let point = |key: &AnimationKey| {
            let level = key.value.get(part.name())?.as_f64()?;
            Some((moved.start + key.t * moved.duration, level))
        };
        Some(Self {
            id: id.to_string(),
            part,
            why: (moved.extra.get(WHY).and_then(Value::as_str))
                .unwrap_or_default()
                .to_string(),
            points: keys.iter().map(point).collect::<Option<_>>()?,
        })
    }

    fn animation(&self) -> Animation {
        let (from, to) = (round3(self.from()), round3(self.to()));
        let mut points = self.points.clone();
        if points.len() == 2 {
            let ((t0, l0), (t1, l1)) = (points[0], points[1]);
            points.insert(1, ((t0 + t1) / 2.0, (l0 + l1) / 2.0));
        }
        let value = |level: f64| BTreeMap::from([(self.part.name().to_string(), json!(level))]);
        let last = points.len() - 1;
        let keys = points.iter().enumerate().map(|(i, &(time, level))| {
            let t = match i {
                0 => 0.0,
                i if i == last => 1.0,
                _ => ((time - from) / (to - from)).clamp(0.0, 1.0),
            };
            AnimationKey {
                t,
                value: value(round3(level)),
                ease: None,
            }
        });
        let linear = EasingSpec::Named("linear".to_string());
        let (first, end) = (points[0].1, points[last].1);
        Animation::Custom(TimedAnimation {
            keys: Some(keys.collect()),
            extra: BTreeMap::from([
                (MIX.to_string(), json!(self.id)),
                (WHY.to_string(), json!(self.why)),
            ]),
            ..make_timed_animation(
                format!("Mix {}", self.part.name()),
                from,
                to - from,
                linear,
                value(round3(first)),
                value(round3(end)),
            )
        })
    }
}

/// The mixes of the song on `layer`, in the order of the parts and then of time.
pub fn song_mixes(layer: &Layer) -> Vec<PartMix> {
    let mut mixes: Vec<PartMix> = layer.animations.iter().filter_map(PartMix::read).collect();
    let place = |mix: &PartMix| SongPart::ALL.iter().position(|part| *part == mix.part);
    mixes.sort_by(|a, b| (place(a).cmp(&place(b))).then(a.from().total_cmp(&b.from())));
    mixes
}

/// A sound shorter than this is an effect, whatever it is called. A remix is a song however short.
const SHORTEST_SONG: f64 = 8.0;

/// The song of `scene`: the longest sound that is no effect and none of `spoken` (layer ids), one
/// of known length first.
pub fn song_of<'a>(scene: &'a Scene, spoken: &[String]) -> Option<&'a Layer> {
    let seconds = |layer: &Layer| {
        cecil_anim::media_playback_range(layer, scene.duration).map_or(0.0, |r| r.duration)
    };
    (scene.layers.iter())
        .filter(|l| l.layer_type == LayerType::Audio && !l.src.is_empty() && l.volume > 0.0)
        .filter(|l| !is_move_layer(l) && !is_effect(l) && !spoken.contains(&l.id))
        .filter(|l| l.remix.is_some() || seconds(l) >= SHORTEST_SONG)
        .max_by(|a, b| {
            (is_measured(a).cmp(&is_measured(b))).then(seconds(a).total_cmp(&seconds(b)))
        })
}

/// The length of the sound on `layer` is known; without one it seems to play the whole scene.
pub fn is_measured(layer: &Layer) -> bool {
    layer.media_duration > 0.0 || layer.media_source_duration > 0.0
}

/// Takes every mix off the song on `layer`.
pub fn without_mixes(layer: &mut Layer) {
    layer.animations.retain(|a| PartMix::read(a).is_none());
}

fn refuse(why: impl std::fmt::Display) -> AudioPlanError {
    AudioPlanError::Plan(format!("mix_song: {why}"))
}

/// A time of the op in seconds: a number, "bar 9", "beat 33" or a cue's name.
fn time_of(
    doc: &Document,
    grid: &SongGrid,
    field: &str,
    said: &Value,
) -> Result<f64, AudioPlanError> {
    if let Some(time) = said.as_f64().filter(|t| t.is_finite() && *t >= 0.0) {
        return Ok(time);
    }
    let text = said.as_str().unwrap_or_default().trim();
    let numbered = |word: &str| text.strip_prefix(word)?.trim().parse::<usize>().ok();
    let beats: Vec<f64> = grid.beats.iter().map(|beat| beat.0).collect();
    for (word, times) in [("bar", &grid.bars), ("beat", &beats)] {
        let Some(number) = numbered(word) else {
            continue;
        };
        if times.is_empty() {
            return Err(refuse(format!(
                "no {word}s are marked yet: detect_beats {{layer}} on the song first, or give seconds"
            )));
        }
        return (number.checked_sub(1))
            .and_then(|at| times.get(at).copied())
            .ok_or_else(|| {
                refuse(format!(
                    "{field}: the video has {word}s 1 to {}",
                    times.len()
                ))
            });
    }
    let name = text.strip_prefix("cue:").unwrap_or(text);
    let cues = doc.cues.iter().flatten();
    (cues.into_iter().find(|cue| cue.name == name))
        .map(|cue| cue.time)
        .ok_or_else(|| {
            refuse(format!(
                "{field} is seconds of the video, \"bar 9\", \"beat 33\" or a cue's name"
            ))
        })
}

/// The levels of a lane: one that is held, or up to 32 spread evenly over the stretch.
fn levels_of(name: &str, said: &Value) -> Result<(SongPart, Vec<f64>), AudioPlanError> {
    let part = (SongPart::ALL.into_iter().find(|part| part.name() == name))
        .ok_or_else(|| refuse("lanes are drums, bass, vocals and other"))?;
    let list = match said {
        Value::Array(list) => list.clone(),
        one => vec![one.clone()],
    };
    let levels: Vec<f64> = (list.iter())
        .filter_map(Value::as_f64)
        .filter(|level| (0.0..=LOUDEST).contains(level))
        .collect();
    if levels.is_empty() || levels.len() != list.len() || levels.len() > MOST_LEVELS {
        return Err(refuse(format!(
            "{name} is a level from 0 (off) to {LOUDEST} (1 is as recorded), or a list of up to {MOST_LEVELS} spread over the stretch"
        )));
    }
    Ok((part, levels))
}

/// `old` without the stretch `from..to` of `part`, and `new` in its place.
fn mixed(old: Vec<PartMix>, new: &PartMix, fade: f64, original: bool) -> Vec<PartMix> {
    let (from, to) = (new.from(), new.to());
    let (mut kept, same): (Vec<_>, Vec<_>) = old.into_iter().partition(|m| m.part != new.part);
    let mut before: Vec<PartMix> = same.iter().filter_map(|m| m.between(0.0, from)).collect();
    let mut after: Vec<PartMix> = (same.iter())
        .filter_map(|m| m.between(to, f64::MAX))
        .collect();
    let level = |mixes: &[PartMix], at: f64| mixes.iter().find_map(|m| m.level(at)).unwrap_or(1.0);
    if original {
        // What is left of an earlier mix on each side goes back to the recording by itself.
        for mix in before.iter_mut().filter(|m| (m.to() - from).abs() < TOUCH) {
            mix.points.push((from + fade, 1.0));
        }
        for mix in after.iter_mut().filter(|m| (m.from() - to).abs() < TOUCH) {
            mix.points.insert(0, (to - fade, 1.0));
        }
    } else {
        let mut new = new.clone();
        let last = new.points.len() - 1;
        new.points[0].1 = level(&before, from);
        new.points[last].1 = level(&after, to);
        kept.push(new);
    }
    kept.extend(before);
    kept.extend(after);
    kept
}

/// Apply `mix_song` to `document`.
pub fn apply_mix_song(
    document: &mut Document,
    op: &MixSongOp,
) -> Result<MixSongReceipt, AudioPlanError> {
    let scene_at = (document.scenes.iter())
        .position(|scene| scene.id == op.scene_id)
        .ok_or_else(|| refuse(format!("scene {} was not found", op.scene_id)))?;
    let why = op.why.trim();
    if why.is_empty() || why.chars().count() > LONGEST_WHY {
        return Err(refuse(format!(
            "why is needed, up to {LONGEST_WHY} characters: the person reads it in the app, such as \"The screen goes dark here\""
        )));
    }
    if op.lanes.is_empty() {
        return Err(refuse(
            "lanes says what changes, such as {drums:0} or {vocals:[1,0.2]}",
        ));
    }
    let lanes: Vec<(SongPart, Vec<f64>)> = (op.lanes.iter())
        .map(|(name, said)| levels_of(name, said))
        .collect::<Result<_, _>>()?;

    let grid = song_grid(document);
    let fps = op.fps.unwrap_or(30.0);
    let placed = |field: &str, said: &Value| {
        let time = time_of(document, &grid, field, said)?;
        Ok::<_, AudioPlanError>(match op.snap {
            Some(false) => (time, None),
            _ => {
                let (time, on, _) = snap_to_song(&grid, time, fps);
                (time, on)
            }
        })
    };
    let scene = &document.scenes[scene_at];
    let (from, from_on) = placed("from", &op.from)?;
    let (to, to_on) = placed("to", &op.to)?;
    let to = to.min(scene.duration);
    if to - from < SHORTEST {
        return Err(refuse(format!(
            "to ({} s) must be after from ({} s), inside the video's {} s",
            round2(to),
            round2(from),
            round2(scene.duration)
        )));
    }
    let song = song_layer_for(scene, op.layer_id.as_deref(), from)?.clone();
    let pieces: Vec<String> = (song_pieces_for_src(scene, &song.src).iter())
        .map(|piece| piece.id.clone())
        .collect();

    let fade = (op.fade.unwrap_or(FADE)).clamp(0.002, (to - from) / 2.0);
    let start = (from - fade).max(0.0);
    let id = new_id();
    let mut said = Vec::new();
    let mut made = Vec::new();
    for (part, levels) in lanes {
        let original = levels.iter().all(|level| *level == 1.0);
        let (first, end) = (from.max(start + 0.001), to - fade);
        let step = (end - first) / (levels.len().max(2) - 1) as f64;
        let held = if levels.len() == 1 {
            vec![levels[0]; 2]
        } else {
            levels.clone()
        };
        let mut points = vec![(start, 1.0)];
        points
            .extend((held.iter().enumerate()).map(|(i, level)| (first + step * i as f64, *level)));
        points.push((to, 1.0));
        said.push(match (original, levels.as_slice()) {
            (true, _) => format!("{} as recorded", part.name()),
            (_, [0.0]) => format!("{} off", part.name()),
            (_, levels) => {
                let levels: Vec<String> = levels.iter().map(f64::to_string).collect();
                format!("{} {}", part.name(), levels.join(" to "))
            }
        });
        made.push((
            PartMix {
                id: id.clone(),
                part,
                why: why.to_string(),
                points,
            },
            original,
        ));
    }

    // Every piece holds the whole mix, so it stays when the song is cut again.
    let mut mixes = song_mixes(&song);
    for (new, original) in &made {
        mixes = mixed(mixes, new, fade, *original);
    }
    for layer in &mut document.scenes[scene_at].layers {
        if pieces.contains(&layer.id) {
            without_mixes(layer);
            layer
                .animations
                .extend(mixes.iter().map(PartMix::animation));
        }
    }
    let on = |on: Option<String>| on.map_or_else(String::new, |on| format!(" ({on})"));
    Ok(MixSongReceipt {
        from: round3(from),
        to: round3(to),
        layers: pieces,
        summary: format!(
            "{} from {} s{} to {} s{}: {why}",
            said.join(", "),
            round2(from),
            on(from_on),
            round2(to),
            on(to_on)
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cecil_anim::Loudness;
    use cecil_schema::{LayerType, create_document, create_layer_with_id, create_scene_with_id};

    fn song() -> Document {
        let mut layer = create_layer_with_id(LayerType::Audio, "song");
        layer.src = "/api/media/song.mp3".to_string();
        layer.media_duration = 20.0;
        let mut scene = create_scene_with_id("s");
        scene.duration = 20.0;
        scene.layers = vec![layer];
        let mut document = create_document();
        document.scenes = vec![scene];
        let beats = (0..40).map(|i| {
            json!({ "name": format!("b{i}"), "time": i as f64 * 0.5, "kind": "beat", "downbeat": i % 4 == 0 })
        });
        document.cues = serde_json::from_value(Value::Array(beats.collect())).unwrap();
        document
    }

    fn mix(document: &mut Document, op: Value) -> Result<MixSongReceipt, AudioPlanError> {
        let mut op = op;
        op["sceneId"] = json!("s");
        apply_mix_song(document, &serde_json::from_value(op).unwrap())
    }

    fn level(document: &Document, part: SongPart, time: f64) -> f64 {
        let layer = &document.scenes[0].layers[0];
        Loudness::of_part(layer, part).at(layer, time)
    }

    #[test]
    fn a_part_stops_on_the_bar_and_says_why() {
        let mut document = song();
        let done = mix(
            &mut document,
            json!({ "from": "bar 3", "to": "bar 5", "lanes": { "drums": 0, "vocals": [1, 0.2] },
                "why": "The screen goes dark here" }),
        )
        .unwrap();
        assert_eq!((done.from, done.to), (4.0, 8.0));
        assert!(
            done.summary
                .starts_with("drums off, vocals 1 to 0.2 from 4 s (a bar line)")
        );
        for (time, drums) in [(3.9, 1.0), (4.0, 0.0), (7.9, 0.0), (8.0, 1.0), (12.0, 1.0)] {
            let heard = level(&document, SongPart::Drums, time);
            assert!((heard - drums).abs() < 0.01, "drums at {time}: {heard}");
        }
        assert!((level(&document, SongPart::Vocals, 5.985) - 0.6).abs() < 0.01);
        assert_eq!(level(&document, SongPart::Bass, 6.0), 1.0);
        let mixes = song_mixes(&document.scenes[0].layers[0]);
        assert!(
            mixes
                .iter()
                .all(|m| m.why == "The screen goes dark here" && m.id == mixes[0].id)
        );
    }

    #[test]
    fn a_later_mix_takes_the_place_of_an_earlier_one_and_the_recording_can_come_back() {
        let mut document = song();
        let drums = |from: f64, to: f64, level: f64| json!({ "from": from, "to": to, "lanes": { "drums": level }, "why": "A calm part" });
        mix(&mut document, drums(2.0, 10.0, 0.5)).unwrap();
        mix(&mut document, drums(4.0, 6.0, 0.0)).unwrap();
        let heard = |document: &Document| {
            [1.0, 3.0, 5.0, 7.0, 11.0]
                .map(|time| (level(document, SongPart::Drums, time) * 100.0).round())
        };
        assert_eq!(heard(&document), [100.0, 50.0, 0.0, 50.0, 100.0]);
        mix(&mut document, drums(4.0, 8.0, 1.0)).unwrap();
        assert_eq!(heard(&document), [100.0, 50.0, 100.0, 100.0, 100.0]);
        assert!((level(&document, SongPart::Drums, 9.0) - 0.5).abs() < 0.01);
        mix(&mut document, drums(0.0, 20.0, 1.0)).unwrap();
        assert!(document.scenes[0].layers[0].animations.is_empty());
    }

    #[test]
    fn what_cannot_be_mixed_is_told_and_changes_nothing() {
        let mut document = song();
        let before = document.clone();
        for (op, told) in [
            (
                json!({ "from": 1, "to": 2, "lanes": { "drums": 0 } }),
                "why is needed",
            ),
            (
                json!({ "from": 1, "to": 2, "lanes": { "piano": 0 }, "why": "x" }),
                "lanes are",
            ),
            (
                json!({ "from": 1, "to": 2, "lanes": { "drums": 9 }, "why": "x" }),
                "drums is a level",
            ),
            (
                json!({ "from": 2, "to": 1, "lanes": { "drums": 0 }, "why": "x" }),
                "must be after",
            ),
            (
                json!({ "from": "bar 99", "to": 1, "lanes": { "drums": 0 }, "why": "x" }),
                "bars 1 to 10",
            ),
        ] {
            let error = mix(&mut document, op).unwrap_err().to_string();
            assert!(error.contains(told), "{error}");
        }
        assert_eq!(document, before);
    }
}
