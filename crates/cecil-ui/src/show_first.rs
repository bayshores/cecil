//! The switch behind the message box's "+": whether the agent waits for the person at the ideas, the
//! storyboard and the rough cut of a new video (`cecil_schema::ThreeStops`).

use cecil_schema::ThreeStops;

use crate::drawer::DrawerEvent;

/// What the switch does while it is on, and while it is off. Settings says the same.
pub(crate) const STOPS_ON: &str = "I stop and wait until you say yes before I make the video.";
pub(crate) const STOPS_OFF: &str = "I make the whole video without asking you first.";

/// How the switch stands, what that means, and what a click on it asks for.
pub(crate) fn switch_first(stops: ThreeStops) -> (&'static str, &'static str, DrawerEvent) {
    let (value, other, spoken) = match stops {
        ThreeStops::On => ("On", ThreeStops::Off, STOPS_ON),
        ThreeStops::Off => ("Off", ThreeStops::On, STOPS_OFF),
    };
    (value, spoken, DrawerEvent::SwitchThreeStops(other))
}
