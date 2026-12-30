//! Calls from a side chat. They look at the video and change nothing: no edit, no record in the
//! video's agent state, no name among the agents at work. The main agent's messages stay for it.

use serde_json::{Value, json};

use crate::AgentService;
use crate::types::{AgentError, CallerContext, ToolResponse, ToolVerb};

/// How the agent of a side chat talks.
pub const SIDE_RULES: &str = "\
You answer a person's questions in a side chat of the cecil app. Another agent makes their video in \
the main chat at the same time.
- Answer in one to three plain sentences, everyday words. Look at the video first when the answer \
depends on it: cecil's status, inspect and look.
- You can't change anything, and you don't start or promise work. When something should change, \
write the exact message they can send in the main chat, on its own at the end.
- What the main chat said is there for you to know. Don't answer it and don't carry on its job.
- No codes (T2, L4), file paths or tool names. Say so when you don't know.";

/// The tools a side chat has.
pub const SIDE_TOOLS: [ToolVerb; 3] = [ToolVerb::Status, ToolVerb::Inspect, ToolVerb::Look];

/// The `look` modes that only draw the video. The others save what they found.
const SIDE_LOOKS: [&str; 11] = [
    "sheet", "frame", "frames", "zoom", "strip", "compare", "source", "board", "motion", "sound",
    "audio",
];

/// What a handler leaves in its answer for the write that a side call does not do.
const RECORDS: [&str; 5] = [
    crate::check::CHECKED_KEY,
    crate::deck_notes::DEALT_KEY,
    crate::stop_lines::SOURCE_LOOK_KEY,
    crate::look_frames::SEEN_KEY,
    crate::origin::ORIGIN_KEY,
];

pub(crate) async fn run(
    svc: &AgentService,
    verb: ToolVerb,
    input: &Value,
    caller: &CallerContext,
    project_id: Option<&str>,
) -> Result<ToolResponse, AgentError> {
    if !SIDE_TOOLS.contains(&verb) {
        return Err(refusal("It has status, inspect and look."));
    }
    if verb == ToolVerb::Look && !only_draws(input) {
        let modes = SIDE_LOOKS.join(", ");
        return Err(refusal(&format!("look here has these modes: {modes}.")));
    }
    let mut resp = crate::service::run_verb(svc, verb, input, caller).await?;
    if let Some(data) = resp.data.as_object_mut() {
        for key in RECORDS {
            data.remove(key);
        }
    }
    // The next step belongs to the agent that makes the video.
    resp.next = None;
    let data_dir = &svc.config().data_dir;
    Ok(crate::service::enforce_token_budget_with_spill(
        resp, data_dir, project_id, verb,
    ))
}

fn only_draws(input: &Value) -> bool {
    let mode = input.get("mode").unwrap_or(&json!("sheet")).clone();
    mode.as_str().is_some_and(|mode| SIDE_LOOKS.contains(&mode))
}

fn refusal(what: &str) -> AgentError {
    AgentError::Locked(format!(
        "A side chat can't change the video. {what} When something should change, write the \
         person a message they can send in the main chat."
    ))
}
