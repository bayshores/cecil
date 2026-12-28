//! The switch over the note box: whether the agent waits for the person at the ideas, the
//! storyboard and the rough cut of a new video (`cecil_schema::ThreeStops`).

use cecil_schema::ThreeStops;
use gpui::{App, Div, Window, div, prelude::*, px};

use crate::cinema::button;
use crate::drawer::DrawerEvent;
use crate::motion::presence_keep_h;
use crate::state::AppState;
use crate::theme::{CecilTheme, Geometry};
use crate::ui_rules::{ControlRole, claim_control};

/// What the switch does while it is on, and while it is off. Settings says the same.
pub(crate) const STOPS_ON: &str = "I stop and wait until you say yes before I make the video.";
pub(crate) const STOPS_OFF: &str = "I make the whole video without asking you first.";

/// The switch, while it still changes something for the video.
pub(crate) fn render_show_first<F>(state: &AppState, theme: &CecilTheme, on_event: F) -> Option<Div>
where
    F: Fn(DrawerEvent, &mut Window, &mut App) + 'static,
{
    if !state.offers_show_first() {
        return None;
    }
    claim_control(ControlRole::ThreeStops, "chat-three-stops");
    let (label, other, spoken) = match state.three_stops {
        ThreeStops::On => ("Show me first: On", ThreeStops::Off, STOPS_ON),
        ThreeStops::Off => ("Show me first: Off", ThreeStops::On, STOPS_OFF),
    };
    let switch = div()
        .w_full()
        .flex()
        .flex_shrink_0()
        .px(px(Geometry::PANEL_PAD))
        .pt(px(8.0))
        .pb(px(6.0))
        .child(
            button("chat-three-stops", label, theme)
                // On and Off are not equally wide; the switch is.
                .width(146.0)
                .spoken(spoken)
                .on_click(move |_, window, cx| {
                    on_event(DrawerEvent::SwitchThreeStops(other), window, cx);
                }),
        );
    Some(switch)
}

/// The line under the agent's work that says what the person gets to see next.
pub(crate) fn render_next(next: Option<&'static str>, theme: &CecilTheme) -> impl IntoElement {
    let ink = crate::cinema::ink(theme);
    presence_keep_h("panel-next-room", next, move |next, t| {
        div()
            .w_full()
            .pl(px(4.0))
            .pt(px(4.0))
            .opacity(t)
            .text_color(ink)
            .text_size(px(15.0))
            .line_height(px(21.0))
            .child(crate::reach::says(next))
    })
}
