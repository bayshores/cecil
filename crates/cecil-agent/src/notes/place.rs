//! Where in the video a note points: a stretch of time, a spot or an area of the frame.

use serde_json::Value;

use crate::types::AgentError;

/// A note's `range`: [start, end] seconds, start before end.
pub(super) fn note_range(value: Option<&Value>) -> Result<Option<(f64, f64)>, AgentError> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let pair = value.as_array().and_then(|items| match items.as_slice() {
        [a, b] => Some((a.as_f64()?, b.as_f64()?)),
        _ => None,
    });
    match pair {
        Some((start, end))
            if start.is_finite() && end.is_finite() && start >= 0.0 && end > start =>
        {
            Ok(Some((start, end)))
        }
        _ => Err(AgentError::InvalidInput(
            "range is [start, end] in seconds, start before end.".to_string(),
        )),
    }
}

/// A note's `area`: {x, y, width, height} in scene pixels, whole numbers, at least 1×1.
pub(super) fn note_area(value: Option<&Value>) -> Result<Option<[i64; 4]>, AgentError> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let num = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite())
            .map(|n| n.round() as i64)
    };
    match (num("x"), num("y"), num("width"), num("height")) {
        (Some(x), Some(y), Some(w), Some(h)) if w >= 1 && h >= 1 => Ok(Some([x, y, w, h])),
        _ => Err(AgentError::InvalidInput(
            "area is {x, y, width, height} in scene pixels.".to_string(),
        )),
    }
}

/// A note's `point`: the {x, y} spot on the frame, in scene pixels.
pub(super) fn note_point(value: Option<&Value>) -> Result<Option<[i64; 2]>, AgentError> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let num = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite())
            .map(|n| n.round() as i64)
    };
    match (num("x"), num("y")) {
        (Some(x), Some(y)) => Ok(Some([x, y])),
        _ => Err(AgentError::InvalidInput(
            "point is {x, y} in scene pixels.".to_string(),
        )),
    }
}

/// " area 640,360 1×1": where on the frame a note points, for the agent's lines.
pub(super) fn area_words(area: &Value) -> String {
    let n = |key: &str| area.get(key).and_then(Value::as_i64).unwrap_or(0);
    format!(" area {},{} {}×{}", n("x"), n("y"), n("width"), n("height"))
}

/// 2.1 stays 2.1, 3.0 reads 3.
pub(super) fn trim_secs(secs: f64) -> String {
    let rounded = (secs * 100.0).round() / 100.0;
    format!("{rounded}")
}
