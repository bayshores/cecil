//! The numbers an agent tells while cecil runs it.

use cecil_store::usage::PlanLimit;
use serde_json::Value;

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
