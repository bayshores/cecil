//! Taking a new look out of the video again: the layers and effects it came with, and nothing
//! else. What was there before a layer changed is written down when the look first shows up, so it
//! can go back however much was edited since.

use std::collections::BTreeSet;

use cecil_schema::{Animation, Document, Layer, LayerType, Paint, Scene};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::seen::{FilmLook, Look, Part, Seen};

/// What a shape's, a picture's or a script's layer had before it became a new look.
const DRAWN_FIELDS: [&str; 20] = [
    "x",
    "y",
    "width",
    "height",
    "opacity",
    "visible",
    "fillEnabled",
    "strokeWidth",
    "glass",
    "backgroundBlur",
    "script",
    "fill",
    "stroke",
    "donut",
    "src",
    "mediaStart",
    "mediaDuration",
    "mediaOffset",
    "mediaSourceDuration",
    "blendMode",
];

/// How one new look goes out again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Undo {
    pub scene: String,
    pub layer: String,
    pub part: Part,
    /// The layer itself came with the look.
    pub new_layer: bool,
    pub back: Back,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Back {
    /// The layer, animation or transition was not there.
    Gone,
    /// The layer had these properties.
    Properties(Map<String, Value>),
    /// The animation was this one.
    Animation(Value),
}

fn layer_in<'a>(doc: &'a Document, scene: &str, layer: &str) -> Option<(&'a Scene, &'a Layer)> {
    let scene = doc.scenes.iter().find(|own| own.id == scene)?;
    Some((scene, scene.layers.iter().find(|own| own.id == layer)?))
}

fn find<'a>(animations: &'a [Animation], id: &str) -> Option<&'a Animation> {
    animations.iter().find_map(|animation| {
        if animation.id() == id {
            return Some(animation);
        }
        match animation {
            Animation::Composed(group) => find(&group.animations, id),
            _ => None,
        }
    })
}

/// How `seen` goes out of `after`: what `before`, the video before the edit that brought it, had in
/// its place.
pub(crate) fn undo(seen: &Seen, before: &Document, after: &Document, look: &FilmLook) -> Undo {
    let layer = |doc| layer_in(doc, &seen.scene, &seen.layer).map(|(_, layer)| layer);
    let was = layer(before);
    let animation = |found: Option<&Animation>| {
        let kept = found.and_then(|animation| serde_json::to_value(animation).ok());
        kept.map_or(Back::Gone, Back::Animation)
    };
    let fields = |layer: &Layer, names: &[&str]| {
        let whole = serde_json::to_value(layer).unwrap_or_default();
        let field = |name: &&str| (name.to_string(), whole[*name].clone());
        Back::Properties(names.iter().map(field).collect())
    };
    // The font and color these words have in the approved film, else those of its first words.
    let style = || {
        let words = layer(after).map(|layer| super::seen::plain(&layer.text));
        let styles = || {
            look.all().filter_map(|own| match own {
                Look::Words { text, font, fill } => Some((text, font, fill)),
                _ => None,
            })
        };
        styles()
            .find(|(text, ..)| Some(*text) == words.as_ref())
            .or_else(|| styles().next())
            .map(|(_, font, fill)| (font.clone(), fill.clone()))
    };
    let back = match &seen.part {
        Part::Animation(id) => animation(was.and_then(|layer| find(&layer.animations, id))),
        Part::Transition(_) => Back::Gone,
        Part::Layer => was.map_or(Back::Gone, |layer| fields(layer, &DRAWN_FIELDS)),
        Part::Words => was.map_or(Back::Gone, |layer| {
            fields(layer, &["text", "textStyleRanges"])
        }),
        part @ (Part::TextLoop | Part::Backdrop) => {
            let field = if *part == Part::TextLoop {
                "textLoop"
            } else {
                "procedural"
            };
            match was {
                Some(layer) => fields(layer, &[field]),
                None if *part == Part::Backdrop => Back::Gone,
                None => Back::Properties(Map::from_iter([(field.to_string(), Value::Null)])),
            }
        }
        Part::Font => {
            let family = (was.map(|layer| layer.font_family.clone()))
                .filter(|font| look.has(&Look::Font(font.to_lowercase()), ""))
                .or_else(|| style().map(|(font, _)| font));
            Back::Properties(
                (family.into_iter())
                    .map(|font| ("fontFamily".to_string(), json!(font)))
                    .collect(),
            )
        }
        Part::Color => {
            let known = |fill: &Paint| {
                let colors = super::seen::colors(fill);
                colors
                    .iter()
                    .all(|color| look.has(&Look::Color(*color), ""))
            };
            let fill = (was.map(|layer| layer.fill.clone()))
                .filter(known)
                .or_else(|| style().map(|(_, fill)| fill));
            Back::Properties(
                (fill.into_iter())
                    .map(|fill| ("fill".to_string(), json!(fill)))
                    .collect(),
            )
        }
    };
    Undo {
        scene: seen.scene.clone(),
        layer: seen.layer.clone(),
        part: seen.part.clone(),
        new_layer: was.is_none(),
        back,
    }
}

/// True for a layer that is there only to carry an effect: without it nothing is left to see.
fn only_carries(layer: &Layer) -> bool {
    use LayerType::{Ellipse, Path, Rectangle, Script, Star};
    matches!(layer.layer_type, Rectangle | Ellipse | Star | Path | Script)
}

/// The edit that takes all of `undos` out of `doc`, as ops. Empty when nothing of them is left.
pub(crate) fn ops(undos: &[Undo], doc: &Document, look: &FilmLook) -> Vec<Value> {
    let mut gone: BTreeSet<(&str, &str)> = BTreeSet::new();
    let mut ops = Vec::new();
    for undo in undos {
        let Some((_, layer)) = layer_in(doc, &undo.scene, &undo.layer) else {
            continue;
        };
        let whole = match (&undo.part, &undo.back) {
            (Part::Layer | Part::Words | Part::Backdrop, Back::Gone) => {
                layer.layer_type != LayerType::Group
            }
            (Part::Animation(_), Back::Gone) => undo.new_layer && only_carries(layer),
            _ => false,
        };
        if whole {
            gone.insert((&undo.scene, &undo.layer));
        }
    }
    // What a move made goes out with that move.
    let with_its_move = |undo: &Undo| {
        let Part::Animation(id) = &undo.part else {
            return false;
        };
        (undos.iter()).any(|other| match &other.part {
            Part::Transition(made) => id.strip_prefix(made).is_some_and(|id| id.starts_with('.')),
            _ => false,
        })
    };
    for undo in undos {
        let at = (undo.scene.as_str(), undo.layer.as_str());
        if gone.contains(&at) || with_its_move(undo) {
            continue;
        }
        let update = |properties: Value| {
            json!({ "type": "update_layer", "sceneId": undo.scene, "layerId": undo.layer,
                "properties": properties })
        };
        let delete = |id: &str| {
            json!({ "type": "delete_animation", "sceneId": undo.scene, "layerId": undo.layer,
                "animationId": id })
        };
        let Some((scene, layer)) = layer_in(doc, &undo.scene, &undo.layer) else {
            continue;
        };
        match (&undo.part, &undo.back) {
            (Part::Animation(id), back) => {
                if find(&layer.animations, id).is_some() {
                    ops.push(delete(id));
                }
                if let Back::Animation(was) = back {
                    ops.push(json!({ "type": "add_animation", "sceneId": undo.scene,
                        "layerId": undo.layer, "animation": was }));
                }
            }
            // The move takes back all it made: its layers, animations and clip times.
            (Part::Transition(id), _) => {
                let made = scene.moves.iter().flatten().find(|made| made.id == *id);
                ops.extend(made.map(|made| {
                    json!({ "type": "move", "sceneId": undo.scene, "name": made.name, "id": id,
                        "remove": true })
                }));
            }
            // A box that holds approved layers stays as their group, unpainted.
            (_, Back::Gone) => ops.push(update(json!({ "fillEnabled": false, "strokeWidth": 0,
                "glass": null, "backgroundBlur": null }))),
            (part, Back::Properties(was)) => {
                let mut properties = was.clone();
                if matches!(part, Part::Font | Part::Color) {
                    plain_ranges(layer, look, &mut properties);
                }
                ops.push(update(Value::Object(properties)));
            }
            (_, Back::Animation(_)) => {}
        }
    }
    // A move names each layer it is on, and is taken out once.
    let mut once: Vec<Value> = Vec::new();
    for op in ops {
        if !once.contains(&op) {
            once.push(op);
        }
    }
    let mut ops = once;
    for (scene, layer) in gone {
        ops.push(json!({ "type": "delete_layer", "sceneId": scene, "layerId": layer }));
    }
    ops
}

/// Takes fonts and colors the film does not have out of the styled parts of a text, and leaves its
/// own font or color alone when that one is approved.
fn plain_ranges(layer: &Layer, look: &FilmLook, properties: &mut Map<String, Value>) {
    let font_known = |font: &str| look.has(&Look::Font(font.to_lowercase()), "");
    let fill_known = |fill: &Paint| {
        let colors = super::seen::colors(fill);
        colors
            .iter()
            .all(|color| look.has(&Look::Color(*color), ""))
    };
    if font_known(&layer.font_family) {
        properties.remove("fontFamily");
    }
    if fill_known(&layer.fill) {
        properties.remove("fill");
    }
    if let Some(ranges) = &layer.text_style_ranges {
        let mut ranges = ranges.clone();
        for range in &mut ranges {
            let style = &mut range.style;
            style.font_family = style.font_family.take().filter(|font| font_known(font));
            style.fill = style.fill.take().filter(fill_known);
        }
        properties.insert("textStyleRanges".to_string(), json!(ranges));
    }
}
