//! What the video lacks, as a question with answers to click: the person adds the file, picks what
//! the agent does without it, or says it in their own words.

use cecil_agent::needs::HAVE_IT;

use super::*;

/// The oldest thing an agent asked the person for that has no answer yet.
fn open(state: &AgentState) -> Option<Value> {
    let mut open = cecil_agent::needs::open_needs(state).into_iter();
    open.find(|need| need["status"] == "open")
}

pub(super) fn question(project_id: &str, state: &AgentState) -> Option<DecisionPayload> {
    let need = open(state)?;
    let text = |value: &Value| value.as_str().unwrap_or("").to_string();
    let answers = need["options"].as_array().into_iter().flatten();
    let answers = answers.map(|option| (text(&option["do"]), text(&option["cost"])));
    let options = std::iter::once((HAVE_IT.to_string(), String::new()))
        .chain(answers)
        .zip('A'..)
        .map(|((title, detail), letter)| DecisionOption {
            id: format!("material-{letter}"),
            letter,
            title,
            detail,
            recommended: false,
            pick_label: format!("Pick {letter}"),
        })
        .collect();
    Some(DecisionPayload {
        kind: DecisionKind::Material,
        target: DecisionTarget::new(project_id, value_id(&need)),
        question: text(&need["ask"]),
        context_detail: None,
        options,
        watched_index: 0,
        span_start_secs: None,
        span_end_secs: None,
        message_text: String::new(),
        primary_label: HAVE_IT.to_string(),
        secondary_label: None,
        reject_label: None,
        film: None,
        quick: Default::default(),
        mixes: Vec::new(),
    })
}

/// The `notes` call for an answer: their own words, one of the answers, or "You decide".
pub(super) fn answer(
    state: &AgentState,
    id: &str,
    choice: Option<usize>,
    words: Option<&str>,
) -> Option<Value> {
    open(state).filter(|need| need["id"] == id)?;
    let answer = match (choice, words) {
        (Some(0), _) => "have".to_string(),
        (Some(number), _) => format!("option {number}"),
        (None, Some(_)) => "other".to_string(),
        (None, None) => "your call".to_string(),
    };
    Some(json!({ "action": "needs", "id": id, "answer": answer, "words": words }))
}

/// The files the person chose for the question are in the project: they are its answer.
pub(super) async fn give(
    ctx: &mut CommandCtx<'_>,
    target: DecisionTarget,
    files: Vec<MessageFile>,
) {
    let input = json!({ "action": "needs", "project": target.project_id, "id": target.item_id,
        "answer": "have", "media": named(&files) });
    super::quick_answers::send_and_tell(ctx, target, input).await;
}
