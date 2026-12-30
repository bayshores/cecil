//! The clips of a round whose maker is gone: cecil was closed, or an agent's own cecil ended, while
//! they rendered. The next cecil that shows the project makes them.

use serde_json::{Value, json};

use crate::AgentService;
use crate::try_clips::{mark_rendering, prepare_round, spawn_render};
use cecil_store::AgentState;

/// Its clips render, and the process that makes them is no longer there.
fn is_left(round: &Value) -> bool {
    round["status"] == "rendering"
        && !(round["maker"].as_u64()).is_some_and(crate::render_jobs::is_alive)
}

/// Starts the clips of every round in `state` that was left. Without one it only looks at the
/// state, so the app may ask each time it reads one.
pub async fn finish(svc: &AgentService, project_id: &str, state: &AgentState) {
    let tries = state.extra.get("tries").and_then(Value::as_array);
    let left = tries.into_iter().flatten().filter(|round| is_left(round));
    for round in left {
        let id = round["id"].as_str().unwrap_or_default().to_string();
        let mut asked = round.clone();
        asked["scene"] = round["sceneId"].clone();
        let prepared = Box::pin(prepare_round(svc, project_id, &asked)).await;
        let prepared = prepared.map_err(|e| e.to_string());
        // Another cecil may have started them since.
        let taken = svc.agent_state().update(project_id, |state| {
            let round = (state.extra.get_mut("tries"))
                .and_then(Value::as_array_mut)
                .and_then(|rounds| rounds.iter_mut().find(|r| r["id"] == json!(id)))
                .filter(|round| is_left(round))?;
            match &prepared {
                Ok(Some(prepared)) => mark_rendering(round, prepared),
                Ok(None) => round["status"] = json!("waiting"),
                Err(why) => {
                    round["status"] = json!("failed");
                    round["error"] = json!(why);
                }
            }
            Some(())
        });
        if let (Ok(Some(())), Ok(Some(prepared))) = (taken.await, prepared) {
            spawn_render(svc, project_id.to_string(), id, prepared);
        }
    }
}
