//! One turn of Codex that is given pictures and sound, over its app server: `codex exec` takes no
//! sound, and no app of it takes a video file.

use std::collections::HashMap;
use std::process::Stdio;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;

use crate::providers::{ChatStreamEvent, Given, ProviderConfig, ProviderTurnResult};
use crate::types::AgentError;

/// What the model does without a tool.
const NO_TOOL: [&str; 3] = ["userMessage", "agentMessage", "reasoning"];

/// The parts of the message: what was given, as files in the turn's own folder, and the question.
fn message(config: &ProviderConfig, given: &Given, asked: &str) -> std::io::Result<Vec<Value>> {
    let keep = |name: String, file: &[u8]| {
        let path = config.folder.join(name);
        std::fs::write(&path, file).map(|()| path)
    };
    let mut parts = Vec::new();
    for (index, sheet) in given.sheets.iter().enumerate() {
        let path = keep(format!("stills-{index:02}.jpg"), sheet)?;
        parts.push(json!({ "type": "localImage", "path": path }));
    }
    if let Some(sound) = &given.sound {
        let path = keep("sound.wav".to_string(), sound)?;
        parts.push(json!({ "type": "localAudio", "path": path }));
    }
    parts.push(json!({ "type": "text", "text": asked }));
    Ok(parts)
}

pub(crate) async fn turn(
    config: &ProviderConfig,
    given: &Given,
    asked: &str,
    env: &HashMap<String, String>,
    mut on_event: impl FnMut(ChatStreamEvent),
    mut stopped: watch::Receiver<bool>,
) -> Result<ProviderTurnResult, AgentError> {
    let parts = message(config, given, asked)?;
    let label = config.kind.label();
    let mut child = Command::new(&config.program)
        .args(["app-server", "--disable", "shell_tool"])
        .current_dir(&config.cwd)
        .env_clear()
        .envs(env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| AgentError::Internal(format!("{label} could not start: {e}")))?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(AgentError::Internal(format!("{label} gave no way in")));
    };
    let mut result = ProviderTurnResult::default();
    let ended = |error: String| Some(error).filter(|error| !error.is_empty());
    let start = json!({
        "model": config.model,
        "cwd": config.cwd,
        "sandbox": "read-only",
        "approvalPolicy": "never",
    });
    let mut next = vec![
        json!({ "id": 1, "method": "initialize",
                "params": { "clientInfo": { "name": "cecil", "version": "1" } } }),
        json!({ "method": "initialized" }),
        json!({ "id": 2, "method": "thread/start", "params": start }),
    ];
    let mut lines = BufReader::new(stdout).lines();
    loop {
        for line in next.drain(..) {
            stdin.write_all(format!("{line}\n").as_bytes()).await?;
        }
        stdin.flush().await?;
        let line = tokio::select! {
            line = lines.next_line() => line?,
            _ = stopped.changed() => {
                result.cancelled = true;
                break;
            }
        };
        let Some(line) = line else {
            result.error = ended(format!("{label} ended before it answered"));
            break;
        };
        let Ok(said) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let params = &said["params"];
        match (said["id"].as_u64(), said["method"].as_str()) {
            // Of the two answers that matter, the thread's says where to ask.
            (Some(_), None) if !said["error"].is_null() => {
                let why = said["error"]["message"].as_str().unwrap_or("it refused");
                result.error = ended(why.to_string());
                break;
            }
            (Some(2), None) => {
                let id = said["result"]["thread"]["id"].as_str().unwrap_or_default();
                result.session = Some(id.to_string());
                on_event(ChatStreamEvent::Session { id: id.to_string() });
                next.push(json!({ "id": 3, "method": "turn/start", "params": {
                    "threadId": id, "effort": config.effort, "input": parts,
                } }));
            }
            // It asks to be allowed something.
            (Some(_), Some(name)) => on_event(tool(name)),
            (None, Some("item/started")) => {
                let kind = params["item"]["type"].as_str().unwrap_or_default();
                if !NO_TOOL.contains(&kind) {
                    on_event(tool(kind));
                }
            }
            (None, Some("item/completed")) if params["item"]["type"] == "agentMessage" => {
                result.text = params["item"]["text"].as_str().unwrap_or("").to_string();
            }
            (None, Some("turn/completed")) => {
                result.ok = params["turn"]["status"] == "completed";
                let why = params["turn"]["error"]["message"].as_str();
                result.error = why.map(str::to_string);
                break;
            }
            _ => {}
        }
        if *stopped.borrow() {
            result.cancelled = true;
            break;
        }
    }
    let _ = child.kill().await;
    Ok(result)
}

fn tool(name: &str) -> ChatStreamEvent {
    ChatStreamEvent::Tool {
        name: name.to_string(),
        said: None,
        target: None,
    }
}
