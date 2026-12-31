//! What the agent did, in the chat: a row for each edit where it was made in time, and the last
//! things it did while it goes on. A click on an edit opens what it saved and the frames the agent
//! looked at.

use std::cell::RefCell;

use gpui::{App, Div, FontWeight, ScrollHandle, SharedString, Window, div, prelude::*, px};

use crate::cinema::{ButtonSize, button, ink};
use crate::components::{OpticalMaterial, badge_chip, optical_surface_backdrop};
use crate::drawer::{DrawerEvent, turn_steps};
use crate::reach::Reach;
use crate::state::{
    ActivityTurn, AppState, ChatMessage, EditState, InspectedFrame, ToolCallItem, WorkStep,
    format_short_time,
};
use crate::theme::{BundledFonts, CecilTheme, Geometry};
use crate::turn_review::history_turns;

/// So many of the edits between two messages stand in sight; the ones before them are a click away.
const IN_SIGHT: usize = 3;
/// How high a row is.
const ROW_H: f32 = 32.0;
/// So many of the last things the agent did stand over what it does now.
const LAST_DONE: usize = 3;

thread_local! {
    /// The edit the chat scrolled to last.
    static SCROLLED_TO: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// A piece of the chat: a message, or the edits made before the next one.
pub(crate) enum ChatPart<'a> {
    Said(&'a ChatMessage),
    Edits(Vec<&'a ActivityTurn>),
}

/// The chat in the order of time. While the person searches the edits only those that match stand
/// in it.
pub(crate) fn chat_parts(state: &AppState) -> Vec<ChatPart<'_>> {
    let mut turns: Vec<&ActivityTurn> = history_turns(state).collect();
    turns.reverse();
    if !state.activity_filter.is_empty() {
        turns.retain(|turn| turn_matches_filter(turn, &state.activity_filter));
        return Vec::from_iter((!turns.is_empty()).then_some(ChatPart::Edits(turns)));
    }
    let about_frames_only = state.chat_about_frames_only;
    let said: Vec<&ChatMessage> = (state.chat_messages.iter())
        .filter(|msg| !about_frames_only || msg.is_about_frame)
        .collect();
    // The edits before the first message, then those after each one.
    let mut after: Vec<Vec<&ActivityTurn>> = vec![Vec::new(); said.len() + 1];
    if about_frames_only {
        turns.clear();
    }
    for turn in turns {
        let place = match turn.at_ms {
            Some(at) => said
                .iter()
                .rposition(|msg| msg.at_ms.is_some_and(|sent| sent <= at))
                .map_or(0, |index| index + 1),
            None => said.len(),
        };
        after[place].push(turn);
    }
    let mut edits = after.into_iter();
    let first = edits.next().filter(|first| !first.is_empty());
    let mut parts = Vec::from_iter(first.map(ChatPart::Edits));
    for (msg, edits) in said.into_iter().zip(edits) {
        parts.push(ChatPart::Said(msg));
        if !edits.is_empty() {
            parts.push(ChatPart::Edits(edits));
        }
    }
    parts
}

/// How many times the agent changed the video.
pub(crate) fn edit_count(state: &AppState) -> usize {
    state.activity_turns.iter().filter(|t| t.edited()).count()
}

/// Opens the edit `find` takes, the newest first, and leaves the filters. `false` when there is none.
pub(crate) fn open_turn(state: &mut AppState, find: impl Fn(&ActivityTurn) -> bool) -> bool {
    let newest = (state.activity_turns.iter()).find(|turn| find(turn));
    let Some(id) = newest.map(|turn| turn.id.clone()) else {
        return false;
    };
    close_edits(state);
    state.chat_about_frames_only = false;
    state.reviewed_turn = Some(id);
    crate::turn_review::refresh_marks(state);
    true
}

/// Folds the open edit and ends the search in the edits.
pub(crate) fn close_edits(state: &mut AppState) {
    state.reviewed_turn = None;
    state.activity_filter.clear();
}

/// The person looks at an edit, or for one.
pub(crate) fn looks_at_edits(state: &AppState) -> bool {
    state.reviewed_turn.is_some() || !state.activity_filter.is_empty()
}

/// Scrolls to the open edit, once: `at` is its place among the pieces of the chat.
pub(crate) fn scroll_to_open(state: &AppState, scroll: &ScrollHandle, at: Option<usize>) {
    SCROLLED_TO.with_borrow_mut(|last| {
        if *last == state.reviewed_turn {
            return;
        }
        last.clone_from(&state.reviewed_turn);
        if let Some(at) = at {
            crate::drawer::stop_following();
            scroll.scroll_to_item(at);
        }
    });
}

/// The bar before a thing that is done.
fn done_bar(theme: &CecilTheme, strength: f32) -> Div {
    div()
        .flex_shrink_0()
        .w(px(3.0))
        .h(px(18.0))
        .rounded(px(999.0))
        .bg(ink(theme).opacity(strength))
}

/// "**Edited** the title comes in earlier": what was done, and in the agent's own words.
fn row_words(title: SharedString, words: SharedString, whole: bool) -> Div {
    div()
        .flex_1()
        .min_w(px(0.0))
        .flex()
        .flex_row()
        .items_baseline()
        .gap(px(8.0))
        .text_size(px(15.0))
        .line_height(px(20.0))
        .child(
            div()
                .flex_shrink_0()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .map(|d| if whole { d } else { d.truncate() })
                .child(words),
        )
}

/// The edits between two messages: the newest in sight, the others behind one click.
pub(crate) fn render_edits<F>(
    state: &AppState,
    turns: &[&ActivityTurn],
    theme: &CecilTheme,
    fonts: &BundledFonts,
    on_event: &F,
) -> Div
where
    F: Fn(DrawerEvent, &mut Window, &mut App) + Clone + 'static,
{
    let open = state.reviewed_turn.as_deref();
    // A question over the message box takes the room: one change stands there as one row.
    let asked = state.chat_messages.is_empty() && state.asks_over_message_box();
    let most = if asked { 1 } else { IN_SIGHT };
    let key = format!("edits-{}", turns[0].id);
    let searches = !state.activity_filter.is_empty();
    let hides = turns.len().saturating_sub(most);
    let all = searches
        || (state.open_steps.contains(&key) && !asked)
        || turns[..hides].iter().any(|turn| open == Some(&turn.id));
    let mut list = div().w_full().py(px(8.0)).flex().flex_col();
    if hides > 0 && !all && !asked {
        let (toggle, on_more) = (DrawerEvent::ToggleWorkSteps(key), on_event.clone());
        let words = match hides {
            1 => "Show 1 more edit".to_string(),
            more => format!("Show {more} more edits"),
        };
        list = list.child(
            div().flex().py(px(4.0)).child(
                button(
                    SharedString::from(format!("edits-more-{}", turns[0].id)),
                    words,
                    theme,
                )
                .size(ButtonSize::Small)
                .on_click(move |_, window, cx| on_more(toggle.clone(), window, cx)),
            ),
        );
    }
    let shown = if all { turns } else { &turns[hides..] };
    for turn in shown {
        list = list.child(
            crate::motion::entrance(
                SharedString::from(format!("activity-turn-{}", turn.id)),
                render_edit(
                    turn,
                    open == Some(turn.id.as_str()) && !asked,
                    state,
                    theme,
                    fonts,
                    on_event.clone(),
                ),
            )
            .duration(crate::motion::MotionSpec::ITEM_ENTER)
            .rise(crate::motion::MotionSpec::ITEM_RISE_PX),
        );
    }
    list
}

fn render_edit<F>(
    turn: &ActivityTurn,
    open: bool,
    state: &AppState,
    theme: &CecilTheme,
    fonts: &BundledFonts,
    on_event: F,
) -> Div
where
    F: Fn(DrawerEvent, &mut Window, &mut App) + Clone + 'static,
{
    let (title, strength) = match turn.state {
        EditState::Undone => ("Undone", 0.3),
        EditState::Looked => ("Looked", 0.3),
        EditState::Made if turn.by_person => ("You changed", 0.9),
        EditState::Made => ("Edited", 0.9),
    };
    let review = DrawerEvent::ReviewTurn(turn.id.clone());
    let on_review = on_event.clone();
    let what = div()
        .id(SharedString::from(format!("turn-review-{}", turn.id)))
        .control(
            gpui::Role::Button,
            format!("{title}: {}", turn.summary),
            theme,
        )
        .aria_expanded(open)
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(ROW_H))
        .py(px(4.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .cursor_pointer()
        .child(crate::components::control_wash(6.0, false, theme))
        .on_click(move |_, window, cx| on_review(review.clone(), window, cx))
        .child(done_bar(theme, strength))
        .child(row_words(title.into(), turn.summary.clone().into(), open));
    let mut head = div()
        .w_full()
        .min_h(px(ROW_H))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .text_color(ink(theme))
        .child(what);
    // The newest is one click to undo; an older one is opened first.
    if turn.can_undo || (open && turn.can_revert) {
        let event = match turn.can_undo {
            true => DrawerEvent::UndoTurn,
            false => DrawerEvent::RevertTurn(turn.id.clone()),
        };
        let on_undo = on_event.clone();
        head = head.child(
            crate::motion::entrance(
                SharedString::from(format!("turn-undo-in-{}", turn.id)),
                div().flex_shrink_0().child(
                    button(
                        SharedString::from(format!("turn-undo-{}", turn.id)),
                        "Undo",
                        theme,
                    )
                    .size(ButtonSize::Small)
                    .spoken(format!("Undo {}", turn.summary))
                    .on_click(move |_, window, cx| on_undo(event.clone(), window, cx)),
                ),
            )
            .duration(crate::motion::MotionSpec::ITEM_ENTER),
        );
    }
    let more = open.then(|| render_inside(turn, state, theme, fonts, on_event));
    div()
        .debug_selector(|| format!("turn-{}", turn.id))
        .w_full()
        .flex()
        .flex_col()
        .child(head)
        // It opens and closes by height, so what stands under it slides instead of jumping.
        .child(crate::motion::presence_h(
            SharedString::from(format!("turn-open-{}", turn.id)),
            open,
            move |t| div().w_full().opacity(t).children(more),
        ))
}

/// What one edit saved, and the frames the agent looked at.
fn render_inside<F>(
    turn: &ActivityTurn,
    state: &AppState,
    theme: &CecilTheme,
    fonts: &BundledFonts,
    on_event: F,
) -> Div
where
    F: Fn(DrawerEvent, &mut Window, &mut App) + Clone + 'static,
{
    let raw_calls = state.activity_raw_calls;
    let mut opened = div().w_full().flex().flex_col();
    for call in &turn.calls {
        opened = opened.child(render_tool_call(
            call,
            raw_calls,
            state.show_crew_bar(),
            false,
            theme,
            fonts,
            on_event.clone(),
        ));
    }
    if !turn.looked.is_empty() {
        opened = opened.child(render_inspected_frames(
            &turn.looked,
            theme,
            fonts,
            on_event.clone(),
        ));
    }
    if !turn.calls.is_empty() {
        opened = opened.child(
            div()
                .w_full()
                .px(px(12.0))
                .pt(px(2.0))
                .pb(px(8.0))
                .flex()
                .child(
                    button(
                        "activity-raw-toggle",
                        if raw_calls { "Hide details" } else { "Details" },
                        theme,
                    )
                    .size(ButtonSize::Small)
                    .on_click(move |_, window, cx| {
                        on_event(DrawerEvent::ToggleRawCalls, window, cx)
                    }),
                ),
        );
    }
    opened
}

/// What a call did, once it is done.
fn did(summary: &str) -> &str {
    match summary {
        "Reading the video" => "Read the video",
        "Editing" => "Edited",
        "Checking the video" => "Checked the video",
        "Looking at frames" => "Looked at frames",
        "Checking the sound" => "Checked the sound",
        "Listening to the video" => "Listened to the video",
        "Watching the video" => "Watched the video",
        "Rendering" => "Rendered",
        "Setting up the project" => "Set up the project",
        "Filming" => "Filmed",
        "Drawing" => "Drew",
        "Searching library" => "Searched the library",
        "Inspecting layers" => "Looked at layers",
        "Checking history" => "Checked the history",
        "Checking the chat" => "Checked the chat",
        "Writing the plan" => "Wrote the plan",
        "Writing down your video request" => "Wrote down your request",
        "Waiting for you" => "Waited for you",
        "Asking you something" => "Asked you",
        "Showing you its work" => "Showed you its work",
        "Showing you ideas" => "Showed you ideas",
        "Writing down your answer" => "Wrote down your answer",
        "Replying to your comments" => "Replied to you",
        "Watching its own video" => "Watched the video",
        "Running a command" => "Ran a command",
        "Reading a file" => "Read a file",
        "Writing a file" => "Wrote a file",
        "Searching files" => "Searched files",
        "Searching the web" => "Searched the web",
        "Loading tools" => "Loaded tools",
        "A helper is on it" => "A helper took this one",
        other => other,
    }
}

/// The last things the agent did in this turn since its newest edit, oldest first: that edit has
/// its own row over them.
fn last_done(state: &AppState) -> Vec<WorkStep> {
    let edited = (state.activity_turns.iter().filter(|turn| turn.edited()))
        .filter_map(|turn| turn.at_ms)
        .max();
    let mut done: Vec<WorkStep> = turn_steps(state)
        .into_iter()
        .filter(|step| step.done && !step.failed)
        .filter(|step| !matches!(step.summary.as_str(), "Editing" | "Loading tools"))
        .filter(|step| step.at_ms >= edited)
        .collect();
    done.drain(..done.len().saturating_sub(LAST_DONE));
    done
}

/// While the agent goes on: the last things it did, each coming in as it gets done.
pub(crate) fn render_last_done(state: &AppState, theme: &CecilTheme) -> Div {
    let steps = last_done(state);
    let rows = steps.into_iter().map(|step| {
        let (_, words) = crate::drawer::step_row_copy(&step);
        let words = words.unwrap_or_else(|| step.result.clone());
        let row = div()
            .w_full()
            .min_h(px(ROW_H))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .text_color(ink(theme))
            .child(done_bar(theme, 0.45))
            .child(row_words(
                did(&step.summary).to_string().into(),
                words.into(),
                false,
            ));
        let id = format!("did-{}-{}", step.at_ms.unwrap_or(0), step.summary);
        crate::motion::tween(SharedString::from(id), 1.0, move |t| {
            crate::motion::ease_size("room", crate::motion::SizeAxis::Height, t, row.opacity(t))
        })
        .from(0.0)
        .duration(crate::motion::MotionSpec::TEXT_SWAP)
    });
    div()
        .debug_selector(|| "last-done".into())
        .w_full()
        .flex()
        .flex_col()
        .children(rows)
}

/// Whether a turn matches the Activity log's filter: every word, in its summary or a call.
pub fn turn_matches_filter(turn: &ActivityTurn, filter: &str) -> bool {
    let words: Vec<String> = filter.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return true;
    }
    let mut text = turn.summary.to_lowercase();
    for call in &turn.calls {
        text.push(' ');
        text.push_str(&call.summary.to_lowercase());
        text.push(' ');
        text.push_str(&call.tool_name.to_lowercase());
        text.push(' ');
        text.push_str(&call.detail.to_lowercase());
    }
    words.iter().all(|word| text.contains(word.as_str()))
}

#[allow(clippy::too_many_arguments)]
fn render_tool_call<F>(
    call: &ToolCallItem,
    raw_calls: bool,
    multi_agent: bool,
    show_call_undo: bool,
    theme: &CecilTheme,
    fonts: &BundledFonts,
    on_event: F,
) -> Div
where
    F: Fn(DrawerEvent, &mut Window, &mut App) + Clone + 'static,
{
    let dot_color = if multi_agent {
        theme.agent_color(call.agent_index)
    } else {
        theme.fg2
    };

    let mut content = div()
        .flex_1()
        .min_w(px(0.0))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .text_size(px(Geometry::TEXT_CONTROL_COMPACT))
                .text_color(theme.fg0)
                .child(call.summary.clone()),
        );

    if raw_calls {
        // Turning on details fades each call's tool and timing in.
        content = content.child(
            crate::motion::entrance(
                SharedString::from(format!("call-detail-{}", call.id)),
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(Geometry::GAP))
                    .child(badge_chip(call.tool_name.clone(), theme, fonts))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .font_family(fonts.display.clone())
                            .text_size(px(12.0))
                            .text_color(theme.fg1)
                            .child(call.detail.clone()),
                    ),
            )
            .duration(crate::motion::MotionSpec::ITEM_ENTER)
            .rise(crate::motion::MotionSpec::ITEM_RISE_PX),
        );
    }

    // How long a call took is shown with "Details" only.
    let mut trailing = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(Geometry::GAP))
        .flex_shrink_0()
        .child({
            // The timing eases its room in and out with "Details".
            let (display, ink, label) = (
                fonts.display.clone(),
                theme.fg2,
                call.duration_label.clone(),
            );
            crate::motion::presence_w(
                SharedString::from(format!("call-duration-{}", call.id)),
                raw_calls,
                move |t| {
                    div()
                        .font_family(display)
                        .text_size(px(12.0))
                        .text_color(ink)
                        .opacity(t)
                        .child(label)
                },
            )
        });

    if call.can_see {
        let on_see = on_event.clone();
        let call_id = call.id.clone();
        trailing = trailing.child(
            button(
                SharedString::from(format!("call-see-{}", call.id)),
                "View",
                theme,
            )
            .size(ButtonSize::Small)
            .on_click(move |_, window, cx| {
                on_see(DrawerEvent::SeeCall(call_id.clone()), window, cx);
            }),
        );
    }

    if show_call_undo && call.can_undo {
        let on_undo = on_event.clone();
        trailing = trailing.child(
            button(
                SharedString::from(format!("call-undo-{}", call.id)),
                "Undo",
                theme,
            )
            .size(ButtonSize::Small)
            .on_click(move |_, window, cx| on_undo(DrawerEvent::UndoTurn, window, cx)),
        );
    }

    let top_row = div()
        .w_full()
        .min_h(px(Geometry::ACTIVITY_ROW_MIN_H))
        .px(px(12.0))
        .py(px(6.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .w(px(3.0))
                .h(px(16.0))
                .rounded(px(999.0))
                .flex_shrink_0()
                .bg(dot_color),
        )
        .child(content)
        .child(trailing);

    let mut wrapper = div().w_full().flex().flex_col().child(top_row);

    if !call.inspected_frames.is_empty() {
        wrapper = wrapper.child(render_inspected_frames(
            &call.inspected_frames,
            theme,
            fonts,
            on_event,
        ));
    }

    wrapper
}

fn render_inspected_frames<F>(
    frames: &[InspectedFrame],
    theme: &CecilTheme,
    fonts: &BundledFonts,
    on_event: F,
) -> Div
where
    F: Fn(DrawerEvent, &mut Window, &mut App) + Clone + 'static,
{
    let mut strip = div()
        .w_full()
        .px(px(12.0))
        .pb(px(10.0))
        .flex()
        .flex_row()
        .gap(px(8.0));
    let tile_mat = OpticalMaterial::LiquidGlass {
        sheet: false,
        over_stage: false,
    };

    for (idx, frame) in frames.iter().enumerate() {
        let secs = frame.time_secs;
        let on_seek = on_event.clone();
        let scene_id = frame.scene_id.clone();
        let event = move || {
            if scene_id.is_empty() {
                DrawerEvent::SeekToTime(secs)
            } else {
                DrawerEvent::SeeLooked {
                    scene_id: scene_id.clone(),
                    time_secs: secs,
                }
            }
        };
        strip = strip.child(
            div()
                .id(SharedString::from(format!(
                    "inspected-frame-{}-{idx}",
                    frame.scene_id
                )))
                .role(gpui::Role::Button)
                .aria_label(format!(
                    "Show {} at {}",
                    frame.label,
                    format_short_time(frame.time_secs)
                ))
                .flex_1()
                .min_w(px(0.0))
                .p(px(9.0))
                .rounded(px(12.0))
                .relative()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .cursor_pointer()
                .on_click(move |_, window, cx| on_seek(event(), window, cx))
                .child(optical_surface_backdrop(tile_mat, 12.0, theme))
                .child(crate::components::control_wash(12.0, false, theme))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(Geometry::GAP))
                        .child(
                            div()
                                .text_size(px(Geometry::TEXT_CONTROL_COMPACT))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg0)
                                .child(frame.label.clone()),
                        )
                        .child(badge_chip(format_short_time(frame.time_secs), theme, fonts)),
                )
                .child(
                    div()
                        .text_size(px(Geometry::TEXT_CONTROL_COMPACT))
                        .text_color(theme.fg1)
                        .child(frame.note.clone()),
                ),
        );
    }

    strip
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(id: &str, at: i64) -> ActivityTurn {
        ActivityTurn {
            id: id.into(),
            after_rev: 2,
            at_ms: Some(at),
            ..ActivityTurn::default()
        }
    }

    fn order(state: &AppState) -> Vec<String> {
        let ids = |part| match part {
            ChatPart::Said(msg) => vec![msg.id.clone()],
            ChatPart::Edits(turns) => turns.iter().map(|turn| turn.id.clone()).collect(),
        };
        chat_parts(state).into_iter().flat_map(ids).collect()
    }

    #[test]
    fn an_edit_stands_in_the_chat_where_it_was_made() {
        let mut state = AppState::demo_populated();
        for (index, msg) in state.chat_messages.iter_mut().enumerate() {
            msg.at_ms = Some(100 * (index as i64 + 1));
        }
        // Newest first, as the live sync brings them.
        state.activity_turns = vec![turn("T4", 350), turn("T3", 220), turn("T1", 50)];
        assert_eq!(order(&state), ["T1", "m-1", "m-2", "T3", "m-3", "T4"]);

        // One that only looked at the video is no edit, until the person opens it.
        let mut looked = turn("T5", 400);
        looked.after_rev = 0;
        looked.looked = vec![InspectedFrame {
            label: "Intro".into(),
            time_secs: 1.0,
            note: String::new(),
            scene_id: String::new(),
        }];
        state.activity_turns.insert(0, looked);
        assert!(edit_count(&state) == 3 && !order(&state).contains(&"T5".to_string()));
        assert!(open_turn(&mut state, |turn| !turn.looked.is_empty()));
        assert_eq!(order(&state).last().map(String::as_str), Some("T5"));

        // Only the frame notes, and only the edits that match.
        close_edits(&mut state);
        state.chat_about_frames_only = true;
        assert_eq!(order(&state), ["m-3"]);
        state.activity_turns[1].summary = "The title comes in earlier".into();
        state.activity_filter = "title earlier".into();
        assert_eq!(order(&state), ["T4"]);
        state.activity_turns.clear();
        assert!(!open_turn(&mut state, |_| true));
    }

    #[test]
    fn the_last_things_done_stand_over_what_goes_on() {
        let mut state = AppState::demo_agent_working(false);
        let step = |summary: &str, at: i64, done: bool| WorkStep {
            summary: summary.into(),
            done,
            at_ms: Some(at),
            ..WorkStep::default()
        };
        state.chat_messages.truncate(1);
        state.live_steps = vec![
            step("Reading a file", 1, true),
            step("Drawing", 2, true),
            step("Editing", 3, true),
            step("Looking at frames", 4, true),
            step("Checking the video", 5, true),
            step("Drawing", 6, false),
        ];
        let shown: Vec<String> = (last_done(&state).iter())
            .map(|step| did(&step.summary).to_string())
            .collect();
        assert_eq!(shown, ["Drew", "Looked at frames", "Checked the video"]);
        state.activity_turns = vec![turn("T1", 4)];
        assert_eq!(
            last_done(&state).len(),
            2,
            "what came before the edit is over it"
        );
    }
}
