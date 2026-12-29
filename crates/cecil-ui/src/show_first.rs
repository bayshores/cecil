//! The switch in the note box: whether the agent waits for the person at the ideas, the
//! storyboard and the rough cut of a new video (`cecil_schema::ThreeStops`).

use cecil_schema::ThreeStops;

use crate::cinema::{Button, ButtonSize, button};
use crate::drawer::DrawerEvent;
use crate::theme::CecilTheme;
use crate::ui_rules::{ControlRole, claim_control};

/// What the switch does while it is on, and while it is off. Settings says the same.
pub(crate) const STOPS_ON: &str = "I stop and wait until you say yes before I make the video.";
pub(crate) const STOPS_OFF: &str = "I make the whole video without asking you first.";

/// The switch, and what a click on it asks for.
pub(crate) fn show_first_button(stops: ThreeStops, theme: &CecilTheme) -> (Button, DrawerEvent) {
    claim_control(ControlRole::ThreeStops, "chat-three-stops");
    let (label, other, spoken) = match stops {
        ThreeStops::On => ("Show me first: On", ThreeStops::Off, STOPS_ON),
        ThreeStops::Off => ("Show me first: Off", ThreeStops::On, STOPS_OFF),
    };
    let switch = button("chat-three-stops", label, theme)
        .size(ButtonSize::Small)
        // On and Off are not equally wide; the switch is.
        .width(146.0)
        .spoken(spoken);
    (switch, DrawerEvent::SwitchThreeStops(other))
}
