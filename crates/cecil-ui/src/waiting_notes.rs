//! "Up next": the messages that wait for the agent's turn to end, over the message box. Each can be
//! edited, taken out, sent at once, and dragged to another place in the line.

use gpui::{
    App, Context, Div, FontWeight, IntoElement, Render, Role, SharedString, Window, div,
    prelude::*, px,
};

use crate::cinema::{ButtonSize, SlabTone, button, ink, slab};
use crate::drawer::DrawerEvent;
use crate::icon_button::icon_button;
use crate::icons::Icon;
use crate::state::{AppState, QueuedChatItem, format_moment};
use crate::theme::{BundledFonts, CecilTheme};

/// What follows the pointer while a waiting message is dragged.
struct Dragged {
    words: SharedString,
    theme: CecilTheme,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(280.0))
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(12.0))
            .bg(crate::icon_button::solid_soft(&self.theme))
            .text_color(ink(&self.theme))
            .text_size(px(14.0))
            .truncate()
            .child(self.words.clone())
    }
}

/// The id and the words of the message that is dragged.
#[derive(Clone)]
struct DragId(String, SharedString);

pub(crate) fn render_waiting<F>(
    state: &AppState,
    any_working: bool,
    theme: &CecilTheme,
    fonts: &BundledFonts,
    on_event: F,
) -> Option<Div>
where
    F: Fn(DrawerEvent, &mut Window, &mut App) + Clone + 'static,
{
    let queued = &state.queued_messages;
    if queued.is_empty() {
        return None;
    }
    let edited = state.editing_queued.as_ref().map(|edit| edit.id.as_str());
    let rows = queued.iter().enumerate().map(|(place, item)| {
        let row = Row {
            item,
            place,
            edited: edited == Some(item.id.as_str()),
            any_working,
        };
        render_row(row, theme, on_event.clone())
    });
    let title = div()
        .font_family(fonts.display.clone())
        .text_size(px(15.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(ink(theme))
        .child(crate::reach::says("Up next"));
    Some(
        slab(SlabTone::Shade, theme)
            .w_full()
            .mt(px(4.0))
            .mb(px(8.0))
            .p(px(8.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(title.px(px(8.0)).pt(px(4.0)))
            .child(
                div()
                    .id("chat-queued-list")
                    .role(Role::List)
                    .w_full()
                    .max_h(px(210.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .children(rows),
            ),
    )
}

struct Row<'a> {
    item: &'a QueuedChatItem,
    place: usize,
    edited: bool,
    any_working: bool,
}

fn render_row<F>(row: Row<'_>, theme: &CecilTheme, on_event: F) -> gpui::AnyElement
where
    F: Fn(DrawerEvent, &mut Window, &mut App) + Clone + 'static,
{
    let Row { item, place, .. } = row;
    let text = crate::live_bridge::without_addresses(&item.text);
    let words: SharedString = match item.frame_time_secs {
        Some(t) => format!("At {}: {text}", format_moment(t)).into(),
        None => text.into_owned().into(),
    };
    let id = |part: &str| SharedString::from(format!("queued-{part}-{}", item.id));
    let send = |event: DrawerEvent| {
        let on_event = on_event.clone();
        move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
            on_event(event.clone(), window, cx);
        }
    };
    let buttons = || {
        let now = if row.any_working {
            "Send right away"
        } else {
            "Send"
        };
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(
                icon_button(id("edit"), Icon::Edit, "Edit", theme)
                    .size(ButtonSize::Small)
                    .opens_right()
                    .on_click(send(DrawerEvent::EditQueued(item.id.clone()))),
            )
            .child(
                icon_button(id("remove"), Icon::Remove, "Remove", theme)
                    .size(ButtonSize::Small)
                    .opens_right()
                    .on_click(send(DrawerEvent::RemoveQueued(item.id.clone()))),
            )
            .child(
                button(id("send"), now, theme)
                    .size(ButtonSize::Small)
                    .on_click(send(DrawerEvent::SendQueuedNow(item.id.clone()))),
            )
    };
    let (on_drop, on_key, moved) = (on_event.clone(), on_event.clone(), item.id.clone());
    let (ring, preview_theme) = (ink(theme), *theme);
    div()
        .id(id("row"))
        .debug_selector({
            let name = id("row");
            move || name.to_string()
        })
        .role(Role::ListItem)
        .aria_label(format!("{words}. Option and an arrow key move it."))
        .tab_index(0)
        .w_full()
        .px(px(8.0))
        .py(px(8.0))
        .rounded(px(12.0))
        .border_2()
        .border_color(gpui::transparent_black())
        .bg(crate::cinema::soft_fill(theme).opacity(if row.edited { 1.0 } else { 0.5 }))
        .focus_visible(move |s| s.border_color(ring))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .on_key_down(move |event, window, cx| {
            let to = match event.keystroke.key.as_str() {
                _ if !event.keystroke.modifiers.alt => return,
                "up" => place.saturating_sub(1),
                "down" => place + 1,
                _ => return,
            };
            cx.stop_propagation();
            let id = moved.clone();
            on_key(DrawerEvent::MoveQueued { id, to }, window, cx);
        })
        .when(!row.edited, |el| {
            el.on_drag(
                DragId(item.id.clone(), words.clone()),
                move |drag, _, _, cx| {
                    let words = drag.1.clone();
                    cx.new(|_| Dragged {
                        words,
                        theme: preview_theme,
                    })
                },
            )
        })
        .drag_over::<DragId>(move |s, _, _, _| s.border_color(ring))
        .on_drop::<DragId>(move |drag, window, cx| {
            let id = drag.0.clone();
            on_drop(DrawerEvent::MoveQueued { id, to: place }, window, cx);
        })
        .child(
            div()
                .w_full()
                .px(px(8.0))
                .text_size(px(14.0))
                .line_height(px(20.0))
                .text_color(ink(theme))
                .line_clamp(2)
                .child(words),
        )
        .child(if row.edited {
            div()
                .px(px(8.0))
                .text_size(px(14.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(ink(theme))
                .child(crate::reach::says("Editing"))
        } else {
            buttons()
        })
        .into_any_element()
}
