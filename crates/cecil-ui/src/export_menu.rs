//! The Export panel: one big way to save, the other formats behind "Other formats", and what each
//! of them asks the engine for.

use cecil_schema::ExportFormat;
use gpui::{
    App, Div, FontWeight, IntoElement, MouseButton, ParentElement, StatefulInteractiveElement,
    Styled, Window, div, prelude::*, px,
};

use crate::cinema::{ButtonSize, button, ink};
use crate::motion::{MenuCorner, SizeAxis, ease_size, tween_on, unfold};
use crate::overlays::{OverlayEvent, overlay_glass_sheet};
use crate::reach::Reach;
use crate::theme::{CecilTheme, Geometry};

/// One way to save the video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportChoice {
    Video,
    Draft,
    Gif,
    Webm,
    Mov,
    Lottie,
}

impl ExportChoice {
    /// Those behind "Other formats", in their order there.
    pub const OTHERS: [Self; 5] = [Self::Draft, Self::Gif, Self::Webm, Self::Mov, Self::Lottie];

    /// The full quality export in the format picked in Settings.
    pub fn for_setting(format: ExportFormat) -> Self {
        match format {
            ExportFormat::Mp4 => Self::Video,
            ExportFormat::Webm => Self::Webm,
            ExportFormat::Mov => Self::Mov,
            ExportFormat::Gif => Self::Gif,
        }
    }

    /// The engine's word for the format.
    pub fn format(self) -> &'static str {
        match self {
            Self::Video | Self::Draft => "mp4",
            Self::Gif => "gif",
            Self::Webm => "webm",
            Self::Mov => "mov",
            Self::Lottie => "lottie",
        }
    }

    /// The engine's word for the quality.
    pub fn quality(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            _ => "final",
        }
    }

    /// Its name while it is being saved.
    pub fn label(self) -> &'static str {
        match self {
            Self::Video => "Final MP4",
            Self::Draft => "Draft MP4",
            Self::Gif => "Final GIF",
            Self::Webm => "Final WebM",
            Self::Mov => "Final MOV",
            Self::Lottie => "Lottie file",
        }
    }

    /// Its name in the panel, and what it is for.
    fn words(self) -> (&'static str, &'static str) {
        match self {
            Self::Video => ("Save video", "Full quality MP4"),
            Self::Draft => ("Quick draft video", "When you want to check it fast"),
            Self::Gif => ("GIF that loops", "For chats, emails and social posts"),
            Self::Webm => (
                "Video with no background",
                "You can put it on top of a website",
            ),
            Self::Mov => (
                "Big file for editing",
                "The best quality, to keep editing elsewhere",
            ),
            Self::Lottie => ("Lottie file", "A small animation for apps and websites"),
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Video => "export-video",
            Self::Draft => "export-draft",
            Self::Gif => "export-gif",
            Self::Webm => "export-webm",
            Self::Mov => "export-mov",
            Self::Lottie => "export-lottie",
        }
    }
}

/// The formats a video can be saved in, in the order the panel shows them.
pub(crate) const FORMATS: [ExportFormat; 4] = [
    ExportFormat::Mp4,
    ExportFormat::Mov,
    ExportFormat::Webm,
    ExportFormat::Gif,
];

/// A format's id and its name on screen.
pub(crate) fn format_words(format: ExportFormat) -> (&'static str, &'static str) {
    match format {
        ExportFormat::Mp4 => ("mp4", "MP4"),
        ExportFormat::Mov => ("mov", "MOV"),
        ExportFormat::Webm => ("webm", "WebM"),
        ExportFormat::Gif => ("gif", "GIF"),
    }
}

/// The space around the panel's rows.
const PAD: f32 = 12.0;

/// The panel under the Export button; `others` shows the other formats in place of their button.
pub(crate) fn render_export_menu<F>(
    others: bool,
    (window_w, window_h): (f32, f32),
    theme: &CecilTheme,
    travel_y: f32,
    on_event: F,
) -> Div
where
    F: Fn(OverlayEvent, &mut Window, &mut App) + Clone + 'static,
{
    let (title, detail) = ExportChoice::Video.words();
    let on_save = on_event.clone();
    // Two lines need another size each, so they are the button's mark; it has no other words.
    let words = div()
        .h(px(68.0))
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(2.0))
        .child(div().text_size(px(22.0)).child(title))
        .child(
            div()
                .text_size(px(15.0))
                .font_weight(FontWeight::NORMAL)
                .child(detail),
        );
    let save = button(ExportChoice::Video.id(), "", theme)
        .answer()
        .mark(words)
        .spoken(format!("{title}. {detail}"))
        .lit(0.62)
        .on_click(move |_, window, cx| {
            on_save(OverlayEvent::StartExport(ExportChoice::Video), window, cx);
        });

    let on_more = on_event.clone();
    let more = div().pt(px(PAD)).child(
        button("export-others", "Other formats", theme)
            .size(ButtonSize::Large)
            .wide()
            .on_click(move |_, window, cx| on_more(OverlayEvent::ShowOtherFormats, window, cx)),
    );
    let rows = ExportChoice::OTHERS.map(|choice| format_row(choice, theme, on_event.clone()));
    let rows = div()
        .pt(px(PAD))
        .flex()
        .flex_col()
        .gap(px(7.0))
        .children(rows);
    // The button makes room for the formats; the panel grows with them.
    let rest = tween_on("export-more", others, move |t| {
        div()
            .when(t < 1.0, |el| {
                let more = more.opacity((1.0 - t * 2.0).max(0.0));
                el.child(ease_size("more-room", SizeAxis::Height, 1.0 - t, more))
            })
            .when(t > 0.0, |el| {
                let rows = rows.opacity((t * 2.0 - 1.0).max(0.0));
                el.child(ease_size("rows-room", SizeAxis::Height, t, rows))
            })
    });

    let on_backdrop = on_event;
    let room = window_h - Geometry::HEAD_MENU_TOP - Geometry::PANEL_PAD;
    div()
        .absolute()
        .inset_0()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            on_backdrop(OverlayEvent::Close, window, cx);
        })
        // It unfolds from its top right corner, under the Export button.
        .child(
            unfold(
                "render-menu-unfold",
                crate::reach::dialog(overlay_glass_sheet(theme, 18.0, travel_y), "Export")
                    .absolute()
                    .top(px(Geometry::HEAD_MENU_TOP))
                    .right(px(Geometry::PANEL_PAD))
                    .w(px((window_w - 16.0).clamp(248.0, 320.0)))
                    .max_h(px(room))
                    .overflow_y_scroll()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .w_full()
                            .flex_shrink_0()
                            .p(px(PAD))
                            .child(save)
                            .child(rest),
                    ),
            )
            .corner(MenuCorner::TopRight),
        )
}

fn format_row<F>(choice: ExportChoice, theme: &CecilTheme, on_event: F) -> impl IntoElement
where
    F: Fn(OverlayEvent, &mut Window, &mut App) + 'static,
{
    let (title, detail) = choice.words();
    div()
        .id(choice.id())
        .control(gpui::Role::Button, format!("{title}. {detail}"), theme)
        .relative()
        .w_full()
        .h(px(60.0))
        .px(px(20.0))
        .rounded(px(14.0))
        .flex()
        .flex_col()
        .justify_center()
        .cursor_pointer()
        .text_color(ink(theme))
        .child(crate::components::control_wash(14.0, false, theme))
        .on_click(move |_, window, cx| on_event(OverlayEvent::StartExport(choice), window, cx))
        .child(
            div()
                .text_size(px(16.0))
                .font_weight(FontWeight::MEDIUM)
                .child(title),
        )
        .child(div().text_size(px(14.0)).child(detail))
}
