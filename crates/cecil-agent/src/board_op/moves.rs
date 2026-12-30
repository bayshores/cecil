//! A shot's move in the build: what cecil places by itself, and the call that places the rest.

use super::*;

/// What a planned move becomes.
pub(super) enum Planned {
    /// A camera push: the frame op on the shot's layer.
    Frame {
        layer: String,
        rect: [f64; 4],
        at: f64,
        dur: f64,
    },
    /// A move op on the built layers.
    Move(Map<String, Value>),
}

pub(super) struct PlannedMove {
    pub(super) n: usize,
    pub(super) name: String,
    pub(super) op: Option<Planned>,
    pub(super) said: Option<String>,
    pub(super) reason: String,
    pub(super) call: Option<String>,
    pub(super) layer: Option<String>,
    pub(super) cue: f64,
    pub(super) dur: f64,
    pub(super) before: Option<String>,
}

/// A camera push on a footage shot: the 2D camera from the crop to PUSH_KEEP of it over the whole
/// shot, toward the subject box.
fn push_op(
    shot: &Value,
    layer: Option<&str>,
    file: Option<&BuildFile>,
    frame: (f64, f64),
) -> Option<(Planned, String)> {
    let layer = layer?;
    if shot["media"].as_str() == Some(NONE) {
        return None;
    }
    let crop = crop_of(shot);
    let [x, y, w, h] = crop.unwrap_or([0.0, 0.0, 100.0, 100.0]);
    let box_ = shot["subject"]["boxes"]
        .get(0)
        .and_then(subject_box)
        .or_else(|| subject_box(&shot["subject"]["box"]));
    let (cx, cy) = match box_ {
        Some(b) => (b[0] + b[2] / 2.0, b[1] + b[3] / 2.0),
        None => (x + w / 2.0, y + h / 2.0),
    };
    let height = h * PUSH_KEEP;
    let ratio = file
        .filter(|f| f.width > 0.0 && f.height > 0.0)
        .map(|f| (frame.0 / frame.1) / (f.width / f.height));
    let width = match (crop, ratio) {
        (Some(_), Some(r)) => (height * r).min(100.0),
        _ => w * PUSH_KEEP,
    };
    let (low, high) = if width <= w {
        (x, x + w - width)
    } else {
        (0.0, 100.0 - width)
    };
    let left = (cx - width / 2.0).max(low).min(high);
    let top = (cy - height / 2.0).max(y).min(y + h - height);
    let rect = [left, top, width, height].map(|v| round(v, 2));
    let cue = r3(shot["cue"].as_f64().unwrap_or(0.0));
    let dur = r3(shot["dur"].as_f64().unwrap_or(0.0));
    let shown: Vec<String> = rect.iter().map(|v| v.to_string()).collect();
    let said = format!(
        "frame rect [{}] over {} s, toward {}",
        shown.join(", "),
        dur,
        if box_.is_some() {
            "the subject box"
        } else {
            "the crop's middle"
        }
    );
    Some((
        Planned::Frame {
            layer: layer.to_string(),
            rect,
            at: cue,
            dur,
        },
        said,
    ))
}

/// impact-accent on a shot: the measured cue on the shot's cue picks its kind; with none, a hit.
fn accent_op(shot: &Value, layer: Option<&str>, cues: &[Value]) -> Option<(Planned, String)> {
    let layer = layer?;
    let cue_at = shot["cue"].as_f64().unwrap_or(0.0);
    let kind_of = |cue: &Value| -> Option<(&str, &str)> {
        let name = cue["name"].as_str().unwrap_or("");
        let song = name.strip_prefix("song-").and_then(|rest| {
            let (word, digits) = rest.rsplit_once('-')?;
            (!digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())).then_some(word)
        });
        if let Some(word) = song
            && cue["fitted"] == json!(true)
        {
            return Some(if ["break", "dropout"].contains(&word) {
                ("dip", "a rest in the song")
            } else {
                ("flash", "a song seam")
            });
        }
        let top = cue["rank"].as_f64() == Some(1.0) || cue["weight"].as_f64().unwrap_or(0.0) >= 0.6;
        (cue["kind"].as_str() == Some("accent") && top).then_some(("flash", "a top accent"))
    };
    let near = cues
        .iter()
        .filter(|c| {
            c["time"]
                .as_f64()
                .is_some_and(|t| (t - cue_at).abs() <= NEAR_CUE)
                && kind_of(c).is_some()
        })
        .min_by(|a, b| {
            let da = (a["time"].as_f64().unwrap_or(0.0) - cue_at).abs();
            let db = (b["time"].as_f64().unwrap_or(0.0) - cue_at).abs();
            da.total_cmp(&db)
        });
    let mut op = Map::new();
    op.insert("type".into(), json!("move"));
    op.insert("name".into(), json!("impact-accent"));
    op.insert("layerId".into(), json!(layer));
    let said = match near.and_then(|c| Some((c, kind_of(c)?))) {
        Some((cue, (kind, what))) => {
            let name = cue["name"].as_str().unwrap_or("");
            op.insert("kind".into(), json!(kind));
            op.insert("at".into(), json!(format!("cue:{name}")));
            format!(
                "{kind} at cue:{name} ({what}, {} s)",
                r3(cue["time"].as_f64().unwrap_or(0.0))
            )
        }
        None => {
            op.insert("kind".into(), json!("hit"));
            op.insert("at".into(), json!(r3(cue_at)));
            format!(
                "hit at {} s (no song seam or accent within 3 frames)",
                r3(cue_at)
            )
        }
    };
    Some((Planned::Move(op), said))
}

/// The move op a shot's designed move becomes, from the move's own fields.
pub(super) fn move_op(
    shot: &Value,
    layer: Option<&str>,
    previous: Option<&str>,
    text: Option<&str>,
    cues: &[Value],
    file: Option<&BuildFile>,
    frame: (f64, f64),
) -> Option<(Planned, Option<String>)> {
    let name = shot["move"]["name"].as_str()?;
    let kind = shot["move"]["kind"].as_str().unwrap_or("");
    if name == "push" && kind == "camera" {
        return push_op(shot, layer, file, frame).map(|(p, s)| (p, Some(s)));
    }
    if name == "impact-accent" {
        return accent_op(shot, layer, cues).map(|(p, s)| (p, Some(s)));
    }
    let sheet = cecil_blocks::scene::moves::sheet_named(name)?;
    let has = |key: &str| sheet.fields.iter().any(|f| f.key == key);
    let mut op = Map::new();
    op.insert("type".into(), json!("move"));
    op.insert("name".into(), json!(sheet.name));
    op.insert("at".into(), json!(r3(shot["cue"].as_f64().unwrap_or(0.0))));
    if has("from") && has("to") {
        op.insert("from".into(), json!(previous?));
        op.insert("to".into(), json!(layer?));
    } else if has("layer") {
        let target = if kind == "type" && text.is_some() {
            text
        } else {
            layer
        };
        op.insert("layerId".into(), json!(target?));
    } else {
        return None;
    }
    Some((Planned::Move(op), None))
}

/// Why compose could not place a shot's move, and the one call that places it.
pub(super) fn unplaced_reason(
    shot: &Value,
    layer: Option<&str>,
    previous: Option<&str>,
    file: Option<&BuildFile>,
    frame: (f64, f64),
    n: usize,
) -> (String, Option<String>) {
    let name = shot["move"]["name"].as_str().unwrap_or("");
    let cue = r3(shot["cue"].as_f64().unwrap_or(0.0));
    if name == "push" {
        if shot["media"].as_str() == Some(NONE) || layer.is_none() {
            return (
                "a push moves footage and this shot has no media".into(),
                Some("library {topic:\"moves\"} lists the moves that fit a text card".into()),
            );
        }
        let call = push_op(shot, layer, file, frame).and_then(|(planned, _)| match planned {
            Planned::Frame {
                layer,
                rect,
                at,
                dur,
            } => Some(format!(
                "edit {{ops:[{}]}}",
                json!({ "op": "frame", "layer": layer, "rect": rect, "at": at, "dur": dur })
            )),
            Planned::Move(_) => None,
        });
        return (
            format!(
                "push is built as kind \"camera\"; this shot says kind \"{}\"",
                shot["move"]["kind"].as_str().unwrap_or("")
            ),
            call,
        );
    }
    let Some(sheet) = cecil_blocks::scene::moves::sheet_named(name) else {
        return (format!("\"{name}\" is not a move op"), None);
    };
    let has = |key: &str| sheet.fields.iter().any(|f| f.key == key);
    if has("from") && has("to") && previous.is_none() {
        return (
            format!("{name} joins the shot before it, and shot {n} has none"),
            Some(format!(
                "put it on a later shot, or give shot {n} move {{none:\"cut\"}} (edit board)"
            )),
        );
    }
    let mut op = json!({ "op": "move", "name": name, "at": cue });
    if let Some(l) = layer {
        op["layer"] = json!(l);
    }
    (
        format!("{name} needs fields only the shot's material gives"),
        Some(format!(
            "edit {{ops:[{op}]}}, plus the fields library {{topic:\"moves\", name:\"{name}\"}} lists"
        )),
    )
}

/// A move of the shot's own: only the agent can write it, so the receipt carries its words and
/// the call that tries programs for it on the built layer.
pub(super) fn own_line(
    n: usize,
    words: &str,
    kind: &str,
    layer: Option<&str>,
    before: Option<&str>,
    (cue, dur): (f64, f64),
    (width, height): (f64, f64),
) -> PlannedMove {
    let sheet = format!("drawn-{n}");
    let call = match before.filter(|_| kind == "transition") {
        // Nothing is built for the shot: the program draws all of it, on a sheet of its own.
        _ if layer.is_none() => format!(
            "edit {{ops:[{}, {}]}}",
            json!({ "op": "add_layer", "layerType": "rectangle", "properties": { "name": sheet, "x": 0, "y": 0, "width": width, "height": height }, "start": cue, "duration": dur }),
            json!({ "op": "add_animation", "layer": sheet, "effect": "program", "code": "<WGSL>", "start": cue, "duration": dur })
        ),
        Some(before) => format!(
            "edit {{ops:[{}]}}",
            json!({ "op": "transition", "name": "program", "out": before, "in": layer, "code": "<WGSL>" })
        ),
        None => format!(
            "look {}",
            json!({ "mode": "variants", "layer": layer, "programs": [{ "name": "<try>", "code": "<WGSL>", "start": cue, "duration": dur }, { "grow": true, "count": 6 }] })
        ),
    };
    PlannedMove {
        n,
        name: format!("\"{words}\""),
        op: None,
        said: None,
        reason: "write it as a GPU program (library {topic:\"guide\", name:\"programs\"})".into(),
        call: Some(call),
        layer: Some(layer.unwrap_or(&sheet).to_string()),
        cue,
        dur,
        before: before.map(str::to_string),
    }
}

/// The receipt's words for a move compose could not place: the reason and the one call.
pub(super) fn unplaced_line(planned: &PlannedMove) -> String {
    let name = &planned.name;
    let layer = planned.layer.as_deref().unwrap_or("");
    let how = planned.call.clone().unwrap_or_else(|| {
        if cecil_anim::presets::preset_definition(name).is_some() {
            format!(
                "edit {{ops:[{}]}}",
                json!({ "op": "add_animation", "layer": layer, "preset": name, "start": planned.cue, "duration": planned.dur })
            )
        } else if cecil_blocks::scene::transitions::TRANSITIONS
            .iter()
            .any(|(t, _)| t == name)
        {
            match &planned.before {
                Some(before) => format!(
                    "edit {{ops:[{}]}}",
                    json!({ "op": "recipe", "name": name, "out": before, "in": layer })
                ),
                None => format!(
                    "give shot {} move {{none:\"cut\"}} (edit board): a transition joins the shot before it",
                    planned.n
                ),
            }
        } else {
            format!("library {{topic:\"moves\", name:\"{name}\"}} for its fields")
        }
    });
    let reason = if planned.reason.is_empty() {
        "no move op of that name"
    } else {
        planned.reason.as_str()
    };
    format!("shot {} {name}: {reason}: {how}", planned.n)
}

/// Runs one move op on the built document through the move op's own checks and expansion.
pub(super) fn run_move(
    svc: &crate::AgentService,
    doc: &Document,
    mut op: Map<String, Value>,
    scene_id: &str,
    codes: &cecil_store::AgentCodes,
    fonts: &FontRegistry,
) -> Result<(Document, Vec<String>), String> {
    let codes = assign_codes(codes, doc, &Default::default());
    let mut resolver = RefResolver::new(doc, &codes);
    op.insert("sceneId".into(), json!(scene_id));
    crate::scene_ops::prepare(&mut op, doc, &mut resolver, scene_id).map_err(|(m, _)| m)?;
    let look_told = Cell::new(false);
    let records = OnceCell::new();
    let expansion = crate::scene_ops::SceneBuilder {
        doc,
        fonts,
        library: svc.media(),
        style: None,
        resolver: &resolver,
        look_told: &look_told,
        records: &records,
    }
    .expand(&Value::Object(op))?;
    let applied = apply_operations(doc, &expansion.operations, &OperationContext::default())
        .map_err(|e| e.to_string())?;
    Ok((applied.document, expansion.notes))
}
