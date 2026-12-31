//! What the messages of `agy acp` say, in the words and events of a turn.

use base64::Engine;
use serde_json::{Value, json};

use crate::helpers::HelperNews;
use crate::providers::{ChatStreamEvent, ProviderConfig};
use crate::tool_target::{redact_secrets, said_and_target, short_target};

/// The reason and target of one ACP `tool_call` update: `rawInput` (or `args`) first, then the
/// first `locations` path, then the title when it is not just the tool name.
pub(crate) fn acp_tool_said_and_target(update: &Value) -> (Option<String>, Option<String>) {
    let input = update
        .get("rawInput")
        .or_else(|| update.get("args"))
        .unwrap_or(&Value::Null);
    if let Some(job) = input["Role"].as_str() {
        // It starts a helper: what that one is for.
        return (None, Some(short_target(job)));
    }
    let (said, target) = said_and_target(input);
    let target = target.or_else(|| {
        let location = update
            .get("locations")
            .and_then(Value::as_array)
            .and_then(|places| places.first())
            .unwrap_or(&Value::Null);
        said_and_target(location).1
    });
    let target = target.or_else(|| {
        let title = update.get("title").and_then(Value::as_str)?.trim();
        let name = update.get("name").and_then(Value::as_str).unwrap_or("");
        // When `call_mcp_tool` promotes `title` to the tool name (or ACP sends "MCP Tool <x>"),
        // do not repeat that same title in `target` (which caused "MCP Tool notes MCP Tool notes").
        let title_is_name =
            title == name || name == "call_mcp_tool" || title.starts_with("MCP Tool ");
        (!title.is_empty() && !title_is_name).then(|| short_target(&redact_secrets(title)))
    });
    (said, target)
}

/// The first message of a turn, with the picture and the sound it is about in front of its words.
pub(crate) fn first_message(mut params: Value, config: &ProviderConfig) -> Value {
    if let Some(given) = &config.given
        && let Some(parts) = params["prompt"].as_array_mut()
    {
        let text = |file: &[u8]| base64::engine::general_purpose::STANDARD.encode(file);
        // Antigravity takes a video as an attached file only, not as a picture or a sound.
        let picture = given.picture.iter().map(|file| {
            json!({ "type": "resource", "resource": {
                "uri": "attached:///video.mp4", "mimeType": "video/mp4", "blob": text(file) } })
        });
        let sound = (given.sound.iter())
            .map(|file| json!({ "type": "audio", "mimeType": "audio/wav", "data": text(file) }));
        parts.splice(0..0, picture.chain(sound));
    }
    params
}

/// Antigravity never says which helper started or ended: its files do.
pub(crate) fn see_helpers(session: Option<&str>) -> ChatStreamEvent {
    let by = session.map(str::to_string);
    ChatStreamEvent::Helper(HelperNews::SeeLogs { by })
}

pub(crate) fn acp_stop_reason_message(label: &str, reason: &str) -> String {
    let phrase = match reason {
        "cancelled" => "stopped".to_string(),
        "refusal" => "refused the request".to_string(),
        "max_tokens" => "ran out of room in this chat".to_string(),
        "max_turn_requests" => "reached its limit of steps for one turn".to_string(),
        other => format!("stopped ({other})"),
    };
    format!("{label} {phrase}.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_helper_that_starts_is_named_by_its_job() {
        let update = json!({ "name": "invoke_subagent", "title": "Run invoke_subagent",
            "rawInput": { "Role": "Making the letters brighter", "Prompt": "why: long words" } });
        let job = Some("Making the letters brighter".to_string());
        assert_eq!(acp_tool_said_and_target(&update), (None, job));
    }
}
