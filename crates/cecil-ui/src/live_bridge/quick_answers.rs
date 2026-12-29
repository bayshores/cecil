//! Quick questions: several answers at once, an answer the person changes, and how both stand in
//! the video's chat.

use cecil_agent::quick_questions::asked;

use super::*;
use crate::state::AnsweredQuestion;

/// The answer to a quick question as its message in the chat says it, and whether another question
/// of the same call still waits. `None` for any other question.
pub(super) async fn said(
    service: &AgentService,
    target: &DecisionTarget,
) -> Option<(String, bool)> {
    let state = service.agent_state().read(&target.project_id).await.ok()?;
    let all = asked(&state);
    let one = all.iter().find(|one| one.id == target.item_id)?;
    let more = all.iter().any(|one| one.answer.is_none());
    Some((one.as_said()?, more))
}

/// The person checked several answers and sent them.
pub(super) async fn use_several(
    ctx: &mut CommandCtx<'_>,
    target: DecisionTarget,
    picks: Vec<usize>,
) {
    let letters: Vec<&str> = (picks.iter())
        .filter_map(|index| cecil_agent::tries::TRY_LETTERS.get(*index).copied())
        .collect();
    let input = json!({ "action": "pick", "project": target.project_id, "id": target.item_id,
        "pick": letters });
    send_and_tell(ctx, target, input).await;
}

/// Saves an answer, shows it in the chat, and the agent goes on after the last one.
pub(super) async fn send_and_tell(ctx: &mut CommandCtx<'_>, target: DecisionTarget, input: Value) {
    let heard = super::decisions::agent_hears(ctx.service, &target.project_id);
    let sent = send(ctx, &target, input).await;
    if sent.is_ok()
        && let Some((words, more)) = said(ctx.service, &target).await
        && let Err(why) =
            super::chat::tell_answer(ctx, &target.project_id, &words, heard || more).await
    {
        ctx.fail(why);
    }
    ctx.sync().await;
    match sent {
        Ok(()) => ctx.say(crate::decision::THANKS.to_string()),
        Err(why) => ctx.fail(why),
    }
}

/// "Change" on an answer: the question waits again.
pub(super) async fn ask_again(ctx: &mut CommandCtx<'_>, target: DecisionTarget) {
    let input = json!({ "action": "tries", "project": target.project_id, "id": target.item_id,
        "again": true });
    let asked = send(ctx, &target, input).await;
    ctx.sync().await;
    if let Err(why) = asked {
        ctx.fail(why);
    }
}

async fn send(ctx: &CommandCtx<'_>, target: &DecisionTarget, input: Value) -> Result<(), String> {
    let project = Some(target.project_id.clone());
    let sent = ask_engine(ctx.service, ToolVerb::Notes, input, project).await;
    sent.map(|_| ()).map_err(|why| why.to_string())
}

/// A message of the person in the chat: words they typed, or their answer to a quick question,
/// which stands under that question. Only the newest answer to a question shows.
pub(super) enum Said {
    Typed,
    Answer(String, AnsweredQuestion),
    Gone,
}

pub(super) fn said_as(
    questions: &[cecil_agent::quick_questions::Asked],
    text: &str,
    can_change: bool,
) -> Said {
    let Some(one) = questions.iter().find(|one| one.is_answered_by(text)) else {
        return Said::Typed;
    };
    match (&one.answer, one.as_said()) {
        (Some(answer), Some(said)) if said == text => Said::Answer(
            answer.clone(),
            AnsweredQuestion {
                id: one.id.clone(),
                question: one.question.clone(),
                can_change: can_change && cecil_agent::tries::is_round_id(&one.id),
            },
        ),
        _ => Said::Gone,
    }
}
