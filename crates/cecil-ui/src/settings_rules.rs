//! The "Checks" panel of Settings: where the agent stops for the person, what it asks before it
//! does it, and what counts as big.

use cecil_schema::{ALWAYS_ASK_KINDS, AUTO_KINDS, ApprovalMode, ThreeStops};
use gpui::{App, Corners, Div, FontWeight, SharedString, Window, div, prelude::*, px};

use crate::cinema::{choice_row, marker_fill, rest_glow};
use crate::mod_pictures::{Shot, cover};
use crate::motion::tween;
use crate::reach::says;
use crate::settings::SettingsEvent;
use crate::settings_panels::{group_title, stepper, wide_stepper, word};
use crate::show_first::STOPS_OFF;
use crate::state::AppState;
use crate::theme::{BundledFonts, CecilTheme};

macro_rules! shot {
    ($name:literal) => {
        Shot::new(
            $name,
            include_bytes!(concat!("../assets/settings/", $name, ".jpg")),
        )
    };
}

/// What Auto mode does with a row, as it is set now. `None` in Ask mode. Every row has its note
/// while Auto is on, so a pick changes the words and never the height.
pub(crate) fn auto_note(mode: ApprovalMode, kind: &str, saved: &str) -> Option<&'static str> {
    if mode == ApprovalMode::Ask {
        return None;
    }
    Some(match saved.to_ascii_lowercase().as_str() {
        "allow" => "Goes on in both modes.",
        "deny" => "Never goes on, also in Auto.",
        _ if AUTO_KINDS.contains(&kind) => "Auto goes on without asking.",
        _ => "Auto still asks you.",
    })
}

/// The answers a row offers. A kind cecil always asks about has no Allow.
pub(crate) fn policy_choices(kind: &str) -> &'static [(&'static str, &'static str)] {
    if ALWAYS_ASK_KINDS.contains(&kind) {
        &[("ask", "Ask me"), ("deny", "Never")]
    } else {
        &[("ask", "Ask me"), ("allow", "Allow"), ("deny", "Never")]
    }
}

static SHOT_IN_COLOR: Shot = shot!("step-color");
static SKETCH: Shot = shot!("step-board");
static ROUGH: Shot = shot!("step-rough");
static SOUND: Shot = shot!("step-sound");

/// Under this width everything stands in one column, and the steps two by two.
const TWO_COLUMNS: f32 = 860.0;

/// A step where cecil can stop and wait for the person.
struct Step {
    key: &'static str,
    title: &'static str,
    picture: &'static Shot,
    on: bool,
    event: SettingsEvent,
    secs: u32,
}

fn steps(state: &AppState) -> [Step; 4] {
    let s = &state.settings;
    [
        Step {
            key: "board",
            title: "Storyboard",
            picture: &SKETCH,
            on: s.stop_on_storyboard,
            event: SettingsEvent::ToggleStopStoryboard,
            secs: s.skip_board_under,
        },
        Step {
            key: "rough",
            title: "Rough cut",
            picture: &ROUGH,
            on: s.stop_on_rough_cut,
            event: SettingsEvent::ToggleStopRoughCut,
            secs: s.skip_rough_under,
        },
        Step {
            key: "color",
            title: "Color and type",
            picture: &SHOT_IN_COLOR,
            on: s.stop_on_color,
            event: SettingsEvent::ToggleStopColor,
            secs: s.skip_color_under,
        },
        Step {
            key: "sound",
            title: "Sound mix",
            picture: &SOUND,
            on: s.stop_on_sound,
            event: SettingsEvent::ToggleStopSound,
            secs: s.skip_sound_under,
        },
    ]
}

/// What another switch changes about the steps, when it does.
fn steps_line(state: &AppState) -> Option<&'static str> {
    let later = state.settings.stop_on_color || state.settings.stop_on_sound;
    match (state.three_stops, state.approval_mode) {
        // Beside the message box; it covers the storyboard and the rough cut.
        (ThreeStops::Off, _) => Some(STOPS_OFF),
        (_, ApprovalMode::Auto) if later => {
            Some("Auto goes on after color and sound, unless your brief asks for the stop.")
        }
        _ => None,
    }
}

pub(crate) fn stops_panel<F>(
    state: &AppState,
    w: f32,
    theme: &CecilTheme,
    fonts: &BundledFonts,
    on_event: &F,
) -> Div
where
    F: Fn(SettingsEvent, &mut Window, &mut App) + Clone + 'static,
{
    let s = &state.settings;
    let wide = w >= TWO_COLUMNS;
    let lead = div()
        .font_family(fonts.display.clone())
        .text_size(px(if wide { 52.0 } else { 34.0 }))
        .line_height(gpui::relative(1.1))
        .font_weight(FontWeight::BOLD)
        .child(says("When cecil stops and waits for you"));
    let tile_w = match wide {
        true => (w - 3.0 * TILE_GAP) / 4.0,
        false => (w - TILE_GAP) / 2.0,
    };
    let tiles = steps(state).map(|step| step_tile(step, tile_w.floor(), theme, on_event));
    let column_w = if wide {
        ((w - COLUMNS_GAP) / 2.0).floor()
    } else {
        w
    };
    let mut rules = div()
        .w_full()
        .flex()
        .flex_wrap()
        .gap_x(px(COLUMNS_GAP))
        .gap_y(px(8.0));
    for (key, title, current) in [
        (
            "final-render",
            "Final render",
            s.approval_final_render.as_str(),
        ),
        (
            "large-import",
            "Large import",
            s.approval_large_import.as_str(),
        ),
        (
            "delete-scene",
            "Delete a scene",
            s.approval_delete_scene.as_str(),
        ),
        (
            "delete-project",
            "Delete a video",
            s.approval_delete_project.as_str(),
        ),
        (
            "overwrite-export",
            "Overwrite an export",
            s.approval_overwrite_export.as_str(),
        ),
        (
            "share-link",
            "Make a share link",
            s.approval_share_link.as_str(),
        ),
        (
            "crew-budget",
            "Extra agents",
            s.approval_crew_budget.as_str(),
        ),
        (
            "film-site",
            "Film a web page",
            s.approval_film_site.as_str(),
        ),
        (
            "film-app",
            "Record your screen",
            s.approval_film_app.as_str(),
        ),
        (
            "film-risky",
            "Press risky buttons",
            s.approval_film_risky.as_str(),
        ),
        (
            "draw-picture",
            "Draw with Codex",
            s.approval_draw_picture.as_str(),
        ),
        (
            "listen",
            "Let another AI listen to the video",
            s.approval_listen.as_str(),
        ),
        (
            "watch",
            "Another AI can watch your video",
            s.approval_watch.as_str(),
        ),
    ] {
        let note = auto_note(state.approval_mode, key, current);
        rules = rules.child(rule_row(
            (key, title, current),
            note,
            column_w,
            theme,
            on_event,
        ));
    }
    let big = [
        (
            "Large render: over",
            "appr-frames",
            format!("{} frames", s.limit_final_render_frames),
            SettingsEvent::StepFinalRenderFrames(-100),
            SettingsEvent::StepFinalRenderFrames(100),
        ),
        (
            "Large import: over",
            "appr-mb",
            format!("{} MB", s.limit_import_mb),
            SettingsEvent::StepImportMegabytes(-50),
            SettingsEvent::StepImportMegabytes(50),
        ),
    ];
    let big = big.map(|(title, key, value, less, more)| {
        let step = stepper(key, value, less, more, theme, on_event);
        row(title, None, column_w, step)
    });
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(lead)
        .children(steps_line(state).map(word))
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .gap(px(TILE_GAP))
                .children(tiles),
        )
        .child(group_title("What cecil is allowed to do", fonts))
        .children(
            // The switch itself is beside the message box; here the mode is only said.
            (state.approval_mode == ApprovalMode::Auto)
                .then(|| word("Auto is on: cecil goes on by itself where a row says so.")),
        )
        .child(rules.children(big))
}

const TILE_GAP: f32 = 12.0;
const COLUMNS_GAP: f32 = 28.0;
const TILE_RADIUS: f32 = 16.0;

/// The shot as it is at this step, and whether cecil waits there. Dimmed where it goes on.
fn step_tile<F>(step: Step, w: f32, theme: &CecilTheme, on_event: &F) -> Div
where
    F: Fn(SettingsEvent, &mut Window, &mut App) + Clone + 'static,
{
    let (picture, on, key) = (step.picture, step.on, step.key);
    let top = Corners {
        top_left: px(TILE_RADIUS),
        top_right: px(TILE_RADIUS),
        ..Corners::default()
    };
    let shot = tween(format!("stop-lit-{key}"), if on { 1.0 } else { 0.35 }, {
        move |t| {
            div()
                .relative()
                .w_full()
                .h(px((w * 0.56).round()))
                .opacity(t)
                .child(cover(picture, top))
        }
    });
    let (event, on_pick) = (step.event, on_event.clone());
    let waits = choice_row(
        SharedString::from(format!("stop-sw-{key}")),
        step.title,
        ["Goes on", "Waits"],
        usize::from(on),
        theme,
    )
    .slim()
    .on_pick(move |_, window, cx| on_pick(event.clone(), window, cx));
    let nudge = |delta| SettingsEvent::StepSkipUnder {
        stop: key.to_string(),
        delta,
    };
    let which = match step.secs {
        0 => "All videos".to_string(),
        secs => format!("Videos over {secs} s"),
    };
    let which = wide_stepper(
        &format!("skip-{key}"),
        (which, w - 24.0 - 76.0),
        nudge(-5),
        nudge(5),
        theme,
        on_event,
    );
    let fill = if on {
        marker_fill(rest_glow(theme), theme)
    } else {
        theme.boxes.shade
    };
    div()
        .w(px(w))
        .flex()
        .flex_col()
        .rounded(px(TILE_RADIUS))
        .bg(fill)
        .child(shot)
        .child(
            div()
                .p(px(12.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .px(px(4.0))
                        .text_size(px(22.0))
                        .font_weight(FontWeight::BOLD)
                        .whitespace_nowrap()
                        .child(says(step.title)),
                )
                .child(waits)
                .child(which.w_full().opacity(if on { 1.0 } else { 0.4 })),
        )
}

/// A name on the left and its control on the right, `w` wide.
fn row(title: &'static str, note: Option<&'static str>, w: f32, control: impl IntoElement) -> Div {
    div()
        .w(px(w))
        .min_h(px(40.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .flex_col()
                .child(div().text_size(px(18.0)).child(says(title)))
                .children(note.map(|note| div().text_size(px(15.0)).child(says(note)))),
        )
        .child(div().flex_shrink_0().child(control))
}

/// What cecil does before one kind of step: ask, go on, or never do it.
fn rule_row<F>(
    (key, title, current): (&'static str, &'static str, &str),
    note: Option<&'static str>,
    w: f32,
    theme: &CecilTheme,
    on_event: &F,
) -> Div
where
    F: Fn(SettingsEvent, &mut Window, &mut App) + Clone + 'static,
{
    let options = policy_choices(key);
    let picked = options
        .iter()
        .position(|(value, _)| current.eq_ignore_ascii_case(value))
        .unwrap_or(usize::MAX);
    let on_pick = on_event.clone();
    let answers = choice_row(
        SharedString::from(format!("appr-{key}")),
        title,
        options.iter().map(|(_, label)| *label),
        picked,
        theme,
    )
    .slim()
    .on_pick(move |i, window, cx| {
        let event = SettingsEvent::SetApprovalPolicy {
            key: key.to_string(),
            policy: options[i].0.to_string(),
        };
        on_pick(event, window, cx);
    });
    row(title, note, w, div().w(px(258.0)).child(answers))
}
