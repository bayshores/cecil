//! What the agents used, added up for people and agents: by day, agent, model, video and step.

use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

use cecil_store::usage::{PlanLimit, Tokens, UsageApp, UsageLedger, UsageRow, WorkKind, day_of};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::AgentService;
use crate::types::{AgentError, ToolResponse};

const DAY_MS: i64 = 86_400_000;
const MAX_DAYS: i64 = 365;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Price {
    id: Vec<String>,
    input: f64,
    cache_write: f64,
    cache_write_hour: Option<f64>,
    cache_read: f64,
    output: f64,
    /// How many times more the faster service costs.
    fast: Option<f64>,
    long: Option<LongPrice>,
}

/// A long prompt costs this many times more.
#[derive(Clone, Copy, Deserialize)]
struct LongPrice {
    over: u64,
    input: f64,
    output: f64,
}

#[derive(Deserialize)]
struct Prices {
    models: Vec<Price>,
}

static PRICES: LazyLock<HashMap<String, Price>> = LazyLock::new(|| {
    let read: Prices =
        serde_json::from_str(include_str!("usage_prices.json")).expect("the price table is valid");
    let mut prices = HashMap::new();
    for price in read.models {
        for id in price.id.clone() {
            let price = Price {
                id: Vec::new(),
                ..price
            };
            prices.insert(id, price);
        }
    }
    prices
});

/// The model without the date, the size of its memory and the effort an agent adds to its name.
fn plain_model(model: &str) -> &str {
    let name = model.split('[').next().unwrap_or(model);
    let Some((start, end)) = name.rsplit_once('-') else {
        return name;
    };
    let date = end.len() == 8 && end.bytes().all(|byte| byte.is_ascii_digit());
    let effort = matches!(end, "minimal" | "low" | "medium" | "high" | "xhigh" | "max");
    if date || effort { start } else { name }
}

/// What one answer costs at the maker's API price, in dollars. None when cecil has no price.
pub fn cost(model: Option<&str>, used: &Tokens, fast: bool) -> Option<f64> {
    let price = PRICES.get(plain_model(model?))?;
    let prompt = used.new_input + used.cache_read + used.cache_write;
    let long = price.long.filter(|long| prompt > long.over);
    let hour = used.cache_write_hour.min(used.cache_write);
    let input = used.new_input as f64 * price.input
        + used.cache_read as f64 * price.cache_read
        + (used.cache_write - hour) as f64 * price.cache_write
        + hour as f64 * price.cache_write_hour.unwrap_or(price.cache_write);
    let output = used.output as f64 * price.output;
    let sum =
        input * long.map_or(1.0, |long| long.input) + output * long.map_or(1.0, |long| long.output);
    let times = if fast { price.fast? } else { 1.0 };
    Some(sum * times / 1_000_000.0)
}

/// What one video, model, agent, step or day used.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Share {
    #[serde(flatten)]
    pub tokens: Tokens,
    pub total: u64,
    pub usd: f64,
    /// Some of it is from a model without a known price: `usd` is too low.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub usd_misses_some: bool,
    /// Sessions that gave no numbers.
    #[serde(skip_serializing_if = "is_zero")]
    pub unknown: u64,
}

fn is_zero(count: &u64) -> bool {
    *count == 0
}

impl Share {
    fn add(&mut self, row: &UsageRow) {
        self.tokens += row.tokens;
        self.total = self.tokens.total();
        self.usd += row.usd.unwrap_or(0.0);
        self.usd_misses_some |= row.usd.is_none() && !row.unknown;
        self.unknown += u64::from(row.unknown);
    }
}

/// A named share.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Part<K> {
    pub of: K,
    #[serde(flatten)]
    pub share: Share,
}

/// One video, and the steps its tokens went into, in the order a video is made.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Video {
    pub of: String,
    #[serde(flatten)]
    pub share: Share,
    pub work: Vec<Part<WorkKind>>,
}

/// What a report is about.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    /// The last so many days.
    pub days: i64,
    /// One video, or all.
    pub project: Option<String>,
    /// Add up only this day (`2026-12-29`). `UsageReport::days` stays whole.
    pub day: Option<String>,
}

/// One day: `2026-12-29`, and each agent's tokens without cache reads.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Day {
    pub day: String,
    pub total: u64,
    pub apps: BTreeMap<UsageApp, u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageReport {
    /// When it was made (ms since 1970); the last day is that day.
    pub at: i64,
    pub days: Vec<Day>,
    pub all: Share,
    pub apps: Vec<Part<UsageApp>>,
    pub models: Vec<Part<(UsageApp, String)>>,
    /// By id. Empty for the calls made before a video was open.
    pub projects: Vec<Video>,
    /// In the order a video is made.
    pub work: Vec<Part<WorkKind>>,
    pub limits: BTreeMap<UsageApp, Vec<PlanLimit>>,
}

fn largest_first<K>(shares: BTreeMap<K, Share>) -> Vec<Part<K>> {
    let parts = shares.into_iter().map(|(of, share)| Part { of, share });
    let mut parts: Vec<_> = parts.collect();
    parts.sort_by_key(|part| std::cmp::Reverse(part.share.total));
    parts
}

fn in_order<K>(shares: BTreeMap<K, Share>) -> Vec<Part<K>> {
    let parts = shares.into_iter().map(|(of, share)| Part { of, share });
    parts.collect()
}

/// What `ask` is about, up to `now`.
pub fn report(ledger: &UsageLedger, ask: &Ask, now: i64) -> UsageReport {
    let from = now - ask.days.clamp(1, MAX_DAYS) * DAY_MS;
    add_up(&ledger.since(from), ledger.limits(), ask, now)
}

/// The same for lines that were already read.
pub fn add_up(
    rows: &[UsageRow],
    mut limits: BTreeMap<UsageApp, Vec<PlanLimit>>,
    ask: &Ask,
    now: i64,
) -> UsageReport {
    let days = ask.days.clamp(1, MAX_DAYS);
    let project = ask.project.as_deref();
    let names: Vec<String> = (0..days)
        .rev()
        .map(|ago| day_of(now - ago * DAY_MS))
        .collect();
    let mut by_day: BTreeMap<&str, BTreeMap<UsageApp, u64>> = names
        .iter()
        .map(|day| (day.as_str(), BTreeMap::new()))
        .collect();
    let mut all = Share::default();
    let mut apps: BTreeMap<_, Share> = BTreeMap::new();
    let mut models: BTreeMap<_, Share> = BTreeMap::new();
    let mut projects: BTreeMap<_, (Share, BTreeMap<_, Share>)> = BTreeMap::new();
    let mut work: BTreeMap<_, Share> = BTreeMap::new();
    for row in rows {
        if project.is_some() && row.project.as_deref() != project {
            continue;
        }
        let date = day_of(row.at);
        let Some(day) = by_day.get_mut(date.as_str()) else {
            continue;
        };
        *day.entry(row.app).or_default() += row.tokens.total();
        if ask.day.as_ref().is_some_and(|only| *only != date) {
            continue;
        }
        all.add(row);
        apps.entry(row.app).or_default().add(row);
        let of = row.project.clone().unwrap_or_default();
        let video = projects.entry(of).or_default();
        video.0.add(row);
        if !row.unknown {
            video.1.entry(row.work).or_default().add(row);
            work.entry(row.work).or_default().add(row);
            if let Some(model) = &row.model {
                models.entry((row.app, model.clone())).or_default().add(row);
            }
        }
    }
    // A limit that started over since is full again, and cecil does not know how much of it is used.
    for limit in limits.values_mut() {
        limit.retain(|limit| limit.resets_at > now);
    }
    limits.retain(|_, limits| !limits.is_empty());
    let day = |day: &String| {
        let apps = by_day.get(day.as_str()).cloned().unwrap_or_default();
        Day {
            day: day.clone(),
            total: apps.values().sum(),
            apps,
        }
    };
    let videos = projects.into_iter().map(|(of, (share, work))| Video {
        of,
        share,
        work: in_order(work),
    });
    let mut projects: Vec<Video> = videos.collect();
    projects.sort_by_key(|video| std::cmp::Reverse(video.share.total));
    UsageReport {
        at: now,
        days: names.iter().map(day).collect(),
        all,
        apps: largest_first(apps),
        models: largest_first(models),
        projects,
        work: in_order(work),
        limits,
    }
}

/// `7.1M`, `680K`, `950`.
pub fn short(tokens: u64) -> String {
    match tokens {
        0..1_000 => tokens.to_string(),
        1_000..999_500 => format!("{}K", (tokens as f64 / 1_000.0).round()),
        999_950_000.. => format!("{:.1}B", tokens as f64 / 1_000_000_000.0),
        _ => format!("{:.1}M", tokens as f64 / 1_000_000.0),
    }
}

fn word(value: impl Serialize) -> String {
    let value = serde_json::to_value(value).unwrap_or_default();
    value.as_str().unwrap_or_default().to_string()
}

fn line_of(share: &Share) -> String {
    let Tokens {
        new_input,
        cache_read,
        cache_write,
        output,
        ..
    } = share.tokens;
    let missing = if share.usd_misses_some {
        " or more"
    } else {
        ""
    };
    format!(
        "{} tokens (new input {}, cache writes {}, output {}), cache reads {} apart, about ${:.2}{missing} at API prices",
        short(share.total),
        short(new_input),
        short(cache_write),
        short(output),
        short(cache_read),
        share.usd,
    )
}

/// `history {action:"usage", days?, project?}`: for one video when `project` names it, else for all.
pub async fn handle_usage(svc: &AgentService, input: &Value) -> Result<ToolResponse, AgentError> {
    let ask = Ask {
        days: input["days"].as_i64().unwrap_or(7).clamp(1, MAX_DAYS),
        project: input["project"].as_str().map(str::to_string),
        day: None,
    };
    let (days, project) = (ask.days, ask.project.as_deref());
    let now = chrono::Utc::now().timestamp_millis();
    let report = report(svc.usage().ledger(), &ask, now);
    let names: HashMap<String, String> = (svc.store().list_projects().await?.into_iter())
        .map(|project| (project.id, project.name))
        .collect();
    let name = |id: &String| match names.get(id) {
        Some(name) => format!("\"{name}\""),
        None if id.is_empty() => "no video".to_string(),
        None => "a deleted video".to_string(),
    };

    let whose = project.map_or("all videos".to_string(), |id| name(&id.to_string()));
    let mut lines = vec![format!(
        "last {days} day(s), {whose}: {}",
        line_of(&report.all)
    )];
    let used = report.days.iter().filter(|day| day.total > 0);
    let used: Vec<String> = used
        .map(|day| format!("{} {}", day.day, short(day.total)))
        .collect();
    let list = |title: &str, parts: Vec<String>| match parts.is_empty() {
        true => None,
        false => Some(format!("{title}: {}", parts.join(" | "))),
    };
    let part = |name: String, share: &Share| match (share.unknown, share.total) {
        (0, total) => format!("{name} {}", short(total)),
        (gaps, 0) => format!("{name} gave no numbers ({gaps} session(s))"),
        (gaps, total) => format!(
            "{name} {} ({gaps} session(s) gave no numbers)",
            short(total)
        ),
    };
    let apps = report.apps.iter().map(|p| part(word(p.of), &p.share));
    let models = report.models.iter().map(|p| part(p.of.1.clone(), &p.share));
    let work = report.work.iter().map(|p| part(word(p.of), &p.share));
    let videos = report
        .projects
        .iter()
        .take(12)
        .map(|p| part(name(&p.of), &p.share));
    lines.extend(list("days", used));
    lines.extend(list("agents", apps.collect()));
    lines.extend(list("models", models.collect()));
    lines.extend(list("steps", work.collect()));
    if project.is_none() {
        lines.extend(list("videos", videos.collect()));
    }
    for (app, limits) in &report.limits {
        let limits = limits.iter().map(|limit| {
            let left = match limit.used {
                Some(used) => format!("{:.0}% left", (1.0 - used).max(0.0) * 100.0),
                None => "amount left not said".to_string(),
            };
            let hours = limit.minutes / 60;
            let again = chrono::DateTime::from_timestamp_millis(limit.resets_at);
            let again = again.map(|at| at.with_timezone(&chrono::Local));
            let again = again.map(|at| at.format("%Y-%m-%d %H:%M").to_string());
            format!(
                "{hours} h limit {left}, full again {}",
                again.unwrap_or_default()
            )
        });
        lines.extend(list(&format!("plan of {}", word(app)), limits.collect()));
    }
    let data = json!({ "usage": report });
    Ok(ToolResponse::ok(data, lines.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_price_is_exact_or_there_is_none() {
        let used = Tokens {
            new_input: 1_000_000,
            cache_read: 1_000_000,
            cache_write: 2_000_000,
            cache_write_hour: 1_000_000,
            output: 1_000_000,
        };
        let usd = |model| cost(Some(model), &used, false);
        assert_eq!(
            usd("claude-opus-5-6[1m]"),
            Some(4.0 + 0.2 + 5.0 + 8.0 + 20.0)
        );
        assert_eq!(usd("claude-opus-5-6-20261120"), usd("claude-opus-5-6"));
        assert_eq!(usd("claude-opus-5-9"), None);
        assert_eq!(cost(Some("claude-opus-5-5"), &used, true), None);
        // A long prompt: input twice, output one and a half times.
        assert_eq!(usd("gpt-6-luna"), Some((0.1 + 0.01 + 0.25) * 2.0 + 0.75));
        assert_eq!(short(6_812_000), "6.8M");
        assert_eq!(short(999_600), "1.0M");
    }

    #[test]
    fn a_picked_day_filters_the_numbers_and_leaves_the_days_whole() {
        const NOW: i64 = 1_798_580_000_000;
        let row = |days: i64, project: &str, work, output| UsageRow {
            at: NOW - days * DAY_MS,
            app: UsageApp::Codex,
            by: cecil_store::usage::StartedBy::Cecil,
            project: Some(project.into()),
            model: None,
            work,
            tokens: Tokens {
                output,
                ..Tokens::default()
            },
            session: None,
            usd: None,
            unknown: false,
        };
        let rows = [
            row(0, "a", WorkKind::Edits, 5),
            row(0, "a", WorkKind::Ideas, 2),
            row(1, "b", WorkKind::Edits, 9),
        ];
        let ask = Ask {
            days: 7,
            day: Some(day_of(NOW)),
            project: None,
        };
        let report = add_up(&rows, BTreeMap::new(), &ask, NOW);
        assert_eq!((report.all.total, report.days.len()), (7, 7));
        assert_eq!(report.days[5].total, 9);
        let [video] = &report.projects[..] else {
            panic!("only the video of that day");
        };
        let steps: Vec<_> = video.work.iter().map(|p| (p.of, p.share.total)).collect();
        assert_eq!(steps, [(WorkKind::Ideas, 2), (WorkKind::Edits, 5)]);
    }
}
