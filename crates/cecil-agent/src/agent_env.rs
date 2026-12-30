//! The environment an agent that cecil starts gets.

use std::collections::{BTreeMap, HashMap};

/// Environment variables from a parent agent session that must never leak into child runs.
pub const PARENT_SESSION_ENV_VARS: &[&str] = &[
    "CLAUDECODE",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_PROJECT_DIR",
    "CODEX_THREAD_ID",
];

/// Construct a sanitized child environment without cecil internal secrets or parent agent sessions.
pub fn sanitized_agent_env(
    base: &HashMap<String, String>,
    overrides: &BTreeMap<String, String>,
) -> HashMap<String, String> {
    let mut env = HashMap::new();
    for (key, value) in base {
        let is_internal = key.starts_with("CECIL_")
            || key.starts_with("MOTION_")
            || key.starts_with("OPEN_MOTION_")
            || key == "ELECTRON_RUN_AS_NODE";
        let is_parent = PARENT_SESSION_ENV_VARS.contains(&key.as_str());
        if !is_internal && !is_parent {
            env.insert(key.clone(), value.clone());
        }
    }
    for (key, value) in overrides {
        env.insert(key.clone(), value.clone());
    }
    env
}

/// Sets the env var `key` to 1 for both the spawned agent and its MCP server when `on`; clears it
/// otherwise.
pub fn apply_env_flag(
    child_env: &mut HashMap<String, String>,
    mcp_env: &mut BTreeMap<String, String>,
    key: &str,
    on: bool,
) {
    if on {
        child_env.insert(key.to_string(), "1".to_string());
        mcp_env.insert(key.to_string(), "1".to_string());
    } else {
        child_env.remove(key);
        mcp_env.remove(key);
    }
}
