//! What a call works on, for the person who watches: the kind of job and the place in the video.
//! Read from the call's own fields, so nothing is loaded for it. A call that names no place gives
//! none: a guess would put an agent where it is not.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::op_list::known_op;
use crate::types::ToolVerb;

/// Most layers kept of one call.
const MAX_LAYERS: usize = 8;

/// The kind of job, as the tool a person would hold for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tool {
    /// Where shots start and end.
    Scissors,
    /// Words, colors and light.
    Brush,
    /// Any other change.
    Hammer,
    /// Sound.
    Headphones,
    /// Looking, checking and searching.
    Magnifier,
    /// Plans and notes.
    Paper,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallWork {
    pub tool: Tool,
    /// The layers as the call names them: a name, a code or an id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<String>,
    /// Seconds in the scene.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<f64>,
}

const CUTS: &[&str] = &[
    "split_layer",
    "retime",
    "shift",
    "bend_time",
    "transition",
    "match_cut",
    "cut_speech",
    "sync_clips",
    "add_sequence",
];
const PAINTS: &[&str] = &[
    "set_font",
    "style_text_range",
    "apply_text_effect",
    "outline_text",
    "add_captions",
    "match_color",
    "color_filter",
    "lift_dark",
    "apply_look",
    "set_brand",
    "doodle",
    "splatter",
    "hatch",
    "pen",
];
const SOUNDS: &[&str] = &[
    "make_sound",
    "place_sounds",
    "remix_song",
    "mix_song",
    "song_move",
    "duck_audio",
    "fit_music",
    "detect_beats",
    "isolate_voice",
];
/// The properties of a layer a brush changes. A change of anything else is a hammer's.
const PAINTED: &[&str] = &[
    "text",
    "fill",
    "color",
    "stroke",
    "fontSize",
    "fontFamily",
    "fontWeight",
    "letterSpacing",
    "lineHeight",
    "textAlign",
    "opacity",
    "shadow",
    "glow",
];

fn word<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| value[*key].as_str())
}

fn seconds(value: &Value) -> Option<f64> {
    let keys = ["at", "t", "from", "start"];
    keys.iter().find_map(|key| value[*key].as_f64())
}

fn op_tool(op: &Value) -> Tool {
    let name = word(op, &["op", "type"]).and_then(known_op).unwrap_or("");
    let layer_type = word(op, &["layerType", "type"]);
    if SOUNDS.contains(&name) || (name == "add_layer" && layer_type == Some("audio")) {
        Tool::Headphones
    } else if CUTS.contains(&name) {
        Tool::Scissors
    } else if PAINTS.contains(&name) || (name == "update_layer" && only_painted(op)) {
        Tool::Brush
    } else {
        Tool::Hammer
    }
}

/// True for a change of a layer that touches only its words and colors.
fn only_painted(op: &Value) -> bool {
    let names_it = [
        "op",
        "scene",
        "layer",
        "layers",
        "target",
        "why",
        "properties",
    ];
    let own = op.as_object().into_iter().flatten();
    let own = own
        .map(|(key, _)| key.as_str())
        .filter(|key| !names_it.contains(key));
    let inner = op["properties"].as_object().into_iter().flatten();
    let mut changed = own.chain(inner.map(|(key, _)| key.as_str())).peekable();
    changed.peek().is_some() && changed.all(|key| PAINTED.contains(&key))
}

/// The layers a call or an op names.
fn layers_of(value: &Value) -> impl Iterator<Item = &str> {
    let one = word(value, &["layer", "layerId", "target"]);
    // A new layer is named by its own name.
    let new = (word(value, &["op"]) == Some("add_layer")).then(|| word(value, &["name"]));
    let list = value["layers"].as_array().into_iter().flatten();
    one.into_iter()
        .chain(new.flatten())
        .chain(list.filter_map(Value::as_str))
}

/// True for a look that asks another model what it sees or hears.
pub(crate) fn asks_another(input: &Value) -> bool {
    let mode = input["mode"].as_str();
    let ask = input["ask"].as_str().unwrap_or_default();
    matches!(mode, Some("audio" | "video")) && !ask.trim().is_empty()
}

impl CallWork {
    /// `None` for a call that is no job a person could see, like reading the outline.
    pub fn of(verb: ToolVerb, input: &Value) -> Option<Self> {
        if verb == ToolVerb::Look && asks_another(input) {
            // The other one stands at the part; who asked waits for what it says.
            return Some(Self {
                tool: Tool::Paper,
                layers: Vec::new(),
                scene: None,
                time: None,
            });
        }
        let ops: &[Value] = input["ops"].as_array().map_or(&[], Vec::as_slice);
        let action = input["action"].as_str();
        let tool = match verb {
            // Several changes at once: the first one that needs more than a hammer says it.
            ToolVerb::Edit => (ops.iter().map(op_tool))
                .find(|tool| *tool != Tool::Hammer)
                .unwrap_or(Tool::Hammer),
            ToolVerb::Look if input["mode"] == "audio" => Tool::Headphones,
            ToolVerb::Look | ToolVerb::Check | ToolVerb::Inspect | ToolVerb::Library => {
                Tool::Magnifier
            }
            ToolVerb::Notes if matches!(action, Some("set_plan" | "brief" | "reply" | "add")) => {
                Tool::Paper
            }
            _ => return None,
        };
        let named = layers_of(input).chain(ops.iter().flat_map(layers_of));
        let mut layers: Vec<String> = Vec::new();
        for layer in named {
            if layers.len() < MAX_LAYERS && !layers.iter().any(|known| known == layer) {
                layers.push(layer.to_string());
            }
        }
        let scene_keys = ["scene", "sceneId"];
        let mut op_scenes = ops.iter().filter_map(|op| word(op, &scene_keys));
        let scene = word(input, &scene_keys).or_else(|| op_scenes.next());
        Some(Self {
            tool,
            layers,
            scene: scene.map(str::to_string),
            time: seconds(input).or_else(|| ops.iter().find_map(seconds)),
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn edit(ops: Value) -> CallWork {
        CallWork::of(ToolVerb::Edit, &json!({ "ops": ops })).expect("an edit is a job")
    }

    #[test]
    fn a_call_says_which_tool_it_needs() {
        let every = CUTS.iter().chain(PAINTS).chain(SOUNDS);
        for op in every {
            assert_eq!(known_op(op), Some(*op), "no such op");
        }
        for (tool, op) in [
            (Tool::Scissors, json!({ "op": "retime", "duration": 4 })),
            (
                Tool::Brush,
                json!({ "op": "color_match", "layer": "a", "to": "b" }),
            ),
            (
                Tool::Brush,
                json!({ "op": "update_layer", "layer": "a", "properties": { "fill": "#fff" } }),
            ),
            (
                Tool::Brush,
                json!({ "op": "update_layer", "target": "a", "fontSize": 90 }),
            ),
            (
                Tool::Hammer,
                json!({ "op": "update_layer", "layer": "a", "properties": { "fill": "#fff", "x": 4 } }),
            ),
            (Tool::Hammer, json!({ "op": "update_layer", "layer": "a" })),
            (
                Tool::Headphones,
                json!({ "op": "add_layer", "type": "audio", "media": "m" }),
            ),
            (
                Tool::Hammer,
                json!({ "op": "add_layer", "type": "text", "text": "Hi" }),
            ),
            (Tool::Hammer, json!({ "op": "no_such_op" })),
        ] {
            assert_eq!(edit(json!([op])).tool, tool, "{op}");
        }
        let mixed = json!([{ "op": "add_animation", "layer": "a" }, { "op": "make_sound" }]);
        assert_eq!(edit(mixed).tool, Tool::Headphones);
        let tool = |verb, input| CallWork::of(verb, &input).map(|work| work.tool);
        let hears = tool(ToolVerb::Look, json!({ "mode": "audio" }));
        assert_eq!(hears, Some(Tool::Headphones));
        assert_eq!(tool(ToolVerb::Check, json!({})), Some(Tool::Magnifier));
        // Who asks another model waits; that one stands at the part.
        let ask = json!({ "mode": "video", "from": 2, "ask": "Does the ball fall?" });
        let work = CallWork::of(ToolVerb::Look, &ask).expect("a job");
        assert_eq!((work.tool, work.time), (Tool::Paper, None));
        assert_eq!(tool(ToolVerb::Status, json!({})), None);
        let plan = tool(ToolVerb::Notes, json!({ "action": "set_plan" }));
        assert_eq!(plan, Some(Tool::Paper));
    }

    #[test]
    fn a_call_says_where_it_works_or_nothing() {
        let work = edit(json!([
            { "op": "update_layer", "layer": "L3", "scene": "s2" },
            { "op": "align", "layers": ["Title", "L3"], "at": 4.5 },
        ]));
        assert_eq!(work.layers, ["L3", "Title"]);
        assert_eq!((work.scene.as_deref(), work.time), (Some("s2"), Some(4.5)));
        let new = edit(json!([{ "op": "add_layer", "type": "text", "name": "Title" }]));
        assert_eq!(new.layers, ["Title"]);
        let nowhere = edit(json!([{ "op": "rename_project", "name": "Boats" }]));
        assert_eq!(
            (nowhere.layers.len(), nowhere.scene, nowhere.time),
            (0, None, None)
        );
        let look = json!({ "mode": "frame", "t": 2.0 });
        let look = CallWork::of(ToolVerb::Look, &look).expect("a look is a job");
        assert_eq!(look.time, Some(2.0));
    }
}
