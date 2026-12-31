//! `notes {action:"wait", id}`: the agent waits in the call while a stop, ideas to pick from or a
//! question about missing material wait in cecil, and goes on as soon as the person answers there. Read-only: it reads
//! the agent state (one file stat per check; the file is parsed again only when it changed) and
//! never writes.
//!
//! What the person types meanwhile may be the answer or a question back. cecil does not guess: the
//! agent gets the words (`person_wrote`), the call ends, and the question stays open until the
//! agent records an answer or the person clicks one.

use std::time::Duration;

use cecil_store::AgentState;
use serde_json::{Value, json};

use crate::AgentService;
use crate::stop_record::takes_shape;
use crate::types::{AgentError, ToolResponse};

/// Seconds one call waits when `seconds` is not given: short enough for clients that end a tool
/// call after a minute.
const DEFAULT_WAIT_SECS: f64 = 50.0;
/// The longest one call waits.
const MAX_WAIT_SECS: f64 = 240.0;
const CHECK_EVERY: Duration = Duration::from_millis(500);

fn wait_call(id: &str) -> String {
    format!("notes {}", json!({ "action": "wait", "id": id }))
}

/// The kind of an inbox line with words the person typed while a question waits.
const WROTE: &str = "reply";

/// What `round` asks and offers, for an agent that no longer has it in mind.
fn question_words(round: &Value) -> String {
    let text = |of: &Value, key: &str| of[key].as_str().unwrap_or("").trim().to_string();
    let options = round["options"].as_array().into_iter().flatten();
    let options = options.map(|option| {
        let (letter, name) = (text(option, "letter"), text(option, "name"));
        format!("\n{letter}: {name}. {}", text(option, "detail"))
    });
    let (id, asked) = (text(round, "id"), text(round, "question"));
    format!("{id} asks: {asked}{}\n\n", options.collect::<String>())
}

/// What the agent hears about `words`, typed while question `id` waits in cecil.
pub fn wrote_message(state: &AgentState, id: &str, words: &str) -> String {
    let tries = state.extra.get("tries").and_then(Value::as_array);
    let mut rounds = state.stops.iter().chain(tries.into_iter().flatten());
    let round = rounds.rfind(|round| round["id"] == id);
    let record = if crate::tries::is_round_id(id) {
        json!({ "action": "tries", "id": id, "pick": "<A, none, other or yours>", "words": "<their words>" })
    } else {
        json!({ "action": "answer", "id": id, "rev": round.map(|round| &round["rev"]),
            "words": "<their words>", "read_as": "<how you read them>" })
    };
    format!(
        "While {id} waits the person wrote:\n\n{words}\n\n{}{id} is still open. If they ask \
         something, answer in the chat in one or two sentences, then {}. If it is their answer to \
         {id}, record it: notes {record}. If you cannot tell, ask them. Never take a question for a yes.",
        round.map(question_words).unwrap_or_default(),
        wait_call(id)
    )
}

/// Puts `words` in the agent's inbox. A `wait` for `id` ends with them.
pub async fn person_wrote(
    svc: &AgentService,
    project_id: &str,
    id: &str,
    words: &str,
) -> Result<(), AgentError> {
    let kept = svc.agent_state();
    kept.update(project_id, |state| {
        let mut line = crate::notes::inbox_entry(WROTE, wrote_message(state, id, words));
        line["about"] = json!(id);
        state.inbox.push(line);
    })
    .await?;
    Ok(())
}

/// What the agent reads once the stop is answered. The inbox line cecil wrote for this answer
/// (it says what to do next) is put above this answer by the call itself, so it is not repeated;
/// when it was read before, the answer says how the stop passed.
fn answered_text(state: &AgentState, round: &Value, id: &str) -> String {
    let unread = state
        .inbox
        .iter()
        .any(|item| item["kind"] == "stop" && item["stopId"].as_str() == Some(id));
    if unread {
        format!("{id} was answered in cecil (above).")
    } else {
        format!("{id}: {}.", crate::stop_answer::how_passed(round))
    }
}

pub(crate) async fn notes_wait(
    svc: &AgentService,
    project_id: &str,
    input: &Value,
) -> Result<ToolResponse, AgentError> {
    let seconds = input
        .get("seconds")
        .and_then(Value::as_f64)
        .unwrap_or(DEFAULT_WAIT_SECS)
        .clamp(0.0, MAX_WAIT_SECS);
    let asked_id = input
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty());
    let deadline = tokio::time::Instant::now() + Duration::from_secs_f64(seconds);
    loop {
        let state = svc.agent_state().read(project_id).await?;
        let round = match asked_id {
            // The id (C1), or the stop's name (rough): its latest round.
            Some(id) => state.stops.iter().rev().find(|round| {
                [&round["id"], &round["kind"]]
                    .iter()
                    .filter_map(|name| name.as_str())
                    .any(|name| name.eq_ignore_ascii_case(id))
            }),
            None => state
                .stops
                .iter()
                .rev()
                .find(|round| crate::stops::is_waiting(round) || takes_shape(round)),
        };
        // Versions to pick from (T1) wait the same way; without an id, the newest that waits.
        let tries = state.extra.get("tries").and_then(Value::as_array);
        let picks = tries
            .into_iter()
            .flatten()
            .rev()
            .find(|round| match asked_id {
                Some(id) => round["id"]
                    .as_str()
                    .is_some_and(|own| own.eq_ignore_ascii_case(id)),
                None => crate::ideas_stop::waits(round),
            });
        // What the video lacks is asked too (M1); its answer says all the agent needs.
        let need = match asked_id {
            Some(id) => crate::needs::by_id(&state, id),
            None => crate::needs::open_needs(&state)
                .into_iter()
                .find(|need| need["status"] == "open"),
        };
        if let Some(need) = need.filter(|_| round.is_none() && picks.is_none()) {
            let id = need["id"].as_str().unwrap_or("").to_string();
            if need["status"] != "open" {
                let data = json!({ "id": id, "status": need["status"], "answer": need["answer"] });
                return Ok(ToolResponse::ok(data, crate::needs::answer_words(&need)));
            }
            if tokio::time::Instant::now() >= deadline {
                let text = format!("{id} still waits for the person in cecil.");
                let data = json!({ "id": id, "status": "waiting" });
                return Ok(ToolResponse::ok(data, text).with_next(wait_call(&id)));
            }
            tokio::time::sleep(CHECK_EVERY.min(deadline - tokio::time::Instant::now())).await;
            continue;
        }
        let round = round.or(picks);
        let Some(round) = round else {
            return Ok(match asked_id {
                Some(id) => ToolResponse::error(
                    "not_found",
                    format!("cecil never asked {id} in this project."),
                ),
                None => ToolResponse::ok(
                    json!({ "status": "nothing_waiting" }),
                    "Nothing waits for the person.",
                ),
            });
        };
        let id = round["id"].as_str().unwrap_or("").to_string();
        let status = round["status"].as_str().unwrap_or("").to_string();
        // Answered, but cecil still gives the scene the shape they chose: not theirs to edit yet.
        let shaping = takes_shape(round);
        if !crate::quick_questions::still_waits(&state, round) && !shaping {
            let (answer, text) = if crate::tries::is_round_id(&id) {
                (
                    &round["pick"],
                    crate::quick_questions::outcomes(&state, round),
                )
            } else {
                (&round["answer"], answered_text(&state, round, &id))
            };
            let data = json!({ "id": id, "status": status, "answer": answer });
            return Ok(ToolResponse::ok(data, text));
        }
        let wrote = |line: &Value| line["kind"] == WROTE && line["about"] == id.as_str();
        if state.inbox.iter().any(wrote) {
            let data = json!({ "id": id, "status": "waiting", "wrote": true });
            let text = format!("The person wrote something (above). {id} still waits.");
            return Ok(ToolResponse::ok(data, text).with_next(wait_call(&id)));
        }
        if tokio::time::Instant::now() >= deadline {
            let text = if shaping {
                format!(
                    "{id} was answered in cecil; cecil is still giving the scene the shape they chose."
                )
            } else {
                format!("{id} still waits for the person in cecil.")
            };
            return Ok(
                ToolResponse::ok(json!({ "id": id, "status": "waiting" }), text)
                    .with_next(wait_call(&id)),
            );
        }
        tokio::time::sleep(CHECK_EVERY.min(deadline - tokio::time::Instant::now())).await;
    }
}
