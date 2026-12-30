//! The Storage panel of Settings: what cecil can make again and may be cleared, as one large number
//! and one bar, then each part with its limit.

use gpui::{App, Div, FontWeight, Hsla, Window, div, prelude::*, px};

use crate::cinema::ButtonSize;
use crate::motion::{MotionSpec, text_swap, tween};
use crate::reach::says;
use crate::settings::{SettingsEvent, copy_path_words, note_path_copied};
use crate::settings_panels::{button, rows, setting_row, side_by_side, switch, wide_stepper};
use crate::settings_tiles::round_size;
use crate::state::AppState;
use crate::theme::{BundledFonts, CecilTheme, hex};

/// Under this width the parts stand under each other.
const SIDE_BY_SIDE: f32 = 860.0;

/// One kind of file cecil can make again.
struct Part {
    /// The engine's word for it.
    kind: &'static str,
    name: &'static str,
    used: u64,
    limit_mb: u32,
    step_mb: i32,
    color: Hsla,
}

/// `30 GB` or `0.5 GB` from megabytes.
fn limit_words(mb: u32) -> String {
    let tenths = (f64::from(mb) / 100.0).round() / 10.0;
    format!("Keep up to {tenths} GB")
}

fn parts(state: &AppState, theme: &CecilTheme) -> [Part; 3] {
    let s = &state.settings;
    let colors = match theme.mode.is_dark() {
        true => [0xe6edf5, 0x7f95ab, 0x465665],
        false => [0x22303d, 0x7f95ab, 0xb4c2cf],
    };
    let part = |i: usize, kind, name, used, limit_mb, step_mb| Part {
        kind,
        name,
        used,
        limit_mb,
        step_mb,
        color: hex(colors[i]),
    };
    let renders = (s.render_cache_used_bytes, s.render_cache_mb);
    let previews = (s.preview_cache_used_bytes, s.preview_cache_mb);
    let frames = (s.frame_cache_used_bytes, s.frame_cache_mb);
    [
        part(0, "renders", "Old drafts", renders.0, renders.1, 500),
        part(1, "preview", "Previews", previews.0, previews.1, 500),
        part(2, "frames", "Pictures", frames.0, frames.1, 100),
    ]
}

pub(crate) fn storage_panel<F>(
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
    let parts = parts(state, theme);
    let total: u64 = parts.iter().map(|part| part.used).sum();
    let wide = w >= SIDE_BY_SIDE;
    let words = div()
        .flex()
        .flex_col()
        .child(
            div()
                .font_family(fonts.display.clone())
                .text_size(px(if wide { 124.0 } else { 88.0 }))
                .line_height(gpui::relative(1.0))
                .font_weight(FontWeight::BOLD)
                .whitespace_nowrap()
                .ml(px(-5.0))
                .child(text_swap("storage-total", round_size(total)).spoken()),
        )
        .child(
            div()
                .text_size(px(20.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(says("cecil can make all of this again. Your videos stay.")),
        );
    let clear_all = button(
        "cache-clear-all",
        "Clear all",
        SettingsEvent::ClearCache("all".into()),
        theme,
        on_event,
    )
    .size(ButtonSize::Large)
    .width(150.0)
    .disabled(total == 0);
    let on_copy = on_event.clone();
    let copy = button(
        "storage-copy-path",
        copy_path_words(),
        SettingsEvent::CopyStoragePath,
        theme,
        on_event,
    )
    .width(110.0)
    .on_click(move |_, window, cx| {
        note_path_copied(window, cx);
        on_copy(SettingsEvent::CopyStoragePath, window, cx);
    });
    let reveal = button(
        "storage-reveal",
        "Show in Finder",
        SettingsEvent::OpenStorageFolder,
        theme,
        on_event,
    );
    let kept = format!(
        "Takes up {}. The Clear button never deletes finished videos.",
        round_size(s.kept_videos_bytes)
    );
    let columns = parts.iter().map(|part| {
        let column = part_column(part, s.preview_cache_enabled, theme, on_event);
        match wide {
            true => column.flex_1(),
            false => column.w_full(),
        }
    });
    div()
        .w_full()
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_end()
                .justify_between()
                .gap(px(16.0))
                .child(words)
                .child(clear_all),
        )
        .child(bar(&parts, w, theme))
        .child(
            div()
                .mt(px(20.0))
                .mb(px(18.0))
                .w_full()
                .flex()
                .when(!wide, |el| el.flex_col())
                .gap(px(20.0))
                .children(columns),
        )
        .child(
            rows()
                .children(
                    (s.kept_videos_bytes > 0)
                        .then(|| setting_row("Finished videos", Some(kept.into()), div())),
                )
                .child(setting_row(
                    "cecil's folder",
                    Some(s.storage_path.clone().into()),
                    side_by_side().child(copy).child(reveal),
                )),
        )
}

/// The parts side by side, each as wide as its share.
fn bar(parts: &[Part], w: f32, theme: &CecilTheme) -> Div {
    const GAP: f32 = 5.0;
    let total: u64 = parts.iter().map(|part| part.used).sum();
    let shown = parts.iter().filter(|part| part.used > 0).count();
    let room = w - GAP * shown.saturating_sub(1) as f32;
    let row = div()
        .mt(px(18.0))
        .h(px(76.0))
        .w_full()
        .flex()
        .gap(px(GAP))
        .overflow_hidden()
        .rounded(px(10.0));
    if total == 0 {
        return row.bg(theme.boxes.shade);
    }
    row.children(parts.iter().filter(|part| part.used > 0).map(|part| {
        let share = part.used as f32 / total as f32 * room;
        let color = part.color;
        tween(part.kind, share.max(8.0), move |w| {
            div().h_full().w(px(w)).rounded(px(8.0)).bg(color)
        })
        .duration(MotionSpec::STATE_TONE)
    }))
}

fn part_column<F>(part: &Part, previews_on: bool, theme: &CecilTheme, on_event: &F) -> Div
where
    F: Fn(SettingsEvent, &mut Window, &mut App) + Clone + 'static,
{
    let kind = part.kind;
    let step = |delta| SettingsEvent::StepCacheLimitMb {
        kind: kind.to_string(),
        delta,
    };
    let previews = (kind == "preview").then(|| {
        div().ml_auto().w(px(96.0)).child(
            switch(
                "cache-p-toggle",
                "Previews",
                previews_on,
                SettingsEvent::TogglePreviewCache,
                theme,
                on_event,
            )
            .w_full(),
        )
    });
    let size = round_size(part.used);
    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .h(px(48.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .w(px(10.0))
                        .h(px(36.0))
                        .rounded(px(3.0))
                        .bg(part.color),
                )
                .child(
                    div()
                        .text_size(px(38.0))
                        .font_weight(FontWeight::BOLD)
                        .whitespace_nowrap()
                        .child(text_swap(format!("storage-{kind}"), size).spoken()),
                )
                .child(
                    div()
                        .pt(px(8.0))
                        .text_size(px(20.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .whitespace_nowrap()
                        .child(says(part.name)),
                )
                .children(previews),
        )
        .child(
            side_by_side()
                .flex_nowrap()
                .gap(px(8.0))
                .child(wide_stepper(
                    &format!("cache-{kind}"),
                    (limit_words(part.limit_mb), 124.0),
                    step(-part.step_mb),
                    step(part.step_mb),
                    theme,
                    on_event,
                ))
                .child(button(
                    format!("cache-{kind}-clear"),
                    "Clear",
                    SettingsEvent::ClearCache(kind.into()),
                    theme,
                    on_event,
                )),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_reads_in_gigabytes() {
        assert_eq!(limit_words(30_000), "Keep up to 30 GB");
        assert_eq!(limit_words(512), "Keep up to 0.5 GB");
    }
}
