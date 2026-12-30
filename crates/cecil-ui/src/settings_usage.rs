//! The Usage page of Settings: how many tokens the agents used, by day, agent and video, and what
//! is left of their plans. `/usage` in a video opens it for that video.
//!
//! Three levels of loudness: one very large number, then the days, agents and videos, then rows.

use std::collections::BTreeSet;
use std::sync::Arc;

use cecil_agent::usage_report::{Ask, Day, Part, Share, UsageReport, Video, short};
use cecil_store::usage::{PlanLimit, UsageApp, WorkKind};
use chrono::{DateTime, Local, NaiveDate, TimeZone};
use gpui::{
    AnyElement, App, Div, FontWeight, Hsla, Role, SharedString, Window, div, prelude::*, px,
};

use crate::cinema::{self, ButtonSize, ink};
use crate::mascots;
use crate::overlays::PaletteCommand;
use crate::reach::{Reach, says};
use crate::settings::SettingsEvent;
use crate::state::AppState;
use crate::theme::{BundledFonts, CecilTheme, hex};

/// `/usage`.
pub(crate) const COMMAND: PaletteCommand = PaletteCommand {
    id: "usage",
    words: "usage",
    hint: "How many tokens your AI agents used",
    keys: None,
};

/// The page as the person left it, and the numbers on it.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageView {
    pub ask: Ask,
    /// Show the models of this agent.
    pub app: Option<UsageApp>,
    /// Opened from a video, where Escape goes back to.
    pub from_video: bool,
    pub shown: Option<Arc<UsageReport>>,
    /// The last seven days of all videos, for the button on the Settings page.
    pub week: Option<Arc<UsageReport>>,
}

impl Default for UsageView {
    fn default() -> Self {
        Self {
            ask: week(),
            app: None,
            from_video: false,
            shown: None,
            week: None,
        }
    }
}

/// What the button on the Settings page needs.
pub(crate) fn week() -> Ask {
    Ask {
        days: PERIODS[0].0,
        ..Ask::default()
    }
}

/// A click on the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UsageEvent {
    Open,
    /// Back to all videos, to Settings or to the video.
    Close,
    Days(i64),
    /// This day only; the same day again shows all days.
    Day(String),
    /// The models of this agent, or the kinds of tokens again.
    App(UsageApp),
    Video(String),
}

const PERIODS: [(i64, &str); 3] = [(7, "7 days"), (30, "30 days"), (90, "90 days")];
/// Under this width everything stands in one column.
const ONE_COLUMN: f32 = 980.0;
const LEFT_W: f32 = 360.0;
const COLUMNS_GAP: f32 = 48.0;
const PAGE_MAX_W: f32 = 1100.0;
/// The amount over a bar and the day under it.
const DAY_WORDS_H: f32 = 30.0;
const AMOUNT_H: f32 = 46.0;
const VIDEO_H: f32 = 212.0;
/// Most videos in the row.
const VIDEOS_MAX: usize = 12;

const CLAUDE: u32 = 0xd77757;
const CODEX: u32 = 0x5f82d6;
const AGY: u32 = 0x4f9f86;

fn color_of(app: UsageApp, theme: &CecilTheme) -> Hsla {
    match app {
        UsageApp::ClaudeCode => hex(CLAUDE),
        UsageApp::Codex => hex(CODEX),
        UsageApp::Agy => hex(AGY),
        UsageApp::Other => theme.fg_mid,
    }
}

fn name_of(app: UsageApp) -> &'static str {
    match app {
        UsageApp::ClaudeCode => "Claude Code",
        UsageApp::Codex => "Codex",
        UsageApp::Agy => "Antigravity",
        UsageApp::Other => "Another agent",
    }
}

fn step_name(work: WorkKind) -> &'static str {
    match work {
        WorkKind::Ideas => "Ideas",
        WorkKind::Storyboard => "Storyboard",
        WorkKind::Drawing => "Drawing",
        WorkKind::Edits => "Edits",
        WorkKind::Checking => "Checking",
        WorkKind::Export => "Export",
    }
}

/// `Mon 28` in a week, `Dec 28` in a longer time, from `2026-12-28`.
fn short_day(day: &str, days: usize) -> String {
    let words = if days > 7 { "%b %-d" } else { "%a %-d" };
    let date = NaiveDate::parse_from_str(day, "%Y-%m-%d");
    date.map_or_else(|_| day.to_string(), |date| date.format(words).to_string())
}

/// `on Monday` in a week, `on December 28` in a longer time.
fn long_day(day: &str, days: usize, last: bool) -> String {
    let words = if days > 7 { "on %B %-d" } else { "on %A" };
    let date = NaiveDate::parse_from_str(day, "%Y-%m-%d");
    match date {
        _ if last => "today".to_string(),
        Ok(date) => date.format(words).to_string(),
        Err(_) => format!("on {day}"),
    }
}

/// When a limit is full again, in the fewest words that are clear at `now`.
fn full_again(resets_at: i64, now: DateTime<Local>) -> String {
    let Some(at) = Local.timestamp_millis_opt(resets_at).single() else {
        return String::new();
    };
    let days = at.date_naive().signed_duration_since(now.date_naive());
    match days.num_days() {
        ..=0 => at.format("full again %-I:%M %p"),
        1 => at.format("full again tomorrow"),
        2..=6 => at.format("full again %A"),
        _ => at.format("full again %B %-d"),
    }
    .to_string()
}

fn limit_name(minutes: u64) -> String {
    match minutes {
        10_080 => "This week".to_string(),
        ..1_440 => format!("{} hours", minutes / 60),
        _ => format!("{} days", minutes / 1_440),
    }
}

/// `Haiku 5.5` from `claude-haiku-5-5-20261001`, `GPT 6 Luna` from `gpt-6-luna`.
fn model_words(id: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    let mut after_number = false;
    for part in id.trim_start_matches("claude-").split('-') {
        let number = part.starts_with(|c: char| c.is_ascii_digit());
        match words.last_mut() {
            // The day it came out.
            _ if number && part.len() >= 6 => continue,
            Some(last) if number && after_number => *last = format!("{last}.{part}"),
            _ if part == "gpt" => words.push("GPT".into()),
            _ => {
                let mut letters = part.chars();
                let first = letters.next().map(|c| c.to_ascii_uppercase());
                words.push(first.into_iter().chain(letters).collect());
            }
        }
        after_number = number;
    }
    words.join(" ")
}

/// `about $94 at API prices`; no dollars when nothing has a known price.
fn price_words(share: &Share) -> Option<String> {
    let usd = match share.usd {
        0.0 => return None,
        ..0.01 if !share.usd_misses_some => return Some("less than $0.01 at API prices".into()),
        ..10.0 => format!("${:.2}", share.usd),
        ..1000.0 => format!("${:.0}", share.usd),
        _ => {
            let whole = share.usd.round() as u64;
            format!("${},{:03}", whole / 1000, whole % 1000)
        }
    };
    let about = if share.usd_misses_some {
        "at least"
    } else {
        "about"
    };
    Some(format!("{about} {usd} at API prices"))
}

/// Whether there is anything to count or to run out of.
fn has_numbers(report: &UsageReport) -> bool {
    report.days.iter().any(|day| day.total > 0) || !report.limits.is_empty()
}

type Act = std::rc::Rc<dyn Fn(UsageEvent, &mut Window, &mut App)>;

/// What every part of the page needs.
struct Page<'a> {
    state: &'a AppState,
    theme: &'a CecilTheme,
    fonts: &'a BundledFonts,
    act: Act,
}

fn row() -> Div {
    div().flex().flex_row().items_center().justify_between()
}

/// A flat bar, `part` of its track filled.
fn meter(part: f32, color: Hsla, theme: &CecilTheme) -> Div {
    div()
        .w_full()
        .h(px(10.0))
        .rounded(px(3.0))
        .bg(theme.boxes.soft)
        .child(
            div()
                .h_full()
                .w(gpui::relative(part.clamp(0.0, 1.0)))
                .rounded(px(3.0))
                .bg(color),
        )
}

/// The page, `w` by `h` under the strip of buttons.
pub(crate) fn usage_page<F>(
    state: &AppState,
    theme: &CecilTheme,
    fonts: &BundledFonts,
    (w, h): (f32, f32),
    on_event: &F,
) -> AnyElement
where
    F: Fn(SettingsEvent, &mut Window, &mut App) + Clone + 'static,
{
    let on_event = on_event.clone();
    let page = Page {
        state,
        theme,
        fonts,
        act: std::rc::Rc::new(move |event, window, cx| {
            on_event(SettingsEvent::Usage(event), window, cx);
        }),
    };
    let pad = if w < 720.0 { 20.0 } else { 40.0 };
    let page_w = (w - 2.0 * pad).clamp(0.0, PAGE_MAX_W);
    let one = w < ONE_COLUMN;
    let body = match &state.usage.shown {
        Some(report) if has_numbers(report) => page.numbers(report, page_w, h - 72.0 - 36.0, one),
        Some(_) => page.empty(),
        // The first numbers are here in a moment.
        None => div(),
    };
    div()
        .id("usage-scroll")
        .size_full()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .items_center()
        .child(
            div()
                .w(px(page_w))
                .flex()
                .flex_col()
                .pb(px(36.0))
                .child(page.head(one))
                .child(body),
        )
        .into_any_element()
}

impl Page<'_> {
    fn title(&self) -> String {
        match &self.state.usage.ask.project {
            Some(id) => format!("Usage: {}", self.video_name(id)),
            None => "Usage".to_string(),
        }
    }

    fn video_name(&self, id: &str) -> String {
        let videos = self.state.projects.iter().chain([&self.state.project]);
        let video = videos.into_iter().find(|video| video.id == id);
        match video {
            Some(video) => video.title.clone(),
            None if id.is_empty() => "No video".to_string(),
            None => "Deleted video".to_string(),
        }
    }

    fn head(&self, one: bool) -> Div {
        let ask = &self.state.usage.ask;
        let picked = PERIODS.iter().position(|(days, _)| *days == ask.days);
        let (on_days, on_back) = (self.act.clone(), self.act.clone());
        let period = cinema::choice_row(
            "usage-period",
            "Period",
            PERIODS.map(|(_, words)| words),
            picked.unwrap_or(0),
            self.theme,
        )
        .compact()
        .on_pick(move |i, window, cx| on_days(UsageEvent::Days(PERIODS[i].0), window, cx));
        let back = match ask.project {
            Some(_) => "All videos",
            None => "Settings",
        };
        let back = cinema::button("usage-back", back, self.theme)
            .size(ButtonSize::Medium)
            .on_click(move |_, window, cx| on_back(UsageEvent::Close, window, cx));
        let title = div()
            .flex_1()
            .min_w_0()
            .font_family(self.fonts.display.clone())
            .text_size(px(if one { 30.0 } else { 44.0 }))
            .line_height(gpui::relative(1.2))
            .font_weight(FontWeight::BOLD)
            .whitespace_nowrap()
            .overflow_hidden()
            .text_ellipsis()
            .child(says(self.title()));
        // Opened from a video, the way back is "Back to video" at the top.
        let own_way_back = !self.state.usage.from_video;
        row()
            .h(px(72.0))
            .gap(px(12.0))
            .child(title)
            .child(div().w(px(if one { 216.0 } else { 270.0 })).child(period))
            .when(own_way_back, |el| el.child(back))
    }

    fn empty(&self) -> Div {
        div()
            .pt(px(120.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .font_family(self.fonts.display.clone())
                    .text_size(px(34.0))
                    .font_weight(FontWeight::BOLD)
                    .child(says("Nothing yet")),
            )
            .child(div().text_size(px(18.0)).child(says(EMPTY)))
    }

    fn numbers(&self, report: &UsageReport, w: f32, h: f32, one: bool) -> Div {
        let right_w = if one { w } else { w - LEFT_W - COLUMNS_GAP };
        let videos = match &self.state.usage.ask.project {
            Some(_) => self.steps(report),
            None => self.videos(report, right_w),
        };
        let chart_h = if one {
            260.0
        } else {
            (h - VIDEO_H - 80.0).max(260.0)
        };
        let left = self.left(report, one);
        let right = div()
            .flex()
            .flex_col()
            .w(px(right_w))
            .gap(px(28.0))
            .child(self.days(&report.days, right_w, chart_h))
            .child(videos);
        match one {
            true => div()
                .flex()
                .flex_col()
                .gap(px(32.0))
                .child(left)
                .child(right),
            false => div()
                .flex()
                .flex_row()
                .gap(px(COLUMNS_GAP))
                .min_h(px(h))
                .child(left.w(px(LEFT_W)))
                .child(right),
        }
    }

    // -- Left: the number, the agents, the kinds -------------------------------------------------

    fn left(&self, report: &UsageReport, one: bool) -> Div {
        let last = report.days.last().map(|day| day.day.as_str());
        let when = self.state.usage.ask.day.as_deref();
        let when = when.map(|day| long_day(day, report.days.len(), last == Some(day)));
        let words = [Some("tokens".to_string()), when].into_iter().flatten();
        let words = words.collect::<Vec<_>>().join(" ");
        let words = match price_words(&report.all) {
            Some(price) => format!("{words}, {price}"),
            None => words,
        };
        let total = short(report.all.total);
        let size = if total.len() > 5 { 104.0 } else { 124.0 };
        // An agent whose plan is known stays in the list on a day it was not used.
        let known = report.limits.keys().copied();
        let known = known.filter(|_| self.state.usage.ask.project.is_none());
        let apps: BTreeSet<UsageApp> = report.apps.iter().map(|p| p.of).chain(known).collect();
        let agents = apps.into_iter().map(|app| self.agent(report, app));
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .child(
                div()
                    .font_family(self.fonts.display.clone())
                    .text_size(px(size))
                    .line_height(gpui::relative(1.0))
                    .font_weight(FontWeight::BOLD)
                    .whitespace_nowrap()
                    // Its first figure stands on the edge of the words under it.
                    .ml(px(-5.0))
                    .child(says(total)),
            )
            .child(
                div()
                    .text_size(px(18.0))
                    .line_height(gpui::relative(1.3))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(says(words)),
            )
            .child(
                div()
                    .mt(px(18.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .children(agents),
            )
            .child(
                self.rows(report)
                    .when_else(one, |el| el.mt(px(16.0)), |el| el.mt_auto()),
            )
    }

    /// One agent: its tokens, and right under them what is left of its plan.
    fn agent(&self, report: &UsageReport, app: UsageApp) -> AnyElement {
        let share = report.apps.iter().find(|part| part.of == app);
        let share = share.map(|part| part.share.clone()).unwrap_or_default();
        let all = self.state.usage.ask.project.is_none();
        let limits = report.limits.get(&app).filter(|_| all);
        let limits: &[PlanLimit] = limits.map_or(&[], Vec::as_slice);
        let picked = self.state.usage.app == Some(app);
        let act = self.act.clone();
        let theme = self.theme;
        let silent = share.unknown > 0 && share.total == 0;
        let head = row()
            .h(px(44.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(14.0))
                    .child(mascots::still(app, theme))
                    .child(
                        div()
                            .text_size(px(22.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name_of(app)),
                    ),
            )
            .when(!silent, |el| {
                el.child(
                    div()
                        .font_family(self.fonts.display.clone())
                        .text_size(px(32.0))
                        .font_weight(FontWeight::BOLD)
                        .child(short(share.total)),
                )
            });
        let spoken = format!("{}: {} tokens", name_of(app), short(share.total));
        div()
            .id(SharedString::from(format!("usage-agent-{}", name_of(app))))
            .control(Role::Button, spoken, theme)
            .aria_selected(picked)
            .cursor_pointer()
            .mx(px(-12.0))
            .px(px(12.0))
            .pt(px(4.0))
            .pb(px(10.0))
            .rounded(px(14.0))
            .when(picked, |el| el.bg(theme.boxes.soft))
            .hover(|s| s.bg(theme.boxes.veil))
            .on_click(move |_, window, cx| act(UsageEvent::App(app), window, cx))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(head)
            .children(limits.iter().map(|limit| self.limit(limit, app, report.at)))
            .when(share.unknown > 0, |el| {
                el.child(div().text_size(px(16.0)).child(NO_NUMBERS))
            })
            .into_any_element()
    }

    fn limit(&self, limit: &PlanLimit, app: UsageApp, at: i64) -> Div {
        let now = Local.timestamp_millis_opt(at).single().unwrap_or_default();
        let again = full_again(limit.resets_at, now);
        let left = limit.used.map(|used| (1.0 - used).clamp(0.0, 1.0) as f32);
        let words = match left {
            Some(left) => format!("{:.0}% left, {again}", left * 100.0),
            None => again,
        };
        div()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(
                row()
                    .text_size(px(16.0))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(limit_name(limit.minutes)),
                    )
                    .child(words),
            )
            .children(left.map(|left| meter(left, color_of(app, self.theme), self.theme)))
    }

    /// The four kinds of tokens, or the models of the picked agent.
    fn rows(&self, report: &UsageReport) -> Div {
        let tokens = &report.all.tokens;
        let rows: Vec<(String, String)> = match self.state.usage.app {
            Some(app) => {
                let of_app = report.models.iter().filter(|part| part.of.0 == app);
                let model = |part: &Part<(UsageApp, String)>| {
                    (model_words(&part.of.1), short(part.share.total))
                };
                of_app.take(4).map(model).collect()
            }
            None => vec![
                ("Cache writes".into(), short(tokens.cache_write)),
                ("Output".into(), short(tokens.output)),
                ("New input".into(), short(tokens.new_input)),
                (
                    "Cache reads, counted apart".into(),
                    short(tokens.cache_read),
                ),
            ],
        };
        let rows = rows.into_iter().map(|(name, amount)| {
            row()
                .h(px(32.0))
                .text_size(px(17.0))
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(name),
                )
                .child(div().font_weight(FontWeight::BOLD).child(amount))
        });
        div()
            .pt(px(16.0))
            .min_h(px(144.0))
            .flex()
            .flex_col()
            .children(rows)
    }

    // -- Right: the days -------------------------------------------------------------------------

    fn days(&self, days: &[Day], w: f32, h: f32) -> Div {
        let most = days.iter().map(|day| day.total).max().unwrap_or(0).max(1);
        // The room between the agents' bars of a day.
        let room = h - DAY_WORDS_H - AMOUNT_H - 6.0;
        let gap = match days.len() {
            0..=7 => 10.0,
            8..=30 => 4.0,
            _ => 2.0,
        };
        let day_w = (w - gap * (days.len() as f32 - 1.0)) / days.len().max(1) as f32;
        let wide = day_w >= 60.0;
        // Under narrow bars only some days have room for their name.
        let every = (64.0 / (day_w + gap)).ceil().max(1.0) as usize;
        let last = days.len().saturating_sub(1);
        let picked = self.state.usage.ask.day.as_deref();
        let columns = days.iter().enumerate().map(|(i, day)| {
            let today = i == last;
            let loud = picked == Some(day.day.as_str()) || (picked.is_none() && today);
            let named = wide || (last - i).is_multiple_of(every);
            let amount = day.total > 0 && (wide || loud || day.total == most);
            let faded = picked.is_some_and(|picked| picked != day.day);
            let parts = day.apps.iter().filter(|(_, tokens)| **tokens > 0);
            let parts: Vec<_> = parts.collect();
            let bars = parts.iter().rev().map(|(app, tokens)| {
                let part = **tokens as f32 / most as f32;
                div()
                    .w_full()
                    .h(px((part * room).max(5.0)))
                    .rounded(px(if wide { 4.0 } else { 2.0 }))
                    .bg(color_of(**app, self.theme))
            });
            let act = self.act.clone();
            let date = day.day.clone();
            let words = if today {
                "Today".to_string()
            } else {
                short_day(&day.day, days.len())
            };
            let spoken = format!(
                "{}: {} tokens",
                short_day(&day.day, days.len()),
                short(day.total)
            );
            div()
                .id(SharedString::from(format!("usage-day-{}", day.day)))
                .w(px(day_w))
                .h_full()
                .flex()
                .flex_col()
                .justify_end()
                .rounded(px(6.0))
                .when(day.total > 0, |el| {
                    el.control(Role::Button, spoken, self.theme)
                        .cursor_pointer()
                        .hover(|s| s.bg(self.theme.boxes.veil))
                        .on_click(move |_, window, cx| {
                            act(UsageEvent::Day(date.clone()), window, cx);
                        })
                })
                .when(amount, |el| {
                    el.child(
                        div()
                            .h(px(AMOUNT_H))
                            .flex()
                            .items_end()
                            .pb(px(if loud { 0.0 } else { 4.0 }))
                            // Over a narrow bar at the right edge the words reach to the left.
                            .when(!wide, |el| el.justify_end())
                            .font_family(self.fonts.display.clone())
                            .text_size(px(if loud { 34.0 } else { 20.0 }))
                            .line_height(gpui::relative(1.2))
                            .font_weight(FontWeight::BOLD)
                            .whitespace_nowrap()
                            .child(short(day.total)),
                    )
                })
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .opacity(if faded { 0.35 } else { 1.0 })
                        .children(bars),
                )
                .child(
                    div()
                        .h(px(DAY_WORDS_H))
                        .flex()
                        .items_center()
                        .when(!wide, |el| el.justify_end())
                        .text_size(px(16.0))
                        .when(loud, |el| el.font_weight(FontWeight::BOLD))
                        .whitespace_nowrap()
                        .when(named, |el| el.child(words)),
                )
        });
        div()
            .w_full()
            .h(px(h))
            .flex()
            .flex_row()
            .gap(px(gap))
            .children(columns)
    }

    // -- Right: the videos, or the steps of one ---------------------------------------------------

    fn heading(&self, words: &'static str) -> Div {
        div()
            .text_size(px(22.0))
            .font_weight(FontWeight::BOLD)
            .child(says(words))
    }

    fn videos(&self, report: &UsageReport, w: f32) -> Div {
        let videos = report.projects.iter().filter(|video| video.share.total > 0);
        let videos: Vec<&Video> = videos.take(VIDEOS_MAX).collect();
        if videos.is_empty() {
            return div();
        }
        let first_w = (w * 0.5).clamp(280.0_f32.min(w), 400.0);
        let rest_w = ((w - first_w - 24.0) / 2.0).clamp(130.0, 200.0);
        let tiles = videos.into_iter().enumerate().map(|(i, video)| {
            let tile_w = if i == 0 { first_w } else { rest_w };
            self.video(video, tile_w, i == 0)
        });
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(self.heading("Videos"))
            .child(
                div()
                    .id("usage-videos")
                    .w_full()
                    .overflow_x_scroll()
                    .flex()
                    .flex_row()
                    .gap(px(12.0))
                    .children(tiles),
            )
    }

    fn video(&self, video: &Video, w: f32, first: bool) -> AnyElement {
        let name = self.video_name(&video.of);
        let known = self.state.projects.iter().find(|one| one.id == video.of);
        let picture = known.and_then(crate::projects::poster_on_screen);
        let total = short(video.share.total);
        let spoken = format!("{name}: {total} tokens");
        let act = self.act.clone();
        let id = video.of.clone();
        let white = hex(0xffffff);
        let number = |size: f32| {
            div()
                .font_family(self.fonts.display.clone())
                .text_size(px(size))
                .line_height(gpui::relative(1.15))
                .font_weight(FontWeight::BOLD)
                .child(total.clone())
        };
        let title = div()
            .min_w_0()
            .text_size(px(if first { 20.0 } else { 17.0 }))
            .font_weight(FontWeight::SEMIBOLD)
            .whitespace_nowrap()
            .overflow_hidden()
            .text_ellipsis()
            .child(name);
        let words = match first {
            true => div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(row().gap(px(12.0)).child(title).child(number(38.0)))
                .child(strip(&video.work, white))
                .child(strip_names(&video.work, w - 32.0)),
            false => div().flex().flex_col().child(number(32.0)).child(title),
        };
        div()
            .id(SharedString::from(format!("usage-video-{}", video.of)))
            .control(Role::Button, spoken, self.theme)
            .cursor_pointer()
            .on_click(move |_, window, cx| act(UsageEvent::Video(id.clone()), window, cx))
            .relative()
            .flex_shrink_0()
            .w(px(w))
            .h(px(VIDEO_H))
            .rounded(px(14.0))
            .overflow_hidden()
            .bg(hex(0x1a222b))
            .text_color(white)
            .children(picture.map(|picture| {
                div()
                    .absolute()
                    .inset_0()
                    .child(crate::home_shelf::paint_picture(picture, 14.0))
            }))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(14.0))
                    .bg(gpui::linear_gradient(
                        180.0,
                        gpui::linear_color_stop(hex(0x04070b).opacity(0.0), 0.25),
                        gpui::linear_color_stop(hex(0x04070b).opacity(0.86), 0.85),
                    )),
            )
            .child(
                div()
                    .absolute()
                    .left(px(16.0))
                    .right(px(16.0))
                    .bottom(px(14.0))
                    .child(words),
            )
            .into_any_element()
    }

    /// What the tokens of one video went into, in the order it was made.
    fn steps(&self, report: &UsageReport) -> Div {
        let most = report.work.iter().map(|part| part.share.total).max();
        let most = most.unwrap_or(1).max(1) as f32;
        let steps = report.work.iter().map(|part| {
            let total = part.share.total;
            div()
                .flex()
                .flex_row()
                .items_center()
                .h(px(34.0))
                .text_size(px(17.0))
                .child(div().w(px(110.0)).flex_shrink_0().child(step_name(part.of)))
                .child(
                    div().flex_1().child(
                        div()
                            .h(px(18.0))
                            .min_w(px(5.0))
                            .w(gpui::relative(total as f32 / most))
                            .rounded(px(4.0))
                            .bg(ink(self.theme)),
                    ),
                )
                .child(
                    row()
                        .w(px(90.0))
                        .flex_shrink_0()
                        .justify_end()
                        .font_family(self.fonts.display.clone())
                        .text_size(px(22.0))
                        .font_weight(FontWeight::BOLD)
                        .child(short(total)),
                )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(self.heading("Steps"))
            .children(steps)
    }
}

const EMPTY: &str = "Numbers appear once an agent works on a video.";
const NO_NUMBERS: &str = "We couldn't count all of its tokens.";

/// How strong each step of a strip is: neighbors must differ.
fn step_strength(work: WorkKind) -> f32 {
    match work {
        WorkKind::Ideas => 0.94,
        WorkKind::Storyboard => 0.5,
        WorkKind::Drawing => 0.8,
        WorkKind::Edits => 0.62,
        WorkKind::Checking => 0.4,
        WorkKind::Export => 0.75,
    }
}

/// The steps side by side, each as wide as its part of the tokens.
fn strip(work: &[Part<WorkKind>], color: Hsla) -> Div {
    let parts = work.iter().filter(|part| part.share.total > 0);
    let parts = parts.map(|part| {
        div()
            .h_full()
            .min_w(px(4.0))
            .flex_basis(px(0.0))
            .flex_grow(part.share.total as f32)
            .rounded(px(2.0))
            .bg(color.opacity(step_strength(part.of)))
    });
    div()
        .w_full()
        .h(px(12.0))
        .flex()
        .flex_row()
        .gap(px(2.0))
        .children(parts)
}

/// Which steps are named under a strip `w` wide, and where: the largest first, then what fits
/// beside it.
fn named_steps(work: &[Part<WorkKind>], w: f32) -> Vec<(f32, String)> {
    let all: u64 = work.iter().map(|part| part.share.total).sum();
    let mut at = 0.0;
    let mut steps: Vec<(u64, f32, String)> = Vec::new();
    for part in work {
        let total = part.share.total;
        steps.push((
            total,
            at,
            format!("{} {}", step_name(part.of), short(total)),
        ));
        at += total as f32 / all.max(1) as f32 * w;
    }
    steps.sort_by_key(|(total, ..)| std::cmp::Reverse(*total));
    let mut named: Vec<(f32, String)> = Vec::new();
    // Letters of this size are at most 8 px wide.
    let width = |words: &str| words.len() as f32 * 8.0;
    for (_, at, words) in steps {
        // A name at the right edge ends there.
        let at = at.min(w - width(&words)).max(0.0);
        let end = at + width(&words);
        let mut others = named.iter();
        if others.all(|(other, words)| end <= *other || at >= other + width(words)) {
            named.push((at, words));
        }
    }
    named
}

fn strip_names(work: &[Part<WorkKind>], w: f32) -> Div {
    let names = named_steps(work, w).into_iter().map(|(at, words)| {
        div()
            .absolute()
            .left(px(at))
            .font_weight(FontWeight::SEMIBOLD)
            .whitespace_nowrap()
            .child(words)
    });
    let line = div().relative().w_full().h(px(20.0));
    line.text_size(px(15.0)).children(names)
}

/// The way in, beside the title of the Settings page: this week's tokens and its days.
pub(crate) fn usage_button<F>(state: &AppState, theme: &CecilTheme, on_event: &F) -> AnyElement
where
    F: Fn(SettingsEvent, &mut Window, &mut App) + Clone + 'static,
{
    let week = state.usage.week.as_deref();
    let week = week.filter(|week| week.all.total > 0);
    let words = match week {
        Some(week) => format!("Usage, {} tokens this week", short(week.all.total)),
        None => "Usage".to_string(),
    };
    let open = on_event.clone();
    let color = ink(theme);
    let bars = week.map(|week| {
        let most = week
            .days
            .iter()
            .map(|day| day.total)
            .max()
            .unwrap_or(1)
            .max(1);
        let bars = week.days.iter().map(move |day| {
            let part = day.total as f32 / most as f32;
            div()
                .w(px(6.0))
                .h(px((part * 22.0).max(3.0)))
                .rounded(px(1.5))
                .bg(color)
        });
        div()
            .h(px(22.0))
            .flex()
            .flex_row()
            .items_end()
            .gap(px(3.0))
            .children(bars.collect::<Vec<_>>())
    });
    cinema::button("settings-usage", words, theme)
        .when_some(bars, |button, bars| button.mark(bars))
        .on_click(move |_, window, cx| open(SettingsEvent::Usage(UsageEvent::Open), window, cx))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_says_when_it_is_full_again() {
        let now = Local.with_ymd_and_hms(2026, 12, 29, 14, 0, 0).unwrap();
        let after = |hours: i64| full_again(now.timestamp_millis() + hours * 3_600_000, now);
        assert_eq!(after(4), "full again 6:00 PM");
        assert_eq!(after(24), "full again tomorrow");
        assert_eq!(after(72), "full again Friday");
        assert_eq!(after(240), "full again January 8");
        assert_eq!(
            (limit_name(300), limit_name(10_080)),
            ("5 hours".into(), "This week".into())
        );
    }

    #[test]
    fn the_largest_step_always_has_its_name() {
        let part = |of, total| Part {
            of,
            share: Share {
                total,
                ..Share::default()
            },
        };
        let work = [
            part(WorkKind::Ideas, 30),
            part(WorkKind::Storyboard, 5),
            part(WorkKind::Drawing, 10),
            part(WorkKind::Edits, 55),
        ];
        let names = |w| -> Vec<String> {
            let named = named_steps(&work, w).into_iter();
            named.map(|(_, words)| words).collect()
        };
        assert_eq!(names(360.0), ["Edits 55", "Ideas 30"]);
        assert_eq!(names(100.0), ["Edits 55"]);
    }

    #[test]
    fn an_agent_without_numbers_makes_no_page_of_zeros() {
        use cecil_store::usage::{StartedBy, Tokens, UsageRow};
        const NOW: i64 = 1_798_580_000_000;
        let row = |output| UsageRow {
            at: NOW,
            app: UsageApp::Agy,
            by: StartedBy::Terminal,
            project: None,
            model: None,
            work: WorkKind::Checking,
            tokens: Tokens {
                output,
                ..Tokens::default()
            },
            session: None,
            usd: None,
            unknown: output == 0,
        };
        let made = |rows: &[UsageRow]| {
            cecil_agent::usage_report::add_up(rows, Default::default(), &week(), NOW)
        };
        assert!(!has_numbers(&made(&[row(0)])));
        assert!(has_numbers(&made(&[row(0), row(4)])));
    }

    #[test]
    fn a_model_reads_like_its_name() {
        assert_eq!(model_words("claude-haiku-5-5-20261001"), "Haiku 5.5");
        assert_eq!(model_words("gpt-6-luna"), "GPT 6 Luna");
    }

    #[test]
    fn dollars_are_said_only_when_the_price_is_known() {
        let share = |usd, usd_misses_some| Share {
            usd,
            usd_misses_some,
            ..Share::default()
        };
        assert_eq!(price_words(&share(0.0, true)), None);
        let words = price_words(&share(0.004, false));
        assert_eq!(words.as_deref(), Some("less than $0.01 at API prices"));
        let words = price_words(&share(94.4, false));
        assert_eq!(words.as_deref(), Some("about $94 at API prices"));
        let words = price_words(&share(1002.3, false));
        assert_eq!(words.as_deref(), Some("about $1,002 at API prices"));
        let words = price_words(&share(1.5, true));
        assert_eq!(words.as_deref(), Some("at least $1.50 at API prices"));
    }
}
