//! Which fields of an edit op are seconds of the video. An effect moves in time with its shot, so
//! these move and nothing else does: seconds of a file, a place on a floor (`at:[x, z]`) and
//! lengths stay. An op whose times cannot all be told apart is refused, never moved wrongly.

use serde_json::{Map, Value};

use super::r3;
use crate::op_list::known_op;

/// The fields of `op` that are seconds of the video; `[]` is every item of a list. None: it is
/// timed by something that does not move with a shot (the song, the whole video, another video).
fn fields_of(op: &str) -> Option<&'static [&'static str]> {
    Some(match op {
        "add_layer" | "update_layer" => &[
            "start",
            "end",
            "until",
            "properties.start",
            "properties.mediaStart",
            "animations[].start",
            "properties.animations[].start",
        ],
        "update_layers" => &["properties.mediaStart"],
        "add_animation" => &["start", "animation.start"],
        "update_animation" | "update_animations" => &["start", "properties.start"],
        "move" | "recipe" => &["at", "until", "*[].at", "*[].end"],
        "transition" | "frame" | "set_cue" | "duplicate_layers" | "place" | "match_color"
        | "match_cut" | "make_sound" | "place_sounds" | "use_piece" | "shift" => &["at"],
        "set_cues" => &["cues[].time", "cues[].at"],
        "song_move" => &["at", "moves[].at"],
        "mark_subject" => &["t"],
        "remix_song" => &["start"],
        "keep_line" | "lip_sync" | "mix_song" => &["from", "to"],
        "split_layer" => &["at", "from", "to"],
        "cut_speech" => &["spans[].from", "spans[].to"],
        "cut_out" => &[
            "at",
            "until",
            "keep[].from",
            "keep[].to",
            "drop[].from",
            "drop[].to",
        ],
        "pose" => &["start", "until", "moves[].start"],
        "shoot" => &["until", "shots[].at"],
        "bend_time" => &["moves[].at", "moves[].to"],
        "add_captions" | "focus_on" => &["start", "end"],
        "fly_to" | "add_side" => &["start"],
        "trace_image" | "copy_animations" | "apply_text_effect" => &["time"],
        "update_scene" => &["properties.rests[].at", "properties.rests[].until"],
        "fit_music" | "retime" | "borrow_rhythm" | "detect_beats" | "set_data" | "sync_clips"
        | "place_broll" | "compose_footage" | "format" | "variants" | "use_template"
        | "pick_variant" | "add_sequence" | "copy_layers" | "copy_scene" | "add_scene"
        | "bulk_create" | "insert_component" => return None,
        _ => &[],
    })
}

/// True when an op has a time in a field that means different things from one use to the next.
fn unclear(op: &str, given: &Map<String, Value>) -> bool {
    let has = |key: &str| given.get(key).is_some_and(|value| !value.is_null());
    match op {
        // Seconds of the speech, the file or the video.
        "add_captions" => ["from", "to", "offset", "words", "timing"]
            .into_iter()
            .any(has),
        // On a camera's track.
        "pin" => has("at"),
        "trace_image" => has("time") && has("media"),
        // Without `at` the piece plays when it was saved.
        "use_piece" => !has("at") && !has("change"),
        // velocity counts its times from `at`.
        "move" => has("times") && given["name"] != "velocity",
        _ => false,
    }
}

/// `ops` with every time in them `by` seconds later. The error is the op that cannot move.
pub(super) fn moved(ops: &[Value], by: f64) -> Result<Vec<Value>, String> {
    let mut ops = ops.to_vec();
    if by.abs() > 1e-9 {
        ops.iter_mut().try_for_each(|op| move_op(op, by))?;
    }
    Ok(ops)
}

fn move_op(op: &mut Value, by: f64) -> Result<(), String> {
    let word = op["op"]
        .as_str()
        .or(op["type"].as_str())
        .unwrap_or_default();
    let name = known_op(word).unwrap_or(word).to_string();
    let Some(given) = op.as_object_mut() else {
        return Ok(());
    };
    let fields = fields_of(&name).filter(|_| !unclear(&name, given));
    let fields = fields.ok_or_else(|| name.clone())?;
    let moved = fields
        .iter()
        .all(|field| shift(given, &field.split('.').collect::<Vec<_>>(), by));
    if !moved {
        return Err(name);
    }
    // The layers of a group are written as ops of their own.
    let children = given.get_mut("children").and_then(Value::as_array_mut);
    for child in children.into_iter().flatten().filter(|c| c.is_object()) {
        let known = child.get("op").is_some();
        child["op"] = serde_json::json!("add_layer");
        let moved = move_op(child, by);
        if !known && let Some(child) = child.as_object_mut() {
            child.remove("op");
        }
        moved?;
    }
    Ok(())
}

/// Moves the times at the end of `path`; false when one cannot move.
fn shift(holder: &mut Map<String, Value>, path: &[&str], by: f64) -> bool {
    let Some((step, rest)) = path.split_first() else {
        return true;
    };
    let into = |value: &mut Value| match value {
        Value::Object(inner) if !rest.is_empty() => shift(inner, rest, by),
        Value::Array(list) if rest.is_empty() => list.iter_mut().all(|time| later(time, by)),
        _ if !rest.is_empty() => true,
        time => later(time, by),
    };
    match step.strip_suffix("[]") {
        None => holder.get_mut(*step).is_none_or(into),
        Some(name) => (holder.iter_mut())
            .filter(|(key, _)| name == "*" || *key == name)
            .filter_map(|(_, value)| value.as_array_mut())
            .flatten()
            .filter(|item| item.is_object())
            .all(into),
    }
}

/// One time: a number, or text such as "2s". A cue or another layer it names (`cue:drop`,
/// `title+0.4`) stays; a frame number (`f12`) cannot move.
fn later(time: &mut Value, by: f64) -> bool {
    let seconds = match time {
        Value::String(text) => {
            let text = text.trim();
            let frame = text
                .strip_prefix('f')
                .is_some_and(|n| n.parse::<f64>().is_ok());
            if frame {
                return false;
            }
            text.trim_end_matches('s').trim().parse::<f64>().ok()
        }
        ref time => time.as_f64(),
    };
    if let Some(seconds) = seconds {
        *time = serde_json::json!(r3(seconds + by));
    }
    true
}
