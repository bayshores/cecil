//! What was said in an agent app's own window, read from the log that app keeps: the person's
//! messages and the agent's replies. Thinking, tools, shell commands, system text and what other
//! agents wrote are left out.

use serde::Deserialize;
use serde_json::value::RawValue;

use crate::providers::ProviderKind;
use crate::usage_logs::{Line, asked_claude, ms_of};

/// One message, as the log has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Words {
    /// The log's own name for it, so that it is never shown twice.
    pub line: String,
    pub at: i64,
    pub text: String,
}

/// One thing the log says about the conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Heard {
    /// The person wrote. It begins a new turn unless the agent is still at work.
    Person(Words),
    Agent(Words),
    /// A turn begins, whoever asked for it.
    Begins(i64),
    /// The agent is done, or was stopped.
    Ends,
}

/// The text parts of a message, and what kind Codex says each is.
#[derive(Deserialize)]
struct Part {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Deserialize)]
struct Message<'a> {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    stop_reason: Option<String>,
    #[serde(default, borrow)]
    content: Option<&'a RawValue>,
}

/// A message that Claude Code got while it worked.
#[derive(Deserialize)]
struct Queued<'a> {
    #[serde(default, rename = "commandMode")]
    mode: Option<String>,
    #[serde(default)]
    origin: Option<crate::usage_logs::Origin>,
    #[serde(default, borrow)]
    prompt: Option<&'a RawValue>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CodexItem {
    #[serde(rename = "type")]
    kind: String,
    id: Option<String>,
    role: String,
    content: Vec<Part>,
    #[serde(rename = "internal_chat_message_metadata_passthrough")]
    about: CodexAbout,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CodexAbout {
    content_item_kinds: Vec<String>,
}

#[derive(Deserialize)]
struct AgyLine<'a> {
    step_index: u64,
    #[serde(rename = "type")]
    kind: String,
    status: String,
    created_at: String,
    #[serde(default)]
    content: Option<String>,
    #[serde(default, borrow)]
    tool_calls: Option<&'a RawValue>,
}

/// What one line of the log of `app` says.
pub(crate) fn heard_in(app: ProviderKind, line: &str) -> Vec<Heard> {
    let heard = match app {
        ProviderKind::ClaudeCode => claude(line),
        ProviderKind::Codex => codex(line),
        ProviderKind::Agy => agy(line),
    };
    heard.unwrap_or_default()
}

fn claude(text: &str) -> Option<Vec<Heard>> {
    const KINDS: [&str; 3] = ["\"user\"", "\"assistant\"", "\"queued_command\""];
    if !KINDS.iter().any(|kind| text.contains(kind)) {
        return None;
    }
    let line: Line = serde_json::from_str(text).ok()?;
    let at = ms_of(line.timestamp.as_deref())?;
    if line.is_sidechain == Some(true) {
        return None;
    }
    let words = |text: String| {
        let text = plain(&text)?;
        let line = line.uuid.clone().unwrap_or_else(|| at.to_string());
        Some(Words { line, at, text })
    };
    if line.kind == "attachment" {
        let queued: Queued = serde_json::from_str(line.attachment?.get()).ok()?;
        let person = queued.origin.is_some_and(|from| from.kind == "human");
        let typed = person && queued.mode.as_deref() == Some("prompt");
        let said = words(content(queued.prompt.filter(|_| typed)?))?;
        return Some(vec![Heard::Person(said)]);
    }
    let message: Message = serde_json::from_str(line.message?.get()).ok()?;
    if line.kind == "assistant" {
        if message.model.as_deref() == Some("<synthetic>") {
            return None;
        }
        let said = words(content(message.content?)).map(Heard::Agent);
        let ends = matches!(
            message.stop_reason.as_deref(),
            Some("end_turn" | "stop_sequence")
        );
        return Some(
            said.into_iter()
                .chain(ends.then_some(Heard::Ends))
                .collect(),
        );
    }
    if line.kind != "user" || line.is_summary == Some(true) {
        return None;
    }
    if asked_claude(&line) {
        let all = content(message.content?);
        if all.starts_with("[Request interrupted") {
            return Some(vec![Heard::Ends]);
        }
        let begins = [Heard::Begins(at)].into_iter();
        return Some(begins.chain(words(all).map(Heard::Person)).collect());
    }
    // Another agent or a finished job woke it. The answer of a tool has no origin.
    line.origin.is_some().then(|| vec![Heard::Begins(at)])
}

fn codex(text: &str) -> Option<Vec<Heard>> {
    const KINDS: [&str; 4] = [
        "\"message\"",
        "\"task_started\"",
        "\"task_complete\"",
        "\"turn_aborted\"",
    ];
    if !KINDS.iter().any(|kind| text.contains(kind)) {
        return None;
    }
    let line: Line = serde_json::from_str(text).ok()?;
    let at = ms_of(line.timestamp.as_deref())?;
    let item: CodexItem = serde_json::from_str(line.payload?.get()).ok()?;
    match (line.kind.as_str(), item.kind.as_str()) {
        ("event_msg", "task_started") => return Some(vec![Heard::Begins(at)]),
        ("event_msg", "task_complete" | "turn_aborted") => return Some(vec![Heard::Ends]),
        ("response_item", "message") => {}
        _ => return None,
    }
    // Codex writes its instructions as messages of the person too, and says which part is which.
    let kinds = &item.about.content_item_kinds;
    let typed = |at: usize| kinds.get(at).is_none_or(|kind| kind == "user.text");
    let person = item.role == "user";
    let parts = item.content.into_iter().enumerate();
    let said = parts.filter(|(at, _)| !person || typed(*at));
    let text = plain(&join(said.map(|(_, part)| part)))?;
    let line = item.id.unwrap_or_else(|| at.to_string());
    let words = Words { line, at, text };
    match item.role.as_str() {
        "user" => Some(vec![Heard::Person(words)]),
        "assistant" => Some(vec![Heard::Agent(words)]),
        _ => None,
    }
}

fn agy(text: &str) -> Option<Vec<Heard>> {
    if !text.contains("\"USER_INPUT\"") && !text.contains("\"PLANNER_RESPONSE\"") {
        return None;
    }
    let line: AgyLine = serde_json::from_str(text).ok()?;
    let at = ms_of(Some(&line.created_at))?;
    let words = |text: &str| {
        let text = plain(text)?;
        let line = line.step_index.to_string();
        Some(Words { line, at, text })
    };
    let all = line.content.as_deref().unwrap_or_default();
    match (line.kind.as_str(), line.status.as_str()) {
        ("USER_INPUT", _) => {
            // The app's own facts about the computer stand after the request.
            let (_, asked) = all.split_once("<USER_REQUEST>")?;
            let (asked, _) = asked.split_once("</USER_REQUEST>")?;
            Some(vec![Heard::Person(words(asked)?)])
        }
        ("PLANNER_RESPONSE", "DONE") => {
            let goes_on = line.tool_calls.is_some_and(|calls| calls.get().len() > 2);
            let said = words(all).map(Heard::Agent);
            let ends = (!goes_on).then_some(Heard::Ends);
            Some(said.into_iter().chain(ends).collect())
        }
        ("PLANNER_RESPONSE", "CANCELED") => Some(vec![Heard::Ends]),
        _ => None,
    }
}

fn join(parts: impl Iterator<Item = Part>) -> String {
    let texts = parts.filter(|part| part.kind.ends_with("text"));
    let texts: Vec<String> = texts.filter_map(|part| part.text).collect();
    texts.join("\n\n")
}

/// The words of a message, which is one text or a list of parts.
fn content(raw: &RawValue) -> String {
    match serde_json::from_str::<String>(raw.get()) {
        Ok(text) => text,
        Err(_) => join(
            serde_json::from_str::<Vec<Part>>(raw.get())
                .unwrap_or_default()
                .into_iter(),
        ),
    }
}

/// The words alone, without what an agent app puts around them. None for a shell command, a slash
/// command or a text of the app itself.
fn plain(text: &str) -> Option<String> {
    const NOT_SAID: [&str; 6] = [
        "<command-",
        "<local-command-",
        "<bash-",
        "<task-notification",
        "<environment_context",
        "# AGENTS.md instructions",
    ];
    const HIDDEN: (&str, &str) = ("<system-reminder>", "</system-reminder>");
    let mut left = text;
    let mut out = String::new();
    while let Some((before, rest)) = left.split_once(HIDDEN.0) {
        out += before;
        left = rest.split_once(HIDDEN.1).map_or("", |(_, after)| after);
    }
    out += left;
    // Claude Code marks pasted text with a tag of its own.
    while let Some(start) = ["<pasted_content", "</pasted_content"]
        .iter()
        .find_map(|tag| out.find(tag))
    {
        let end = out[start..].find('>')?;
        out.replace_range(start..=start + end, "");
    }
    let out = out.trim();
    let said = !out.is_empty() && !NOT_SAID.iter().any(|start| out.starts_with(start));
    said.then(|| out.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const AT: &str = "2026-12-30T10:00:00Z";

    fn said(app: ProviderKind, line: Value) -> Vec<String> {
        let heard = heard_in(app, &line.to_string()).into_iter();
        heard
            .map(|heard| match heard {
                Heard::Person(words) => format!("person: {}", words.text),
                Heard::Agent(words) => format!("agent: {}", words.text),
                Heard::Begins(_) => "begins".into(),
                Heard::Ends => "ends".into(),
            })
            .collect()
    }

    #[test]
    fn claude_codes_log_gives_only_what_the_person_and_the_agent_said() {
        let user = |content: Value, from: &str| {
            said(
                ProviderKind::ClaudeCode,
                json!({ "type": "user", "uuid": "u1", "timestamp": AT, "origin": { "kind": from },
                    "message": { "role": "user", "content": content } }),
            )
        };
        let paste = "<pasted_content id=\"1\">\nSlower\n</pasted_content>\n<system-reminder>x</system-reminder> please";
        assert_eq!(
            user(json!(paste), "human"),
            ["begins", "person: Slower\n\n please"]
        );
        let picture = json!([{ "type": "image" }, { "type": "text", "text": "Like this" }]);
        assert_eq!(user(picture, "human"), ["begins", "person: Like this"]);
        for hidden in [
            "<bash-input>ls</bash-input>",
            "<command-name>/clear</command-name>",
        ] {
            assert_eq!(user(json!(hidden), "human"), ["begins"]);
        }
        assert_eq!(
            user(json!("A job is done"), "task-notification"),
            ["begins"]
        );
        let stopped = json!([{ "type": "text", "text": "[Request interrupted by user]" }]);
        assert_eq!(user(stopped, "human"), ["ends"]);

        let queued = |from: &str| {
            said(
                ProviderKind::ClaudeCode,
                json!({ "type": "attachment", "uuid": "q1", "timestamp": AT, "attachment": {
                    "type": "queued_command", "commandMode": "prompt", "prompt": "Also blue",
                    "origin": { "kind": from } } }),
            )
        };
        assert_eq!(queued("human"), ["person: Also blue"]);
        assert!(queued("peer").is_empty());

        let answer = |part: Value, stop: &str, side: bool| {
            said(
                ProviderKind::ClaudeCode,
                json!({ "type": "assistant", "uuid": "a1", "timestamp": AT, "isSidechain": side,
                    "message": { "id": "m1", "stop_reason": stop, "content": [part] } }),
            )
        };
        let text = json!({ "type": "text", "text": "It is slower now." });
        let whole = ["agent: It is slower now.", "ends"];
        assert_eq!(answer(text.clone(), "end_turn", false), whole);
        assert!(answer(text, "end_turn", true).is_empty());
        let thought = json!({ "type": "thinking", "thinking": "SECRET" });
        assert!(answer(thought, "tool_use", false).is_empty());
        let result = json!({ "type": "user", "timestamp": AT, "message": { "content": [
            { "type": "tool_result", "content": "SECRET" }] } });
        assert!(said(ProviderKind::ClaudeCode, result).is_empty());
    }

    #[test]
    fn codex_and_antigravity_say_which_words_are_the_persons() {
        let codex = |role: &str, kinds: Value, texts: [&str; 2]| {
            let content = texts.map(|text| json!({ "type": "input_text", "text": text }));
            said(
                ProviderKind::Codex,
                json!({ "type": "response_item", "timestamp": AT, "payload": { "type": "message",
                    "id": "i1", "role": role, "content": content,
                    "internal_chat_message_metadata_passthrough": { "content_item_kinds": kinds } } }),
            )
        };
        let kinds = json!(["images.wrapper", "user.text"]);
        let asked = codex("user", kinds, ["<image>", "Make it blue"]);
        assert_eq!(asked, ["person: Make it blue"]);
        let own = json!(["agents_md.instructions", "environments.environment_context"]);
        assert!(codex("user", own, ["# AGENTS", "SECRET"]).is_empty());
        assert!(codex("developer", json!([]), ["SECRET", ""]).is_empty());
        let answer = codex("assistant", json!([]), ["It is", "blue."]);
        assert_eq!(answer, ["agent: It is\n\nblue."]);

        let agy = |kind: &str, content: &str, calls: Value| {
            said(
                ProviderKind::Agy,
                json!({ "step_index": 4, "type": kind, "status": "DONE", "created_at": AT,
                    "content": content, "thinking": "SECRET", "tool_calls": calls }),
            )
        };
        let request = "<USER_REQUEST>\nMake it blue\n</USER_REQUEST>\n<ADDITIONAL_METADATA>SECRET";
        assert_eq!(
            agy("USER_INPUT", request, json!([])),
            ["person: Make it blue"]
        );
        let call = json!([{ "name": "edit" }]);
        assert_eq!(agy("PLANNER_RESPONSE", "On it.", call), ["agent: On it."]);
        assert_eq!(
            agy("PLANNER_RESPONSE", "Done.", json!([])),
            ["agent: Done.", "ends"]
        );
        assert!(agy("SYSTEM_MESSAGE", "SECRET", json!([])).is_empty());
    }
}
