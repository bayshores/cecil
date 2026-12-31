//! The last lines of the chat, right over the message box: what the agent does now with Pause and Stop
//! beside it, and what the person sees next. The panel has one place to look at while an agent works
//! (docs/clear-screens.md). A click on what it does shows what it did so far.

use gpui::{App, Div, FontWeight, Window, div, prelude::*, px};

use crate::cinema::ButtonSize;
use crate::drawer::{DrawerEvent, PanelEvent, agent_can_pause, turn_steps};
use crate::motion::presence_keep_h;
use crate::reach::Reach;
use crate::situation::{Situation, Work, just_saved, situation_of};
use crate::state::{AppState, Asked, LIVE_STEPS_ID, LayerKind, WorkStep};
use crate::theme::CecilTheme;

/// The bar before what goes on, with the room up to its words.
const BAR_ROOM: f32 = 13.0;
/// Between these lines and the message box.
const OVER_BOX: f32 = 12.0;

/// What stands over the message box. Every part eases its room in and out: at rest there is only the
/// box.
/// `show_controls` is false while Pause and Stop stand elsewhere, `width` what the message box has.
pub(crate) fn render_work_head<F>(
    state: &AppState,
    theme: &CecilTheme,
    show_controls: bool,
    width: f32,
    on_event: F,
) -> Div
where
    F: Fn(PanelEvent, &mut Window, &mut App) + Clone + 'static,
{
    if show_controls {
        crate::ui_rules::claim_control(
            crate::ui_rules::ControlRole::AgentActivityStatus,
            "drawer-status-meter",
        );
    }
    let theme = *theme;
    let plan_open = state.open_steps.contains(crate::state::PLAN_STEPS_ID);
    // An open question takes the place of Pause and Stop, and the filming screen has its own.
    let elsewhere = state.asks_in_panel() || film_has_stage(state) || state.steers_shoot();
    let works = show_controls && agent_can_pause(state) && !elsewhere;
    let controls = works.then(|| crate::topbar::AgentControls::of(state));
    let line = status_line(state).filter(|_| show_controls);
    let row = (line.is_some() || controls.is_some()).then_some((line, controls));
    let done = turn_steps(state).iter().filter(|step| step.done).count();
    let did =
        (works && done > 0).then(|| (did_words(done), state.open_steps.contains(LIVE_STEPS_ID)));
    let any = row.is_some();
    let held = state.held;
    let (on_line, on_controls) = (on_event.clone(), on_event.clone());
    let row = presence_keep_h("panel-state-room", row, move |(line, controls), t| {
        let beside = controls.is_some();
        let controls = crate::motion::presence_keep("panel-controls", controls, move |held, t| {
            let buttons =
                crate::topbar::render_agent_controls(held, &theme, move |event, window, cx| {
                    on_controls(PanelEvent::Topbar(event), window, cx);
                });
            crate::motion::ease_size(
                "panel-controls-room",
                crate::motion::SizeAxis::Width,
                t,
                div().pl(px(10.0)).opacity(t).child(buttons),
            )
        })
        .durations(
            crate::motion::MotionSpec::HOVER,
            crate::motion::MotionSpec::LEAVE,
        );
        let words =
            line.map(|line| render_status_line(line, beside, plan_open, did, &theme, on_line));
        // What goes on now has the bar of the things that are done, and its light breathes.
        let bar = beside.then(|| {
            div()
                .w(px(BAR_ROOM))
                .flex_shrink_0()
                .child(now_bar(!held, &theme))
        });
        div()
            .w_full()
            .opacity(t)
            .min_h(px(36.0))
            .flex()
            .flex_row()
            .items_center()
            .children(bar)
            .child(div().flex_1().min_w(px(0.0)).children(words))
            .child(controls)
    });
    // The agent's own words for what it does now, and between two calls what the person sees next.
    let why = works.then(|| running_step(state)).flatten();
    let why = why.and_then(|step| crate::drawer::step_row_copy(step).1);
    let song = state.song.stage.as_ref().filter(|_| works);
    let splits = song.and_then(|song| song.splits.as_ref());
    let why = splits
        .map(|_| "into drums, bass and singing".into())
        .or(why);
    // The agents on the message box say it themselves.
    let crew = crate::timeline::crew::on_message_box(state);
    let crew = Some(crew).filter(|crew| works && !crew.is_empty());
    let next = why.or_else(|| state.next_to_see().filter(|_| works).map(Into::into));
    let next = next.filter(|_| crew.is_none());
    let next = div()
        .pl(px(BAR_ROOM))
        .child(render_words("panel-next-room", next, &theme));
    let asks_mac = state
        .live_steps
        .iter()
        .filter(|step| works && !step.done && !step.places.is_empty())
        .map(|step| crate::drawer::places_words(&step.places, true))
        .next_back();
    let asks_mac = render_words("panel-places-room", asks_mac, &theme);
    div()
        .w_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .child(row)
        .child(asks_mac)
        .child(next)
        .child(render_fix(state, &theme, on_event.clone()))
        .child(crate::motion::presence_h(
            "panel-over-box",
            any && crew.is_none(),
            |_| div().h(px(OVER_BOX)),
        ))
        .child(presence_keep_h(
            "panel-crew-room",
            crew,
            move |workers, t| {
                let on_event = on_event.clone();
                let on_stop = std::rc::Rc::new(move |id, window: &mut Window, cx: &mut App| {
                    on_event(PanelEvent::StopHelper(id), window, cx);
                });
                div()
                    .w_full()
                    .opacity(t)
                    .child(crate::timeline::message_box::BoxRow {
                        workers,
                        width,
                        theme,
                        on_stop,
                    })
            },
        ))
}

/// The bar before what the agent does now: it grows and shrinks slowly while the work goes on.
fn now_bar(works: bool, theme: &CecilTheme) -> Div {
    let light = crate::cinema::ink(theme);
    div()
        .w(px(3.0))
        .h(px(22.0))
        .child(crate::motion::loop_canvas(
            "panel-now",
            works,
            move |bounds, age, still, window| {
                let wave = match age.filter(|_| !still) {
                    Some(age) => 0.5 - 0.5 * (age * std::f32::consts::TAU / 5.0).cos(),
                    None => 1.0,
                };
                let height = bounds.size.height * (0.35 + 0.65 * wave);
                let top = bounds.center().y - height / 2.0;
                let bar = gpui::Bounds::new(
                    gpui::point(bounds.origin.x, top),
                    gpui::size(bounds.size.width, height),
                );
                let light = light.opacity(0.45 + 0.55 * wave);
                window.paint_quad(gpui::fill(bar, light).corner_radii(px(1.5)));
            },
        ))
}

/// A line of words under the title.
fn render_words(id: &'static str, words: Option<String>, theme: &CecilTheme) -> impl IntoElement {
    let ink = crate::cinema::ink(theme);
    presence_keep_h(id, words, move |words, t| {
        div()
            .w_full()
            .pt(px(2.0))
            .opacity(t)
            .text_color(ink)
            .text_size(px(15.0))
            .line_height(px(21.0))
            .child(crate::reach::says(words))
    })
}

/// At rest: what is left to fix.
fn render_fix<F>(state: &AppState, theme: &CecilTheme, on_event: F) -> impl IntoElement
where
    F: Fn(PanelEvent, &mut Window, &mut App) + Clone + 'static,
{
    let theme = *theme;
    presence_keep_h("panel-fix-room", things_to_fix(state), move |left, t| {
        let word = match left {
            1 => "Fix 1 thing".to_string(),
            n => format!("Fix {n} things"),
        };
        div().w_full().pb(px(OVER_BOX)).flex().opacity(t).child(
            crate::cinema::button("panel-fix", word, &theme)
                .size(ButtonSize::Small)
                .spoken("Ask the agent to fix what the check found")
                .on_click(move |_, window, cx| {
                    on_event(PanelEvent::Drawer(DrawerEvent::FixChecks), window, cx);
                }),
        )
    })
}

/// "5 things I did".
pub(crate) fn did_words(done: usize) -> String {
    match done {
        1 => "1 thing I did".to_string(),
        n => format!("{n} things I did"),
    }
}

/// What the agent does now: the step that runs in its own words, else the phase it is in.
pub(crate) fn work_title(state: &AppState) -> String {
    let phase = state.voice.work_phase.trim();
    if let Some(doing) = state
        .song
        .stage
        .as_ref()
        .and_then(|song| song.doing.clone())
    {
        return doing;
    }
    match running_step(state).map(|step| crate::drawer::step_row_copy(step).0) {
        // The plan's step names the work better than one call of it.
        _ if plan_place(state).is_some() && !phase.is_empty() => phase.to_string(),
        Some(title) => title,
        None if !phase.is_empty() => phase.to_string(),
        None => "Working".to_string(),
    }
}

/// The call that runs now.
fn running_step(state: &AppState) -> Option<&WorkStep> {
    state.live_steps.iter().rev().find(|step| !step.done)
}

/// Since when the agent does what the line says: its call runs, or it thinks since the last one.
fn step_since(state: &AppState) -> Option<i64> {
    if let Some(step) = running_step(state) {
        return step.at_ms.or(state.voice.work_started_at_ms);
    }
    let last = state.live_steps.iter().filter_map(|step| step.at_ms).max();
    last.max(state.voice.work_started_at_ms)
}

/// The step the plan is at and how many there are, while it is being carried out.
fn plan_place(state: &AppState) -> Option<(usize, usize)> {
    state
        .plan_progress
        .as_ref()
        .filter(|plan| plan.total > 0 && !plan.awaiting_approval)
        .filter(|plan| agent_can_pause(state) || plan.done < plan.total)
        .map(|plan| ((plan.done + 1).min(plan.total), plan.total))
}

/// What the state line says: the words, and at its right how far it is.
#[derive(Clone, Debug, Default, PartialEq)]
struct StatusLine {
    words: String,
    far: Option<String>,
    /// `far` is the plan's place: a click opens its steps.
    opens_plan: bool,
    /// A second, lighter line of facts.
    facts: Option<String>,
    /// Since when it does this, in Unix milliseconds: the time counts beside the words.
    since: Option<i64>,
    /// The words may take a second line.
    wraps: bool,
}

/// How many things the check found, at rest. A question or a problem says it already, and what is
/// wrong with the video is not on the screen while its storyboard is, or before it has a picture.
fn things_to_fix(state: &AppState) -> Option<usize> {
    let quiet = situation_of(state) == Situation::Ready
        && status_line(state).is_none()
        && !state.shows_storyboard_film()
        && state
            .layers
            .iter()
            .any(|layer| layer.kind != LayerKind::Audio);
    state.open_check_count().filter(|left| *left > 0 && quiet)
}

/// The film being saved has the stage, with its own words and its own "Stop saving".
fn saves_on_stage(state: &AppState) -> bool {
    let render = state.voice.active_render.as_ref();
    render.is_some_and(|render| render.takes_stage) && state.stage_shows_video()
}

/// The film that is being saved, or was just saved, has the stage and its words.
pub(crate) fn film_has_stage(state: &AppState) -> bool {
    saves_on_stage(state) || just_saved(state)
}

/// The state in words, or `None` at rest and while a question or a problem says it.
fn status_line(state: &AppState) -> Option<StatusLine> {
    let place = plan_place(state);
    let plain = |words: &str| StatusLine {
        words: words.to_string(),
        far: place.map(|(step, total)| format!("{step} of {total}")),
        opens_plan: place.is_some(),
        ..StatusLine::default()
    };
    let works = || {
        let mut line = plain(&work_title(state));
        line.wraps = true;
        line.since = step_since(state);
        line
    };
    let next = state.agent_next_words();
    let while_it_saves = "You can keep editing while it saves.".to_string();
    Some(match situation_of(state) {
        Situation::Asks(_) | Situation::Problem => return None,
        Situation::Paused => plain("Paused"),
        // The words under the film say how far it is, and the panel on its way out keeps the
        // words it had.
        Situation::Saving | Situation::Saved if film_has_stage(state) => StatusLine {
            words: while_it_saves,
            wraps: true,
            ..StatusLine::default()
        },
        Situation::Saving | Situation::Saved => {
            let render = state.voice.active_render.as_ref()?;
            StatusLine {
                words: format!("Saving {}", render.format_label),
                far: Some(format!("{}%", render.progress_pct.min(100))),
                facts: Some(while_it_saves),
                ..StatusLine::default()
            }
        }
        Situation::PlanReady => plain("The plan is ready to read"),
        Situation::NeedsSomething => plain("The agent needs something"),
        Situation::Working(Work::Team(team)) => StatusLine {
            words: team_words(state, team),
            wraps: true,
            ..StatusLine::default()
        },
        Situation::Working(_) => works(),
        // Between two steps of an agent the line stays.
        _ if state.just_worked => works(),
        Situation::Empty => plain(next.unwrap_or("Nothing in this video yet")),
        // The draft is on the stage, and the agent works from it.
        Situation::Ready if state.shows_storyboard_film() => plain(next?),
        Situation::Ready => return None,
    })
}

/// Who works: the agent that leads by its app, and how many are with it.
fn team_words(state: &AppState, team: usize) -> String {
    let leader = state.crew.iter().find(|agent| agent.leads);
    match leader.map(|agent| agent.app.as_str()) {
        Some(app) if !app.is_empty() => {
            let app = if app == "Claude Code" { "Claude" } else { app };
            // The other one changes nothing.
            let other = state.crew.iter().find(|agent| agent.helper);
            let name = other.map_or("another agent", |agent| agent.name.as_str());
            match leader.and_then(|agent| agent.asks).filter(|_| team == 2) {
                Some(Asked::Watch) => return format!("{app} asked {name} to watch the video"),
                Some(Asked::Listen) => return format!("{app} asked {name} how the video sounds"),
                None => {}
            }
            match team - 1 {
                1 => format!("{app} and 1 other are editing your video"),
                others => format!("{app} and {others} others are editing your video"),
            }
        }
        _ => format!("{team} agents working"),
    }
}

/// The state in words and how far it is: at the right, or `beside` buttons under the words. The
/// facts stand under the words. With something in `did` a click on the words shows those steps.
fn render_status_line<F>(
    line: StatusLine,
    beside: bool,
    plan_open: bool,
    did: Option<(String, bool)>,
    theme: &CecilTheme,
    on_event: F,
) -> Div
where
    F: Fn(PanelEvent, &mut Window, &mut App) + Clone + 'static,
{
    let on_did = on_event.clone();
    let far = line.far.map(|far| {
        let spoken = format!("Step {far}, show the plan");
        let far = div()
            .id("chat-status-far")
            .relative()
            .flex_shrink_0()
            .child(far);
        if !line.opens_plan {
            return far;
        }
        far.role(gpui::Role::Button)
            .aria_label(spoken)
            .aria_expanded(plan_open)
            .tab_index(0)
            .cursor_pointer()
            .focus_visible(|s| s.underline())
            .child(crate::components::control_wash(6.0, false, theme))
            .on_click(move |_, window, cx| {
                let plan = crate::state::PLAN_STEPS_ID.to_string();
                let event = DrawerEvent::ToggleWorkSteps(plan);
                on_event(PanelEvent::Drawer(event), window, cx);
            })
    });
    let (at_right, under) = if beside { (None, far) } else { (far, None) };
    let facts = line.facts.filter(|_| !beside);
    let words = if line.wraps {
        div()
            .line_clamp(2)
            .child(crate::reach::words("chat-status-words", line.words))
    } else {
        div()
            .line_clamp(2)
            .child(crate::motion::text_swap("chat-status-words", line.words).spoken())
    };
    let words = words.min_w(px(0.0)).id("chat-did").relative();
    let words = match did {
        None => words,
        Some((did, open)) => words
            .debug_selector(|| "chat-did".into())
            .control(gpui::Role::Button, format!("Show {did}"), theme)
            .aria_expanded(open)
            .cursor_pointer()
            .child(crate::components::control_wash(6.0, false, theme))
            .on_click(move |_, window, cx| {
                let steps = DrawerEvent::ToggleWorkSteps(LIVE_STEPS_ID.into());
                on_did(PanelEvent::Drawer(steps), window, cx);
            }),
    };
    div()
        .w_full()
        .flex()
        .flex_col()
        .text_color(crate::cinema::ink(theme))
        .text_size(px(18.0))
        .line_height(px(21.0))
        .font_weight(FontWeight::MEDIUM)
        .child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(
                    div()
                        .min_w(px(0.0))
                        .flex()
                        .flex_row()
                        .items_baseline()
                        .gap(px(8.0))
                        .child(words)
                        .children(
                            line.since
                                .map(|since| counts("chat-status-time", since, 18.0)),
                        ),
                )
                .children(at_right),
        )
        .children(under.map(|far| {
            div()
                .flex()
                .text_size(px(15.0))
                .font_weight(FontWeight::NORMAL)
                .child(far)
        }))
        .children(facts.map(|facts| {
            div()
                .w_full()
                .child(crate::motion::text_swap("chat-status-facts", facts).spoken())
        }))
}

/// "for 37s": how long something goes on, counting, in letters of `size`. Only the digit that changed moves.
pub(crate) fn counts(id: &str, since: i64, size: f32) -> Div {
    let time = format_live_elapsed(Some(since)).unwrap_or_default();
    let length = time.chars().count();
    let word = (length > 0).then(|| div().pr(px(size * 0.25)).child("for"));
    let signs = time.chars().enumerate().map(|(index, sign)| {
        let place = gpui::SharedString::from(format!("{id}-{}", length - index));
        let sign_box = div()
            .flex()
            .justify_center()
            .child(crate::motion::text_swap(place, sign.to_string()));
        match sign {
            '0'..='9' => sign_box.w(px(size * 0.54)),
            ' ' => sign_box.w(px(size * 0.25)),
            _ => sign_box,
        }
    });
    div()
        .flex_shrink_0()
        .flex()
        .flex_row()
        .font_weight(FontWeight::NORMAL)
        .children(word)
        .children(signs)
}

/// Formats elapsed milliseconds since `started_at_ms` ("12s", "1m 08s"); `None` under 2 seconds.
pub(crate) fn format_live_elapsed(started_at_ms: Option<i64>) -> Option<String> {
    let start = started_at_ms?;
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())?;
    let secs = ((now_ms - start).max(0) / 1000) as u64;
    if secs < 2 {
        return None;
    }
    if secs < 60 {
        Some(format!("{secs}s"))
    } else {
        Some(format!("{}m {:02}s", secs / 60, secs % 60))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::situation::Mood;

    /// The light, the big word and the state line say the same thing when two things are true at
    /// once.
    #[test]
    fn the_light_and_the_state_line_agree_on_what_goes_on() {
        use crate::situation::mood_of;
        use crate::state::{ActiveRender, CrewMember, PlanProgress, RenderFailedCard};
        type Case = (&'static str, Mood, Option<&'static str>, fn(&mut AppState));
        fn failed(s: &mut AppState, project: &str) {
            s.status_flash = Some("Render failed: disk full".into());
            s.render_failed = Some(RenderFailedCard::new(project, "disk full"));
        }
        fn two_agents(s: &mut AppState) {
            let agent = |id: &str| CrewMember {
                id: id.into(),
                working: true,
                ..CrewMember::default()
            };
            s.crew = vec![agent("a"), agent("b")];
        }
        let cases: [Case; 5] = [
            (
                "two agents that joined the video",
                Mood::Team,
                Some("2 agents working"),
                two_agents,
            ),
            (
                "a plan to read while they wait for it",
                Mood::Wait,
                Some("The plan is ready to read"),
                |s| {
                    two_agents(s);
                    s.plan_progress = Some(PlanProgress {
                        total: 3,
                        awaiting_approval: true,
                        ..PlanProgress::default()
                    });
                },
            ),
            ("this film did not save", Mood::Stop, None, |s| {
                let id = s.project.id.clone();
                failed(s, &id);
            }),
            ("another film did not save", Mood::Done, None, |s| {
                failed(s, "another");
            }),
            (
                "saved again after that",
                Mood::Save,
                Some("Saving MP4"),
                |s| {
                    let id = s.project.id.clone();
                    failed(s, &id);
                    s.voice.active_render = Some(ActiveRender {
                        format_label: "MP4".into(),
                        ..ActiveRender::default()
                    });
                },
            ),
        ];
        for (name, mood, words, change) in cases {
            let mut state = AppState::demo_populated();
            state.needs_items.clear();
            state.crew.clear();
            state.video = crate::state::OpenVideo {
                playing: false,
                voice: Default::default(),
                live_steps: Vec::new(),
                notes_view: Default::default(),
                plan_progress: None,
                ..state.video
            };
            change(&mut state);
            let line = status_line(&state).map(|line| line.words);
            assert_eq!((mood_of(&state), line.as_deref()), (mood, words), "{name}");
        }
    }

    /// The panel says the same as the stage about an empty video, and what goes on with a draft.
    #[test]
    fn the_panel_says_what_the_agent_does() {
        use crate::state::AgentNext;
        let words = |state: &AppState| status_line(state).map(|line| line.words);
        let mut state = AppState::demo_empty_1s();
        state.scenes.iter_mut().for_each(|scene| scene.empty = true);
        assert_eq!(words(&state).as_deref(), Some("Nothing in this video yet"));
        state.agent_next = Some(AgentNext::StartsOver);
        assert_eq!(
            words(&state).as_deref(),
            Some("The agent is starting over.")
        );
        let mut state = crate::fixtures::fixture("storyboard").expect("the fixture");
        (state.needs_items, state.crew) = (Vec::new(), Vec::new());
        (state.decision, state.stage_mode) = (None, crate::StageMode::Live);
        state.agent_next = Some(AgentNext::ChangesIt);
        assert_eq!(
            words(&state).as_deref(),
            Some("The agent is changing it now.")
        );
    }

    #[test]
    fn a_storyboard_has_no_button_to_fix_the_video() {
        let fixes = |state: &AppState| things_to_fix(state).is_some();
        let mut state = AppState::demo_populated();
        (state.needs_items, state.crew) = (Vec::new(), Vec::new());
        state.voice = Default::default();
        state.live_steps.clear();
        (state.notes_view, state.plan_progress) = Default::default();
        assert!(fixes(&state));
        state.board = crate::fixtures::fixture("storyboard")
            .expect("the fixture")
            .board
            .clone();
        assert!(state.shows_storyboard_film() && !fixes(&state));
    }

    #[test]
    fn the_title_is_the_step_that_runs() {
        let mut state = AppState::demo_populated();
        state.voice.work_phase.clear();
        state.live_steps.clear();
        assert_eq!(work_title(&state), "Working");

        state.voice.work_phase = "  Thinking  ".to_string();
        state.plan_progress = None;
        state.live_steps.clear();
        assert_eq!(work_title(&state), "Thinking");
        state.live_steps.push(WorkStep {
            summary: "Looking for your song".into(),
            ..WorkStep::default()
        });
        assert_eq!(work_title(&state), "Looking for your song");
        state.song.stage = Some(crate::state::song_stage::SongStage {
            doing: Some("Remixing".into()),
            ..Default::default()
        });
        assert_eq!(work_title(&state), "Remixing");
    }

    #[test]
    fn one_that_only_watches_does_not_edit_the_video() {
        let mut state = AppState::demo_agent_asks();
        assert_eq!(
            team_words(&state, 2),
            "Claude asked Gemini Helium to watch the video"
        );
        state.crew[0].asks = None;
        assert!(team_words(&state, 2).ends_with("1 other are editing your video"));
    }
}
