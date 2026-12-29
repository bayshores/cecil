//! The numbers an agent tells while cecil runs it.

use cecil_store::usage::{PlanLimit, Tokens};
use serde_json::Value;

use crate::providers::ChatStreamEvent;

/// What Claude Code says about the plan: each limit with how much is used, or only the time the
/// nearest one starts over.
pub(crate) fn claude_limits(info: &Value) -> Vec<PlanLimit> {
    let heard_at = chrono::Utc::now().timestamp_millis();
    let limit = |name: &str, said: &Value| {
        let minutes = match name {
            "five_hour" => 5 * 60,
            "seven_day" => 7 * 24 * 60,
            _ => return None,
        };
        Some(PlanLimit {
            minutes,
            used: said["utilization"].as_f64(),
            resets_at: said["resetsAt"].as_i64()? * 1000,
            heard_at,
        })
    };
    match info["unifiedWindows"].as_object() {
        Some(all) => (all.iter())
            .filter_map(|(name, said)| limit(name, said))
            .collect(),
        None => limit(info["rateLimitType"].as_str().unwrap_or(""), info)
            .into_iter()
            .collect(),
    }
}

/// The numbers Gemini gives for a turn so far. Its input holds the cached part too.
pub(crate) fn acp_tokens(usage: &Value) -> Tokens {
    let count = |key: &str| usage[key].as_u64().unwrap_or(0);
    let (read, write) = (count("cachedReadTokens"), count("cachedWriteTokens"));
    Tokens {
        new_input: count("inputTokens").saturating_sub(read + write),
        cache_read: read,
        cache_write: write,
        cache_write_hour: 0,
        output: count("outputTokens"),
    }
}

/// Tells what a turn used more than was told so far.
pub(crate) fn tell_used(
    now: Tokens,
    told: &mut Tokens,
    on_event: &mut impl FnMut(ChatStreamEvent),
) {
    let more = now.since(told);
    if !more.is_empty() {
        *told = now;
        on_event(ChatStreamEvent::Usage { tokens: more });
    }
}
