//! Effects: pieces that hold the steps of a look instead of finished layers, so the look can be
//! made again on any clip. `use_piece` fills the steps in for a clip and they run as if the agent
//! had sent them. The layers remember the effect and its settings, so one more `use_piece` with
//! `change` makes it again with other ones.

use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

use cecil_schema::{
    Document, Layer, LayerRecipe, LayerType, PieceCanvas, PieceKind, PieceMedia, Scene,
};
use cecil_store::{SavePieceInput, StoredPiece};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use unicode_segmentation::UnicodeSegmentation;

use crate::AgentService;
use crate::refs::{RefKind, RefResolver, closest};
use crate::types::AgentError;

/// What `recipe.part` says on a layer an effect made.
pub(crate) const PART: &str = "effect";
const MOST_SETTINGS: usize = 8;
const MOST_STEPS: usize = 40;
/// What a step can say about the clip the effect goes on.
const CLIP_BLANKS: &[&str] = &[
    "clip",
    "clip.x",
    "clip.y",
    "clip.width",
    "clip.height",
    "clip.rotation",
    "clip.scale_x",
    "clip.scale_y",
    "clip.start",
    "clip.length",
    "clip.kind",
    "clip.src",
    "clip.offset",
    "clip.short",
];
/// The fields of a step that name layers.
const LAYER_FIELDS: &[&str] = &[
    "layer", "layers", "above", "below", "behind", "parent", "target", "targets",
];

/// What a setting takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    /// Spots on the person or thing, as `cut_out` takes them. Left out: whoever is found.
    Person,
    Color,
    Number,
    Words,
    /// Seconds into the clip, or a share of its length such as "35%".
    Moment,
    /// One place in the picture, [x%, y%]. `$name.x` and `$name.y` are its two numbers.
    Spot,
}

impl Kind {
    /// The parts of a value a step can ask for after a dot.
    fn parts(self) -> &'static [&'static str] {
        match self {
            // All letters but the last, and the last one.
            Kind::Words => &["start", "last"],
            Kind::Spot => &["x", "y"],
            _ => &[],
        }
    }
}

/// One thing a person may choose.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Setting {
    name: String,
    kind: Kind,
    /// The question or name a person reads.
    say: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max: Option<f64>,
}

/// The steps of a look, and what can be chosen in it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Look {
    #[serde(default)]
    settings: Vec<Setting>,
    steps: Vec<Value>,
}

/// An effect that comes with cecil.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Ready {
    pub name: String,
    pub group: String,
    pub description: String,
    /// The words people say for it, for the search.
    pub words: String,
    #[serde(flatten)]
    look: Look,
}

const PROGRAMS: &[(&str, &str)] = &[
    (
        "file:neon-outline.wgsl",
        include_str!("effect_steps/neon-outline.wgsl"),
    ),
    (
        "file:color-copies.wgsl",
        include_str!("effect_steps/color-copies.wgsl"),
    ),
    (
        "file:empty-place.wgsl",
        include_str!("effect_steps/empty-place.wgsl"),
    ),
    (
        "file:turn-to-dust.wgsl",
        include_str!("effect_steps/turn-to-dust.wgsl"),
    ),
    (
        "file:scribbles.wgsl",
        include_str!("effect_steps/scribbles.wgsl"),
    ),
    (
        "file:finish-the-word.wgsl",
        include_str!("effect_steps/finish-the-word.wgsl"),
    ),
    (
        "file:pop-before-the-cut.wgsl",
        include_str!("effect_steps/pop-before-the-cut.wgsl"),
    ),
];

static READY: LazyLock<Vec<Ready>> = LazyLock::new(|| {
    let mut ready: Vec<Ready> = serde_json::from_str(include_str!("effect_steps/ready.json"))
        .expect("ready.json is read by a test");
    for step in ready.iter_mut().flat_map(|effect| &mut effect.look.steps) {
        let file = step.get("code").and_then(Value::as_str);
        if let Some((_, code)) = PROGRAMS.iter().find(|(name, _)| Some(*name) == file) {
            step["code"] = json!(code);
        }
    }
    ready
});

/// The effects that come with cecil.
pub(crate) fn ready() -> &'static [Ready] {
    &READY
}

pub(crate) fn ready_named(name: &str) -> Option<&'static Ready> {
    let named = |effect: &&Ready| effect.name.eq_ignore_ascii_case(name.trim());
    ready().iter().find(named)
}

/// The sentence about the ready effects that hold `search`, for a list of effects.
pub(crate) fn ready_with(search: &str) -> String {
    let said = |effect: &&Ready| {
        let words = format!("{} {} {}", effect.name, effect.description, effect.words);
        words.to_ascii_lowercase().contains(search)
    };
    let names: Vec<&str> = (ready().iter().filter(said))
        .map(|effect| effect.name.as_str())
        .collect();
    if names.is_empty() {
        return String::new();
    }
    format!(
        ". Ready effects for footage (use_piece): {}",
        names.join(", ")
    )
}

impl Ready {
    /// Its name, what it looks like and its settings, for a list.
    pub(crate) fn line(&self) -> String {
        format!(
            "{} (effect): {}. Settings: {}",
            self.name,
            self.description,
            self.look.settings_line(None)
        )
    }

    pub(crate) fn brief(&self) -> Value {
        json!({ "name": self.name, "kind": PieceKind::Steps, "ready": true, "group": self.group,
            "description": self.description, "settings": self.look.settings })
    }
}

/// An effect by its name: one saved in the workspace, else one that comes with cecil. `None` for a
/// piece of finished layers and for a name nothing has.
fn find(svc: &AgentService, name: &str) -> Option<(String, Look)> {
    match svc.pieces().find(name) {
        Ok(stored) if stored.piece.kind == PieceKind::Steps => {
            let look = serde_json::from_value(stored.piece.envelope).ok()?;
            Some((stored.piece.name, look))
        }
        Ok(_) => None,
        Err(_) => ready_named(name).map(|effect| (effect.name.clone(), effect.look.clone())),
    }
}

impl Look {
    /// Whether a setting fills the blank `name`, itself or with one of its parts.
    fn gives(&self, name: &str) -> bool {
        let (whole, part) = name.split_once('.').unwrap_or((name, ""));
        let parts = self.setting(whole).map(|setting| setting.kind.parts());
        parts.is_some_and(|parts| part.is_empty() || parts.contains(&part))
    }

    fn setting(&self, name: &str) -> Option<&Setting> {
        self.settings.iter().find(|setting| setting.name == name)
    }

    /// "color #39f3ff, glow 1 (0 to 3)": what can be chosen, and what is chosen now.
    fn settings_line(&self, now: Option<&BTreeMap<String, Value>>) -> String {
        let one = |setting: &Setting| {
            let value = now
                .and_then(|now| now.get(&setting.name))
                .or(setting.default.as_ref());
            let shown = match value {
                Some(Value::String(words)) => format!(" {words}"),
                Some(value) => format!(" {value}"),
                None => " [x%,y%] (left out: whoever is found)".to_string(),
            };
            let range = match (setting.min, setting.max) {
                (Some(min), Some(max)) => format!(" ({min} to {max})"),
                _ => String::new(),
            };
            format!("{}{shown}{range}", setting.name)
        };
        let all: Vec<String> = self.settings.iter().map(one).collect();
        all.join(", ")
    }

    /// The layers the steps make, by the names the steps give them.
    fn made_names(&self) -> Vec<&str> {
        let makes = |step: &&Value| {
            step.get("layer").is_none() || matches!(kind_of(step), "cut_out" | "duplicate_layers")
        };
        let named = self.steps.iter().filter(makes);
        named.filter_map(|step| step["name"].as_str()).collect()
    }

    /// Refuses an effect that could not be used: a blank nothing fills, a setting nothing reads.
    fn check(&self) -> Result<(), String> {
        if self.steps.is_empty() || self.steps.len() > MOST_STEPS {
            return Err(format!("An effect has 1 to {MOST_STEPS} steps."));
        }
        if self.settings.len() > MOST_SETTINGS {
            return Err(format!(
                "An effect has up to {MOST_SETTINGS} settings: keep what people would change."
            ));
        }
        let known = crate::op_list::all_known_ops();
        for step in &self.steps {
            let op = kind_of(step);
            if op == "use_piece" || !known.iter().any(|name| name == op) {
                return Err(format!("A step can not be \"{op}\"."));
            }
        }
        if self.made_names().is_empty() {
            return Err("The steps make no layer with a name. Name the layers they add, so the effect can be changed later.".into());
        }
        let mut used = HashSet::new();
        for step in &self.steps {
            blanks(step, &mut used);
        }
        if !used.iter().any(|name| CLIP_BLANKS.contains(&name.as_str())) {
            return Err("No step says $clip, so the effect would go on nothing. Write \"$clip\" where the steps name the clip.".into());
        }
        for name in &used {
            if !CLIP_BLANKS.contains(&name.as_str()) && !self.gives(name) {
                return Err(format!(
                    "A step uses ${name}, but no setting has that name. Settings: {}. The clip gives ${}.",
                    self.names().join(", "),
                    CLIP_BLANKS.join(", $")
                ));
            }
        }
        for setting in &self.settings {
            let name = &setting.name;
            let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
            if name.is_empty() || !name.chars().all(plain) {
                return Err(format!(
                    "A setting's name is lowercase letters, digits and _, not \"{name}\"."
                ));
            }
            let part = format!("{name}.");
            if !used.iter().any(|one| one == name || one.starts_with(&part)) {
                return Err(format!(
                    "No step uses ${name}, so changing it does nothing."
                ));
            }
            match (&setting.default, setting.kind) {
                (None, Kind::Person) => {}
                (None, _) => return Err(format!("{name} needs a default.")),
                (Some(value), _) => {
                    setting.read(value, 36_000.0)?;
                }
            }
        }
        Ok(())
    }

    fn names(&self) -> Vec<String> {
        self.settings.iter().map(|s| s.name.clone()).collect()
    }
}

impl Setting {
    /// A value as the steps use it, or the sentence that refuses it. `length` is the clip's.
    fn read(&self, value: &Value, length: f64) -> Result<Value, String> {
        let name = &self.name;
        match self.kind {
            Kind::Person => Ok(match value.as_array() {
                // [x, y] is one spot; a list of spots is as cut_out takes it.
                Some(spot) if spot.iter().all(Value::is_number) => json!([value]),
                Some(_) => value.clone(),
                None => json!([value]),
            }),
            Kind::Color => (value.as_str().filter(|c| crate::cutout_op::is_hex(c)))
                .map(|color| json!(color))
                .ok_or_else(|| format!("{name} is a color such as \"#ff3d9a\", not {value}.")),
            Kind::Words => (value.as_str().filter(|words| !words.trim().is_empty()))
                .map(|words| json!(words))
                .ok_or_else(|| format!("{name} takes words, not {value}.")),
            Kind::Spot => (value.as_array())
                .filter(|spot| {
                    let on = |n: &Value| n.as_f64().is_some_and(|n| (0.0..=100.0).contains(&n));
                    spot.len() == 2 && spot.iter().all(on)
                })
                .map(|_| value.clone())
                .ok_or_else(|| {
                    format!(
                        "{name} is a place in the picture, [x%, y%] such as [50, 20], not {value}."
                    )
                }),
            Kind::Number => {
                let (min, max) = (
                    self.min.unwrap_or(f64::NEG_INFINITY),
                    self.max.unwrap_or(f64::INFINITY),
                );
                (value.as_f64().filter(|n| (min..=max).contains(n)))
                    .map(|_| value.clone())
                    .ok_or_else(|| format!("{name} is a number from {min} to {max}, not {value}."))
            }
            Kind::Moment => {
                let share = (value.as_str())
                    .and_then(|words| words.strip_suffix('%')?.trim().parse::<f64>().ok())
                    .map(|share| share / 100.0 * length);
                (share.or(value.as_f64()))
                    .filter(|second| (0.0..=length.max(1.0)).contains(second))
                    .map(|second| json!(round(second)))
                    .ok_or_else(|| {
                        format!(
                            "{name} is a second of the clip (0 to {}) or a share of it such as \"35%\", not {value}.",
                            round(length)
                        )
                    })
            }
        }
    }
}

fn round(seconds: f64) -> f64 {
    (seconds * 1000.0).round() / 1000.0
}

fn kind_of(op: &Value) -> &str {
    let kind = op.get("op").or_else(|| op.get("type"));
    kind.and_then(Value::as_str).unwrap_or_default()
}

/// The name after a `$` at the start of `text`.
fn blank_at(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('$')?;
    let part = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.';
    let end = rest.find(|c| !part(c)).unwrap_or(rest.len());
    let name = rest[..end].trim_end_matches('.');
    (!name.is_empty()).then_some(name)
}

/// Every blank in the texts of `value`.
fn blanks(value: &Value, found: &mut HashSet<String>) {
    match value {
        Value::String(text) => {
            for (at, _) in text.match_indices('$') {
                found.extend(blank_at(&text[at..]).map(str::to_string));
            }
        }
        Value::Array(items) => items.iter().for_each(|item| blanks(item, found)),
        Value::Object(fields) => fields.values().for_each(|item| blanks(item, found)),
        _ => {}
    }
}

/// The parts of a value, by the names steps ask for them.
fn parts_of(kind: Kind, value: &Value) -> Vec<Value> {
    match kind {
        Kind::Spot => value.as_array().cloned().unwrap_or_default(),
        Kind::Words => {
            let words = value.as_str().unwrap_or_default().trim();
            // A letter with its accents and signs is one letter.
            let last = words.graphemes(true).next_back().unwrap_or_default();
            // A text layer can not be empty: a word of one letter starts with a space.
            let start = words.strip_suffix(last).filter(|start| !start.is_empty());
            vec![json!(start.unwrap_or(" ")), json!(last)]
        }
        _ => Vec::new(),
    }
}

/// A sum such as "1.3 - 0.36 * 2", worked out from left to right. `None` when it is not one.
fn sum(text: &str) -> Option<f64> {
    let mut words = text.split_whitespace();
    let mut total: f64 = words.next()?.parse().ok()?;
    while let Some(sign) = words.next() {
        let next: f64 = words.next()?.parse().ok()?;
        total = match sign {
            "+" => total + next,
            "-" => total - next,
            "*" => total * next,
            "/" if next != 0.0 => total / next,
            _ => return None,
        };
    }
    Some(round(total))
}

/// `value` with its blanks filled in. A text that starts with "= " is a sum: its result is used. A text that is one blank becomes the value itself, and
/// `None` when that has none: its field is then left out.
fn filled(value: &Value, values: &BTreeMap<String, Value>) -> Option<Value> {
    Some(match value {
        Value::String(text) => {
            if let Some(name) = blank_at(text).filter(|name| name.len() + 1 == text.len()) {
                return values.get(name).cloned();
            }
            let mut out = String::new();
            let mut rest = text.as_str();
            while let Some(at) = rest.find('$') {
                out.push_str(&rest[..at]);
                rest = &rest[at..];
                let name = blank_at(rest).unwrap_or_default();
                match values.get(name) {
                    Some(Value::String(words)) => out.push_str(words),
                    Some(other) => out.push_str(&other.to_string()),
                    None => out.push_str(&rest[..=name.len()]),
                }
                rest = &rest[name.len() + 1..];
            }
            out.push_str(rest);
            match out.strip_prefix("= ").and_then(sum) {
                Some(total) => json!(total),
                None => json!(out),
            }
        }
        Value::Array(items) => {
            Value::Array(items.iter().filter_map(|v| filled(v, values)).collect())
        }
        Value::Object(fields) => {
            let filled = fields
                .iter()
                .filter_map(|(k, v)| Some((k.clone(), filled(v, values)?)));
            Value::Object(filled.collect())
        }
        other => other.clone(),
    })
}

/// The boxes [x, y, width, height] among a cut-out's spots become its `keep`: thin things a person
/// holds, such as a pole, are often missed.
fn keep_boxes(cut_out: &mut serde_json::Map<String, Value>) {
    let is_box = |v: &Value| v.get("box").is_some() || v.as_array().is_some_and(|b| b.len() == 4);
    let Some(Value::Array(marks)) = cut_out.remove("points") else {
        return;
    };
    let (boxes, spots): (Vec<Value>, Vec<Value>) = marks.into_iter().partition(is_box);
    for (field, marks) in [("keep", boxes), ("points", spots)] {
        if !marks.is_empty() {
            cut_out.insert(field.into(), json!(marks));
        }
    }
}

/// Puts the effect's own name before the layers its steps make, wherever a step names them, so
/// two effects in one video never share a layer.
fn own_names(step: &mut Value, made: &[&str], instance: &str) {
    let rename = |value: &mut Value| {
        if let Some(name) = value.as_str().filter(|name| made.contains(name)) {
            *value = json!(format!("{instance} {name}"));
        }
    };
    let makes = step.get("layer").is_none() || kind_of(step) == "cut_out";
    let Some(fields) = step.as_object_mut() else {
        return;
    };
    for (key, value) in fields.iter_mut() {
        if LAYER_FIELDS.contains(&key.as_str()) || (key == "name" && makes) {
            match value {
                Value::Array(items) => items.iter_mut().for_each(rename),
                one => rename(one),
            }
        } else if key == "inputs"
            && let Some(inputs) = value.as_object_mut()
        {
            inputs.values_mut().for_each(rename);
        }
    }
}

/// An edit's ops with every effect in them written out.
pub(crate) struct Expanded {
    pub ops: Vec<Value>,
    /// For each op, the number of the op the agent sent that it came from.
    pub sources: Vec<usize>,
    made: Vec<Made>,
}

/// One effect of this edit.
struct Made {
    scene: String,
    names: Vec<String>,
    recipe: LayerRecipe,
    note: String,
}

/// Writes out each `use_piece` that names an effect. A refusal comes with its op's number.
pub(crate) fn expand(
    svc: &AgentService,
    doc: &Document,
    resolver: &RefResolver,
    default_scene: &str,
    ops: Vec<Value>,
) -> Result<Expanded, (usize, String)> {
    let mut out = Expanded {
        ops: Vec::with_capacity(ops.len()),
        sources: Vec::with_capacity(ops.len()),
        made: Vec::new(),
    };
    for (number, op) in ops.into_iter().enumerate() {
        let steps = if kind_of(&op) == "use_piece" {
            write_out(svc, doc, resolver, default_scene, &op, &out.made).map_err(|e| (number, e))?
        } else {
            None
        };
        let steps = match steps {
            None => vec![op],
            Some((steps, made)) => {
                out.made.push(made);
                steps
            }
        };
        out.sources.resize(out.sources.len() + steps.len(), number);
        out.ops.extend(steps);
    }
    Ok(out)
}

/// The layers `instance` made, and the effect and settings they remember.
fn made_by<'a>(doc: &'a Document, instance: &str) -> Option<(&'a str, Vec<&'a Layer>)> {
    let own = |layer: &&Layer| {
        let recipe = layer.recipe.as_ref();
        recipe.is_some_and(|r| {
            r.part.as_deref() == Some(PART) && r.instance.eq_ignore_ascii_case(instance)
        })
    };
    doc.scenes.iter().find_map(|scene| {
        let layers: Vec<&Layer> = scene.layers.iter().filter(own).collect();
        (!layers.is_empty()).then_some((scene.id.as_str(), layers))
    })
}

type WrittenOut = Option<(Vec<Value>, Made)>;

fn write_out(
    svc: &AgentService,
    doc: &Document,
    resolver: &RefResolver,
    default_scene: &str,
    op: &Value,
    made_before: &[Made],
) -> Result<WrittenOut, String> {
    let word = |key: &str| {
        op.get(key)
            .and_then(Value::as_str)
            .filter(|w| !w.is_empty())
    };
    let change = word("change");
    let before = match change {
        None => None,
        Some(instance) => Some(made_by(doc, instance).ok_or_else(|| no_such(doc, instance))?),
    };
    let old = before
        .as_ref()
        .and_then(|(_, layers)| layers[0].recipe.as_ref());
    let Some(name) = old.map(|r| r.name.as_str()).or(word("piece")) else {
        return Ok(None);
    };
    let Some((name, look)) = find(svc, name) else {
        return match old {
            Some(_) => Err(format!(
                "The effect \"{name}\" is no longer saved, so it can not be made again. Its layers stay as they are."
            )),
            None => Ok(None),
        };
    };
    refuse_other_fields(op)?;
    let mut chosen = old.and_then(|r| r.settings.clone()).unwrap_or_default();
    let clip = match (word("clip").or(word("layer")), chosen.remove("clip")) {
        (Some(raw), _) => resolver.resolve(raw, RefKind::Layer).map_err(|e| {
            format!(
                "{} The clip has to be in the video already: add it in an edit before this one.",
                e.message
            )
        })?,
        (None, Some(Value::String(id))) => id,
        _ => only_clip(doc, resolver, word("scene").unwrap_or(default_scene), &name)?,
    };
    let (scene, layer) = (doc.scenes.iter())
        .find_map(|scene| Some((scene, scene.layers.iter().find(|l| l.id == clip)?)))
        .ok_or("The clip this effect was on is gone. Name another: clip:\"<layer>\".")?;
    let (from, to) =
        cecil_anim::shown_range(layer, scene.duration).unwrap_or((0.0, scene.duration));
    let length = round(to - from);

    let given = op.get("values").and_then(Value::as_object);
    if op.get("values").is_some() && given.is_none() {
        return Err("values holds the settings by name: values:{\"color\":\"#ff3d9a\"}.".into());
    }
    for (key, value) in given.into_iter().flatten() {
        let setting = look.setting(key).ok_or_else(|| {
            let names = look.names();
            let near = closest(key, &names, 1);
            let near = near
                .first()
                .map(|n| format!(" Did you mean {n}?"))
                .unwrap_or_default();
            format!(
                "\"{name}\" has no setting \"{key}\".{near} It has: {}.",
                look.settings_line(None)
            )
        })?;
        if value.is_null() {
            chosen.remove(key);
        } else {
            setting.read(value, length)?;
            chosen.insert(key.clone(), value.clone());
        }
    }
    let mut values = BTreeMap::from([
        ("clip".to_string(), json!(layer.id)),
        ("clip.x".to_string(), json!(layer.x)),
        ("clip.y".to_string(), json!(layer.y)),
        ("clip.width".to_string(), json!(layer.width)),
        ("clip.height".to_string(), json!(layer.height)),
        ("clip.rotation".to_string(), json!(layer.rotation)),
        ("clip.scale_x".to_string(), json!(layer.scale_x)),
        ("clip.scale_y".to_string(), json!(layer.scale_y)),
        ("clip.start".to_string(), json!(round(from))),
        ("clip.length".to_string(), json!(length)),
        ("clip.kind".to_string(), json!(layer.layer_type)),
        ("clip.offset".to_string(), json!(layer.media_offset)),
        ("clip.src".to_string(), json!(layer.src)),
        (
            "clip.short".to_string(),
            json!(layer.width.min(layer.height)),
        ),
    ]);
    for setting in &look.settings {
        if let Some(value) = chosen.get(&setting.name).or(setting.default.as_ref()) {
            let value = setting.read(value, length)?;
            for (part, one) in setting
                .kind
                .parts()
                .iter()
                .zip(parts_of(setting.kind, &value))
            {
                values.insert(format!("{}.{part}", setting.name), one);
            }
            values.insert(setting.name.clone(), value);
        }
    }

    let instance = match old {
        Some(recipe) => recipe.instance.clone(),
        None => free_name(doc, word("name").unwrap_or(&name), made_before),
    };
    let made = look.made_names();
    let removed = before.iter().flat_map(|(_, layers)| layers);
    let mut steps: Vec<Value> = removed
        .map(|layer| json!({ "op": "delete_layer", "scene": scene.id, "layer": layer.id }))
        .collect();
    for step in &look.steps {
        let mut step = step.clone();
        own_names(&mut step, &made, &instance);
        let mut step = filled(&step, &values).unwrap_or_default();
        if let Some(fields) = step.as_object_mut() {
            fields.entry("scene").or_insert_with(|| json!(scene.id));
            keep_boxes(fields);
            // The second a spot is on belongs to a spot: whoever is found needs none.
            if fields.get("op").is_some_and(|op| op == "cut_out") && !fields.contains_key("points")
            {
                fields.remove("time");
            }
            if let Some(early) = fields
                .get("start")
                .and_then(Value::as_f64)
                .filter(|s| *s < 0.0)
            {
                return Err(format!(
                    "\"{name}\" starts before \"{}\" does, so that clip needs another shot before it, {} s or longer. Move it later, or name the second clip.",
                    layer.name,
                    round(from - early)
                ));
            }
        }
        steps.push(step);
    }
    let names: Vec<String> = made
        .iter()
        .map(|name| format!("{instance} {name}"))
        .collect();
    // Made again, it goes back to its own place among the layers put on since. A new one goes on
    // top of the effects the clip has, so none of them covers it.
    let under = match &before {
        Some((_, old)) => under(scene, old).map(str::to_string),
        None => top_of(scene, &clip, made_before),
    };
    if let Some(under) = under {
        steps.push(
            json!({ "op": "reorder_layer", "scene": scene.id, "layers": names, "above": under }),
        );
    }
    let person = look.settings.iter().find(|s| s.kind == Kind::Person);
    let unasked = person.filter(|s| !values.contains_key(&s.name));
    let picked = unasked.map_or(String::new(), |s| {
        format!(
            " It took whoever is in the shot; values:{{\"{}\":[x%,y%]}} picks one.",
            s.name
        )
    });
    let note = format!(
        "{name} is on \"{}\" as \"{instance}\".{picked} Change it: {{op:\"use_piece\", change:\"{instance}\", values:{{..}}}}. Settings: {}. Tell the person what they can change.",
        layer.name,
        look.settings_line(Some(&chosen))
    );
    chosen.insert("clip".into(), json!(layer.id));
    let recipe = LayerRecipe {
        name,
        instance,
        part: Some(PART.into()),
        settings: Some(chosen),
    };
    Ok(Some((
        steps,
        Made {
            scene: scene.id.clone(),
            names,
            recipe,
            note,
        },
    )))
}

/// The highest layer of the effects on `clip`: those of this edit, else those of the scene.
fn top_of(scene: &Scene, clip: &str, made_before: &[Made]) -> Option<String> {
    let on_clip = |recipe: &LayerRecipe| {
        let settings = recipe.settings.as_ref();
        recipe.part.as_deref() == Some(PART) && settings.is_some_and(|s| s["clip"] == clip)
    };
    let now = made_before.iter().rev().find(|made| on_clip(&made.recipe));
    now.and_then(|made| made.names.last().cloned()).or_else(|| {
        let mut layers = scene.layers.iter().rev();
        let top = layers.find(|layer| layer.recipe.as_ref().is_some_and(on_clip));
        top.map(|layer| layer.id.clone())
    })
}

/// The layer right under the lowest of `old`.
fn under<'a>(scene: &'a Scene, old: &[&Layer]) -> Option<&'a str> {
    let lowest = scene
        .layers
        .iter()
        .position(|layer| layer.id == old[0].id)?;
    let layer = scene.layers.get(lowest.checked_sub(1)?)?;
    Some(layer.id.as_str())
}

/// Fields that belong to a piece of finished layers.
fn refuse_other_fields(op: &Value) -> Result<(), String> {
    const TAKES: &[&str] = &[
        "op", "type", "piece", "change", "clip", "layer", "values", "scene", "name",
    ];
    let mut fields = op.as_object().into_iter().flat_map(Map::keys);
    match fields.find(|field| !TAKES.contains(&field.as_str())) {
        None => Ok(()),
        Some(field) => Err(format!(
            "An effect has no \"{field}\": it takes clip, values and name. A setting goes in values."
        )),
    }
}

fn no_such(doc: &Document, instance: &str) -> String {
    let mut names: Vec<&str> = (doc.scenes.iter().flat_map(|scene| &scene.layers))
        .filter_map(|layer| layer.recipe.as_ref())
        .filter(|recipe| recipe.part.as_deref() == Some(PART))
        .map(|recipe| recipe.instance.as_str())
        .collect();
    names.sort_unstable();
    names.dedup();
    if names.is_empty() {
        return format!("There is no effect \"{instance}\" to change: this video has none yet.");
    }
    format!(
        "There is no effect \"{instance}\" to change. This video has: {}.",
        names.join(", ")
    )
}

/// The one video or picture of the scene, when the op names none.
fn only_clip(
    doc: &Document,
    resolver: &RefResolver,
    scene: &str,
    name: &str,
) -> Result<String, String> {
    let id = resolver
        .resolve(scene, RefKind::Scene)
        .map_err(|e| e.message)?;
    let clips: Vec<&Layer> = (doc.scenes.iter().filter(|scene| scene.id == id))
        .flat_map(|scene| &scene.layers)
        .filter(|layer| matches!(layer.layer_type, LayerType::Video | LayerType::Image))
        .filter(|layer| layer.recipe.is_none() && !layer.extra.contains_key("cutoutOutput"))
        .collect();
    match clips.as_slice() {
        [one] => Ok(one.id.clone()),
        [] => Err(format!(
            "\"{name}\" goes on a video or a picture, and this scene has none."
        )),
        many => {
            let names: Vec<&str> = many
                .iter()
                .take(8)
                .map(|layer| layer.name.as_str())
                .collect();
            Err(format!(
                "Say which clip \"{name}\" goes on: clip:\"<layer>\". This scene has {}.",
                names.join(", ")
            ))
        }
    }
}

/// `name`, or `name 2` and on when the video has that one.
fn free_name(doc: &Document, name: &str, made_before: &[Made]) -> String {
    let used = |name: &str| {
        let has = |layer: &Layer| {
            let recipe = layer.recipe.as_ref();
            layer.name.starts_with(&format!("{name} "))
                || recipe.is_some_and(|r| r.instance.eq_ignore_ascii_case(name))
        };
        made_before.iter().any(|made| made.recipe.instance == name)
            || doc.scenes.iter().any(|scene| scene.layers.iter().any(has))
    };
    if !used(name) {
        return name.to_string();
    }
    (2..)
        .map(|number| format!("{name} {number}"))
        .find(|name| !used(name))
        .unwrap_or_default()
}

impl Expanded {
    /// Has the layers each effect made remember it, and says what can be changed.
    pub(crate) fn remember(&self, doc: &mut Document) -> Vec<String> {
        let mut notes = Vec::new();
        for made in &self.made {
            let scene = doc.scenes.iter_mut().find(|scene| scene.id == made.scene);
            let layers = scene.into_iter().flat_map(|scene| &mut scene.layers);
            let mut any = false;
            for layer in layers.filter(|layer| made.names.contains(&layer.name)) {
                layer.recipe = Some(made.recipe.clone());
                any = true;
            }
            // None yet: its cut-out is still being made, and the edit says so.
            if any {
                notes.push(made.note.clone());
            }
        }
        notes
    }
}

/// `project manage pieces save` with steps: an effect of the person's own.
pub(crate) fn save(
    svc: &AgentService,
    options: &Value,
    name: String,
    replace: bool,
) -> Result<StoredPiece, AgentError> {
    let bad = AgentError::InvalidInput;
    if ready_named(&name).is_some() {
        return Err(bad(format!(
            "\"{name}\" is an effect that comes with cecil. Pick another name."
        )));
    }
    let settings = options.get("settings").cloned().unwrap_or(json!([]));
    let look: Look =
        serde_json::from_value(json!({ "steps": options["steps"], "settings": settings }))
            .map_err(|e| {
                bad(format!(
                    "steps is a list of edit ops, and settings a list of {{name, kind:\"person\"|\"color\"|\"number\"|\"words\"|\"moment\"|\"spot\", say, default, min?, max?}}: {e}."
                ))
            })?;
    look.check().map_err(bad)?;
    let mut envelope = serde_json::to_value(&look).map_err(|e| bad(e.to_string()))?;
    envelope["format"] = json!("cecil.clipboard");
    envelope["kind"] = json!(PieceKind::Steps);
    let mut description = options["description"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    if description.is_empty() {
        description = look.settings_line(None);
    }
    Ok(svc.pieces().save(SavePieceInput {
        name,
        description,
        kind: PieceKind::Steps,
        media: media_in(svc, &look.steps),
        envelope,
        canvas: PieceCanvas {
            width: 1920.0,
            height: 1080.0,
        },
        length: 0.0,
        layer_names: Vec::new(),
        layer_count: look.made_names().len(),
        replace,
    })?)
}

/// The uploaded files the steps name, so they are kept and go along in a `.cecilpiece` file.
fn media_in(svc: &AgentService, steps: &[Value]) -> Vec<PieceMedia> {
    fn texts<'a>(value: &'a Value, found: &mut Vec<&'a str>) {
        match value {
            Value::String(text) => found.push(text),
            Value::Array(items) => items.iter().for_each(|item| texts(item, found)),
            Value::Object(fields) => fields.values().for_each(|item| texts(item, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    steps.iter().for_each(|step| texts(step, &mut found));
    let ids: HashSet<String> = (found.into_iter())
        .filter_map(cecil_ops::components::media_id_from_source)
        .collect();
    let mut media: Vec<PieceMedia> = (ids.into_iter())
        .filter_map(|id| svc.media().read_record(&id).ok().flatten())
        .map(|record| PieceMedia {
            name: record.name.unwrap_or_else(|| record.id.clone()),
            media_type: (record.mime.as_deref().unwrap_or("image").split('/'))
                .next()
                .unwrap_or("image")
                .to_string(),
            mime: record.mime,
            id: record.id,
            extra: Default::default(),
        })
        .collect();
    media.sort_by(|a, b| a.id.cmp(&b.id));
    media
}

#[cfg(test)]
mod tests;
