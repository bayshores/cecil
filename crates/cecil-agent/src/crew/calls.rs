//! The finished calls of the agents, for the app's list of what they did.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Longest result line kept for a finished call, in letters.
const RESULT_LIMIT: usize = 40;

/// One finished call, kept in memory so the app can show each agent's recent calls.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrewCall {
    pub agent_id: String,
    pub verb: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    pub ok: bool,
    pub project_id: Option<String>,
    pub at: String,
    /// What the call did, in a few plain words ("4 layers changed"); `None` when it says nothing new.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    /// The version of the video its edit made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<u64>,
}

/// What a finished call did, in a few plain words for the app's step list, read from fields its
/// answer already has. `None` for calls that only read or whose answer says nothing short.
pub fn call_result_line(verb: &str, data: &Value) -> Option<String> {
    let count = |v: &Value| v.as_u64().or_else(|| v.as_array().map(|a| a.len() as u64));
    let plural = |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let line = match verb {
        "edit" => {
            let ops = data.get("opsApplied").and_then(count).unwrap_or(0);
            let made = data.get("created").and_then(count).unwrap_or(0);
            match (ops, made) {
                (0, 0) => return None,
                (_, 0) => plural(ops, "change", "changes"),
                _ => format!("{}, {} new", plural(ops, "change", "changes"), made),
            }
        }
        "check" => {
            let counts = data.get("counts")?;
            let errors = counts.get("error").and_then(Value::as_u64).unwrap_or(0);
            let warns = counts.get("warn").and_then(Value::as_u64).unwrap_or(0);
            match (errors, warns) {
                (0, 0) => "all clear".to_string(),
                (0, w) => plural(w, "warning", "warnings"),
                (e, 0) => plural(e, "error", "errors"),
                (e, w) => format!(
                    "{}, {}",
                    plural(e, "error", "errors"),
                    plural(w, "warning", "warnings")
                ),
            }
        }
        "project" => data
            .get("media")
            .and_then(|m| m.get("name").or_else(|| m.get("fileName")))
            .and_then(Value::as_str)?
            .to_string(),
        "listen" | "watch" => data.get("heard").and_then(Value::as_str)?.to_string(),
        "render" => {
            let job = data.get("job").unwrap_or(data);
            let format = job.get("format").and_then(Value::as_str)?;
            format!("{format} queued")
        }
        _ => return None,
    };
    clean_result(&line)
}

/// A result line on one line, at most `RESULT_LIMIT` letters; `None` when empty.
fn clean_result(raw: &str) -> Option<String> {
    let flat = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return None;
    }
    Some(if flat.chars().count() > RESULT_LIMIT {
        let head: String = flat.chars().take(RESULT_LIMIT - 3).collect();
        format!("{}...", head.trim_end())
    } else {
        flat
    })
}
