//! Made-up numbers for the Usage page.

use std::collections::BTreeMap;
use std::sync::Arc;

use cecil_agent::usage_report::{Ask, UsageReport, add_up, cost};
use cecil_store::usage::{PlanLimit, StartedBy, Tokens, UsageApp, UsageRow, WorkKind};

use super::settings::settings;
use crate::settings_usage::week;
use crate::state::{AppState, SettingsSection};

/// A Tuesday afternoon.
const NOW: i64 = 1_798_580_000_000;
const HOUR: i64 = 3_600_000;

/// Days ago, agent, model, video, step, and how many thousand tokens.
const USED: [(i64, UsageApp, &str, &str, WorkKind, u64); 13] = {
    use UsageApp::{ClaudeCode, Codex};
    use WorkKind::{Checking, Drawing, Edits, Export, Ideas, Storyboard};
    const OPUS: &str = "claude-opus-5-6";
    const SONNET: &str = "claude-sonnet-5-6";
    const LUNA: &str = "gpt-6-luna";
    [
        (6, ClaudeCode, SONNET, "night-side", Edits, 90),
        (5, ClaudeCode, SONNET, "snow-line", Ideas, 220),
        (1, ClaudeCode, OPUS, "dusk-crossing", Ideas, 1400),
        (1, ClaudeCode, OPUS, "dusk-crossing", Storyboard, 300),
        (1, Codex, LUNA, "dusk-crossing", Drawing, 310),
        (1, ClaudeCode, OPUS, "snow-line", Edits, 900),
        (0, ClaudeCode, OPUS, "dusk-crossing", Ideas, 500),
        (0, ClaudeCode, OPUS, "dusk-crossing", Edits, 2200),
        (0, ClaudeCode, SONNET, "dusk-crossing", Checking, 900),
        (0, Codex, LUNA, "dusk-crossing", Drawing, 420),
        (0, ClaudeCode, OPUS, "dusk-crossing", Export, 80),
        (0, ClaudeCode, OPUS, "night-side", Edits, 340),
        (0, ClaudeCode, OPUS, "night-side", Checking, 160),
    ]
};

fn rows() -> Vec<UsageRow> {
    let row = |(days, app, model, project, work, thousand): (i64, _, &str, &str, _, u64)| {
        let all = thousand * 1000;
        let tokens = Tokens {
            new_input: all / 12,
            cache_read: all * 16,
            cache_write: all * 72 / 100,
            cache_write_hour: 0,
            output: all - all / 12 - all * 72 / 100,
        };
        UsageRow {
            at: NOW - days * 24 * HOUR,
            app,
            by: StartedBy::Terminal,
            project: Some(project.into()),
            model: Some(model.into()),
            work,
            tokens,
            session: None,
            usd: cost(Some(model), &tokens, false),
            unknown: false,
        }
    };
    USED.map(row).into()
}

fn limits() -> BTreeMap<UsageApp, Vec<PlanLimit>> {
    let limit = |minutes, used, hours| PlanLimit {
        minutes,
        used: Some(used),
        resets_at: NOW + hours * HOUR,
        heard_at: NOW,
    };
    let week = 7 * 24 * 60;
    BTreeMap::from([
        (UsageApp::ClaudeCode, vec![limit(week, 0.26, 140)]),
        (
            UsageApp::Codex,
            vec![limit(300, 0.34, 4), limit(week, 0.16, 110)],
        ),
    ])
}

fn made(ask: &Ask) -> Option<Arc<UsageReport>> {
    Some(Arc::new(add_up(&rows(), limits(), ask, NOW)))
}

pub(super) fn all_videos_report() -> Option<Arc<UsageReport>> {
    made(&week())
}

pub(super) fn all_videos() -> AppState {
    let mut s = settings(SettingsSection::Usage);
    s.usage.shown = made(&s.usage.ask);
    s
}

pub(super) fn one_video() -> AppState {
    let mut s = settings(SettingsSection::Usage);
    s.usage.ask.project = Some("dusk-crossing".into());
    s.usage.shown = made(&s.usage.ask);
    s
}

pub(super) fn nothing() -> AppState {
    let mut s = settings(SettingsSection::Usage);
    let none = add_up(&[], BTreeMap::new(), &s.usage.ask, NOW);
    s.usage.shown = Some(Arc::new(none));
    s
}
