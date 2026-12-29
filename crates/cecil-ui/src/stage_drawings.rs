//! The agent's drawings on the stage: the clicks on the sheets, and the row under them. The
//! sheets themselves are painted from `light_table.rs`.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{Bounds, Div, FontWeight, MouseButton, Pixels, canvas, div, prelude::*, px};

use crate::cinema::{ButtonSize, button};
use crate::light_table::TableShows;
use crate::reach::Reach;
use crate::stage::{StageEvent, StageEventHandler, StageOptions};
use crate::theme::CecilTheme;

/// The buttons under the light table, and a click on it.
#[derive(Clone, Debug, PartialEq)]
pub enum DrawingsEvent {
    Show,
    BackToVideo,
    /// Spread the sheets out, or put them on one pile again.
    FanOut,
    /// A click on the spread sheets (0..1 of the picture's width and height).
    Take(f32, f32),
    /// The same from the keyboard: the sheet with this place in `TableShows::spots`.
    TakeSpot(usize),
    /// The agent goes on from the drawing the person took back.
    Use,
}

/// A click on the spread sheets takes the one that lies there.
pub fn drawings_catcher(
    table: &TableShows,
    theme: &CecilTheme,
    options: &StageOptions,
) -> impl IntoElement {
    let last_bounds: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::new(Cell::new(None));
    let paint_bounds = Rc::clone(&last_bounds);
    let on_event = options.on_event.clone();
    // A stop for the keyboard on each sheet: a ring shows which one Enter takes.
    let spots: Vec<_> = (table.spots.iter().enumerate())
        .map(|(spot, (name, x, y))| {
            let on_event = on_event.clone();
            let share = |part: u16| gpui::relative(f32::from(part) / 1000.0);
            div()
                .id(("stage-drawing", spot))
                .absolute()
                .left(share(*x))
                .top(share(*y))
                .size(px(36.0))
                .ml(px(-18.0))
                .mt(px(-18.0))
                .rounded_full()
                .control(gpui::Role::Button, name.clone(), theme)
                .also_by_key(move |_, _| {
                    if let Some(on_event) = &on_event {
                        on_event(StageEvent::Drawings(DrawingsEvent::TakeSpot(spot)));
                    }
                })
        })
        .collect();
    div()
        .id("stage-drawings")
        .debug_selector(|| "stage-drawings".to_string())
        .absolute()
        .inset_0()
        .cursor_pointer()
        .role(gpui::Role::Group)
        .aria_label("Click a drawing to bring it to the front")
        .on_mouse_down(MouseButton::Left, move |event, _window, cx| {
            let (Some(bounds), Some(on_event)) = (last_bounds.get(), &on_event) else {
                return;
            };
            let at = event.position - bounds.origin;
            on_event(StageEvent::Drawings(DrawingsEvent::Take(
                f32::from(at.x) / f32::from(bounds.size.width).max(1.0),
                f32::from(at.y) / f32::from(bounds.size.height).max(1.0),
            )));
            cx.stop_propagation();
        })
        .child(
            canvas(
                move |bounds, _window, _cx| paint_bounds.set(Some(bounds)),
                |_, (), _, _| {},
            )
            .size_full(),
        )
        .children(spots)
}

/// What is drawn, and which try it is.
pub fn drawings_name(table: &TableShows, theme: &CecilTheme) -> impl IntoElement {
    div()
        .min_w_0()
        .truncate()
        .text_size(px(21.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(crate::cinema::ink(theme))
        .child(table.name.clone())
}

/// The buttons under the sheets. `video`: there is a video to go back to.
pub fn drawings_buttons(
    table: &TableShows,
    video: bool,
    (tight, bare): (bool, bool),
    theme: &CecilTheme,
    on_event: Option<&StageEventHandler>,
) -> Div {
    let press = |id: &'static str, words: &'static str, event: DrawingsEvent| {
        let on_event = on_event.cloned();
        let size = if bare {
            ButtonSize::Small
        } else {
            ButtonSize::Medium
        };
        button(id, words, theme)
            .size(size)
            .on_click(move |_, _, _| {
                if let Some(on_event) = &on_event {
                    on_event(StageEvent::Drawings(event.clone()));
                }
            })
    };
    let all = if bare { "All" } else { "All drawings" };
    let back = if tight { "Video" } else { "Back to video" };
    let spoken = if table.fanned {
        "Put the drawings on one pile"
    } else {
        "See all drawings side by side"
    };
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(if tight { 4.0 } else { 8.0 }))
        .children((table.drawings > 1).then(|| {
            press("drawings-all", all, DrawingsEvent::FanOut)
                .lit(if table.fanned { 0.55 } else { 0.0 })
                .spoken(spoken)
        }))
        .children(
            (table.picked.is_some())
                .then(|| press("drawings-use", "Use this one", DrawingsEvent::Use).lit(1.0)),
        )
        .children(video.then(|| {
            press("drawings-back", back, DrawingsEvent::BackToVideo).spoken("Show the video again")
        }))
}
