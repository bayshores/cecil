//! The "Checks" panel of Settings: where the agent stops for the person, what it asks before it
//! does it, and what counts as big.

use cecil_schema::{ALWAYS_ASK_KINDS, AUTO_KINDS, ApprovalMode, ThreeStops};
use gpui::{App, Div, Window, div, prelude::*};

use crate::settings::SettingsEvent;
use crate::settings_panels::{
    group_title, noted_choices, rows, setting_row, side_by_side, stepper, switch, word,
};
use crate::show_first::{STOPS_OFF, STOPS_ON};
use crate::state::AppState;
use crate::theme::{BundledFonts, CecilTheme};

/// The mode cecil is in now, in words.
fn mode_line(mode: ApprovalMode) -> &'static str {
    match mode {
        ApprovalMode::Ask => "Ask is on: cecil asks you before the steps set to Ask me.",
        ApprovalMode::Auto => "Auto is on: cecil goes on by itself where a row says so.",
    }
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

pub(crate) fn stops_panel<F>(
    state: &AppState,
    theme: &CecilTheme,
    fonts: &BundledFonts,
    on_event: &F,
) -> Div
where
    F: Fn(SettingsEvent, &mut Window, &mut App) + Clone + 'static,
{
    let s = &state.settings;
    let auto = state.approval_mode == ApprovalMode::Auto;
    let waits = state.three_stops == ThreeStops::On;
    let mut body = rows();
    for (key, title, enabled, event, secs) in [
        (
            "board",
            "Storyboard",
            s.stop_on_storyboard,
            SettingsEvent::ToggleStopStoryboard,
            s.skip_board_under,
        ),
        (
            "rough",
            "Rough cut",
            s.stop_on_rough_cut,
            SettingsEvent::ToggleStopRoughCut,
            s.skip_rough_under,
        ),
        (
            "color",
            "Color and type",
            s.stop_on_color,
            SettingsEvent::ToggleStopColor,
            s.skip_color_under,
        ),
        (
            "sound",
            "Sound mix",
            s.stop_on_sound,
            SettingsEvent::ToggleStopSound,
            s.skip_sound_under,
        ),
    ] {
        let skip = stepper(
            &format!("skip-{key}"),
            format!("Under {secs} s"),
            SettingsEvent::StepSkipUnder {
                stop: key.to_string(),
                delta: -5,
            },
            SettingsEvent::StepSkipUnder {
                stop: key.to_string(),
                delta: 5,
            },
            theme,
            on_event,
        );
        body = body.child(setting_row(
            title,
            Some(if !enabled {
                "Never stops here.".into()
            } else if matches!(key, "board" | "rough") {
                // Auto does not cover these; the switch over the note box does.
                if waits { STOPS_ON } else { STOPS_OFF }.into()
            } else if auto {
                "Auto goes on here, unless your brief asks for this stop.".into()
            } else {
                "Stops so you can check, except in short videos.".into()
            }),
            side_by_side()
                .child(div().opacity(if enabled { 1.0 } else { 0.4 }).child(skip))
                .child(switch(
                    &format!("stop-sw-{key}"),
                    title,
                    enabled,
                    event,
                    theme,
                    on_event,
                )),
        ));
    }

    // The switch itself is beside the note box; here the mode is only said.
    body = body
        .child(word(mode_line(state.approval_mode)))
        .child(group_title("Ask before", fonts));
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
    ] {
        body = body.child(noted_choices(
            &format!("appr-{key}"),
            title,
            auto_note(state.approval_mode, key, current),
            policy_choices(key),
            |policy| current.eq_ignore_ascii_case(policy),
            |policy| SettingsEvent::SetApprovalPolicy {
                key: key.to_string(),
                policy: policy.to_string(),
            },
            theme,
            on_event,
        ));
    }

    body.child(group_title("Counts as big", fonts))
        .child(setting_row(
            "Renders over",
            None,
            stepper(
                "appr-frames",
                format!("{} frames", s.limit_final_render_frames),
                SettingsEvent::StepFinalRenderFrames(-100),
                SettingsEvent::StepFinalRenderFrames(100),
                theme,
                on_event,
            ),
        ))
        .child(setting_row(
            "Imports over",
            None,
            stepper(
                "appr-mb",
                format!("{} MB", s.limit_import_mb),
                SettingsEvent::StepImportMegabytes(-50),
                SettingsEvent::StepImportMegabytes(50),
                theme,
                on_event,
            ),
        ))
}
