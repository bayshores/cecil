//! A new round of versions: saved with what each option carries, then its clips start.

use serde_json::{Value, json};

use crate::AgentService;
use crate::try_clips::{PreparedRound, mark_rendering, spawn_render};
use crate::types::AgentError;

fn copy_extra_option_fields(round: &mut Value, raw_options: &[Value], keys: &[&str]) {
    if let Some(opts) = round.get_mut("options").and_then(Value::as_array_mut) {
        for (opt, raw) in opts.iter_mut().zip(raw_options.iter()) {
            if let (Some(dst), Some(src)) = (opt.as_object_mut(), raw.as_object()) {
                for key in keys {
                    if let Some(val) = src.get(*key) {
                        dst.insert((*key).to_string(), val.clone());
                    }
                }
            }
        }
    }
}

/// Saves a new round and starts its clips: the round, whether clips render, and the event for the
/// app. Ideas the person does not need to see (`ideas_stop::pass`) are kept without clips.
/// `kept` names what else of each sent option its round keeps.
pub(crate) async fn start_round(
    svc: &AgentService,
    project_id: &str,
    input: &Value,
    kept: Option<(&[Value], &[&str])>,
    prepared: Option<PreparedRound>,
) -> Result<(Value, bool, Value), AgentError> {
    let settings = svc.dashboard_state().settings();
    let (round, passed) = svc
        .agent_state()
        .update(project_id, |state| {
            let stand = (prepared.as_ref())
                .map(|made| crate::ideas_stop::stand(state, &settings, &made.before));
            let mut round = crate::tries::create_try_round(state, input)?;
            if let Some((options, keys)) = kept {
                copy_extra_option_fields(&mut round, options, keys);
            }
            let passed = round["kind"] == "sketch"
                && stand.is_some_and(|stand| crate::ideas_stop::pass(&mut round, stand));
            if let Some(prepared) = prepared.as_ref().filter(|_| !passed) {
                mark_rendering(&mut round, prepared);
            }
            crate::tries::keep(state, &round);
            crate::who_asked::note(svc, state);
            Ok::<_, AgentError>((round, passed))
        })
        .await??;
    let prepared = prepared.filter(|_| !passed);
    let rendering = prepared.is_some();
    if let Some(prepared) = prepared {
        let id = round["id"].as_str().unwrap_or_default().to_string();
        spawn_render(svc, project_id.to_string(), id, prepared);
    }
    let event = json!({ "type": "try_created", "projectId": project_id, "round": round });
    let event = crate::notes::emit_project_event(svc, project_id, event).await;
    Ok((round, rendering, event))
}
