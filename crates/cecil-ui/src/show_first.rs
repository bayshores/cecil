//! The switch over the note box: whether the agent waits for the person at the ideas, the
//! storyboard and the rough cut of a new video (`cecil_schema::ThreeStops`).

use cecil_schema::ThreeStops;
use gpui::{App, Div, Window, div, prelude::*, px};

use crate::cinema::button;
use crate::drawer::DrawerEvent;
use crate::theme::{CecilTheme, Geometry};
use crate::ui_rules::{ControlRole, claim_control};

/// What the switch does while it is on, and while it is off. Settings says the same.
pub(crate) const STOPS_ON: &str = "I stop and wait until you say yes before I make the video.";
pub(crate) const STOPS_OFF: &str = "I make the whole video without asking you first.";

pub(crate) fn render_show_first<F>(stops: ThreeStops, theme: &CecilTheme, on_event: F) -> Div
where
    F: Fn(DrawerEvent, &mut Window, &mut App) + 'static,
{
    claim_control(ControlRole::ThreeStops, "chat-three-stops");
    let (label, other, lit, spoken) = match stops {
        ThreeStops::On => ("Show me first: On", ThreeStops::Off, 0.6, STOPS_ON),
        ThreeStops::Off => ("Show me first: Off", ThreeStops::On, 0.0, STOPS_OFF),
    };
    div()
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
                .lit(lit)
                .spoken(spoken)
                .on_click(move |_, window, cx| {
                    on_event(DrawerEvent::SwitchThreeStops(other), window, cx);
                }),
        )
}
