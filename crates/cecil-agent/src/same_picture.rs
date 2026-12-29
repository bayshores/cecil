//! Whether the choices of a round look the same: told from their ops, or from the videos they make.

use std::sync::Arc;

use cecil_schema::Document;
use serde_json::{Value, json};

/// Whether every answer of a round makes the same picture, whatever its layers are called: "Yes,
/// like this" and "No, change it" about one drawing. There is nothing to pick by eye then.
pub fn one_picture(round: &Value) -> bool {
    /// The ops without the names they give: a name that is used again stays the same one.
    fn unnamed(value: &Value, names: &[&str]) -> Value {
        match value {
            Value::Object(fields) => (fields.iter())
                .map(|(key, value)| (key.clone(), unnamed(value, names)))
                .collect(),
            Value::Array(items) => items.iter().map(|item| unnamed(item, names)).collect(),
            Value::String(text) => match names.iter().position(|name| name == text) {
                Some(place) => json!({ "named": place }),
                None => value.clone(),
            },
            _ => value.clone(),
        }
    }
    let mut made = (round["options"].as_array().into_iter().flatten()).map(|option| {
        let ops = option["ops"].as_array()?;
        let names: Vec<&str> = (ops.iter()).filter_map(|op| op["name"].as_str()).collect();
        Some(ops.iter().map(|op| unnamed(op, &names)).collect::<Vec<_>>())
    });
    let Some(Some(first)) = made.next() else {
        return false;
    };
    made.all(|other| other.as_ref() == Some(&first))
}

/// Whether all of `documents` draw the same: only audio layers differ.
pub(crate) fn same_picture(documents: &[Arc<Document>], scene_id: &str) -> bool {
    let drawn = |doc: &Document| -> Option<Value> {
        let mut scene = doc.scenes.iter().find(|s| s.id == scene_id)?.clone();
        (scene.layers).retain(|l| l.layer_type != cecil_schema::LayerType::Audio);
        serde_json::to_value(scene).ok()
    };
    let first = documents.first().and_then(|doc| drawn(doc));
    first.is_some() && documents.iter().all(|doc| drawn(doc) == first)
}
