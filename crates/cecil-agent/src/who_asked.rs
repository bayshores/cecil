//! Which agent asked the person something: the one that runs in the video's chat in the app, or one
//! from outside (a terminal). The app wakes its own agent with an answer only when that one asked.

use cecil_store::AgentState;
use serde_json::{Value, json};

use crate::AgentService;

/// The field of a kept question: the video's chat had an agent at work when it was asked.
const IN_APP: &str = "inApp";

/// Marks the questions that were just asked.
pub(crate) fn note(svc: &AgentService, state: &mut AgentState) {
    let chat = state.extra.get("chat").and_then(|chat| chat["id"].as_str());
    let in_app = chat.is_some_and(|id| svc.chat().is_running(id));
    let tries = state.extra.get_mut("tries").and_then(Value::as_array_mut);
    let waiting = (tries.into_iter().flatten().chain(&mut state.stops))
        .filter(|round| matches!(round["status"].as_str(), Some("waiting" | "rendering")))
        .filter(|round| round[IN_APP].is_null());
    for round in waiting {
        round[IN_APP] = json!(in_app);
    }
}

/// Whether the app's own agent asked `id`. `None` for a question from before cecil kept that.
pub fn asked_in_app(state: &AgentState, id: &str) -> Option<bool> {
    let tries = state.extra.get("tries").and_then(Value::as_array);
    (tries.into_iter().flatten().chain(&state.stops)).rfind(|round| round["id"] == id)?[IN_APP]
        .as_bool()
}
