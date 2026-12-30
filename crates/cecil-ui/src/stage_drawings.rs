//! The agent's drawings: the row of every try under the big picture, the buttons over it, and two
//! tries laid over each other with a line to drag. Which one shows is in `shell_making.rs`.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    Bounds, Div, FontWeight, MouseButton, ObjectFit, Pixels, RenderImage, ScrollHandle,
    SharedString, Stateful, canvas, div, img, prelude::*, px,
};

use crate::cinema::{ButtonSize, button, ink};
use crate::reach::Reach;
use crate::stage::{FILM_SIDE, StageEvent, StageEventHandler};
use crate::state::AppState;
use crate::state::tries::{self, TriesShown, TryKey, TryTile};
use crate::theme::{CecilTheme, hexa};

const GAP: f32 = 16.0;
/// More between the tries of one thing and the other things.
const APART: f32 = 40.0;
const RADIUS: f32 = 7.0;
/// Over and under the row.
const PAD: (f32, f32) = (8.0, 14.0);
const NAME_LINE: f32 = 22.0;
const NAME_GAP: f32 = 9.0;
/// Under this width a name says too little.
const NARROWEST: f32 = 150.0;

#[derive(Clone, Debug, PartialEq)]
pub enum DrawingsEvent {
    Show,
    BackToVideo,
    /// This one on the big picture.
    Take(TryKey),
    /// Two over each other, or one again.
    Compare,
    /// Where the line between the two stands (0 to 1).
    Split(f32),
    /// The agent goes on from the one that shows.
    Use,
    /// The steps of the movement, one after another.
    Play,
}

/// What the row shows; kept while it leaves.
#[derive(Clone)]
pub struct TriesParts {
    pub tiles: Vec<(TryTile, Option<Arc<RenderImage>>)>,
    /// How many of them are tries of one thing; each of the rest stands for another thing.
    pub tries: usize,
    pub shows: TriesShown,
    /// Width over height of the video.
    pub shape: f32,
    /// In milliseconds, for how long one is being drawn.
    pub now: u64,
    pub scroll: ScrollHandle,
}

/// The try on the left of the line, and how far the line has come.
#[derive(Clone)]
pub struct Beside {
    pub picture: Arc<RenderImage>,
    pub at: f32,
    pub numbers: (u64, u64),
}

/// "Drawing... 12s".
fn drawing_for(now: u64, since: u64) -> String {
    let seconds = now.saturating_sub(since) / 1000;
    match seconds / 60 {
        0 => format!("Drawing... {seconds}s"),
        minutes => format!("Drawing... {minutes}m {}s", seconds % 60),
    }
}

pub fn tries_row(
    parts: &TriesParts,
    theme: &CecilTheme,
    (w, h): (f32, f32),
    t: f32,
    on_event: &StageEventHandler,
) -> Div {
    let ink = ink(theme);
    let pic_h = (h - PAD.0 - PAD.1 - NAME_GAP - NAME_LINE).clamp(36.0, 170.0);
    let pic_w = pic_h * parts.shape.clamp(0.4, 2.4);
    let tiles = parts
        .tiles
        .iter()
        .enumerate()
        .map(|(index, (tile, picture))| {
            let own = format!("{}-{}-{}", tile.key.work, tile.key.moves, tile.key.number);
            let on_stage = !parts.shows.plays && tile.key == parts.shows.shown;
            let beside = parts.shows.beside.as_ref() == Some(&tile.key);
            let ring = crate::motion::tween_on(
                SharedString::from(format!("try-ring-{own}")),
                on_stage || beside,
                move |on| {
                    div()
                        .absolute()
                        .inset(px(-4.0))
                        .rounded(px(RADIUS + 3.0))
                        .border_2()
                        .border_color(ink.opacity(on))
                },
            );
            let place = div()
                .relative()
                .w(px(pic_w))
                .h(px(pic_h))
                .rounded(px(RADIUS))
                .bg(theme.boxes.shade);
            let place = if tile.made.is_some() {
                place.child(crate::motion::presence_keep(
                    SharedString::from(format!("try-picture-{own}")),
                    picture.clone(),
                    |picture, shown| {
                        crate::timeline_paint::cover_picture(picture, RADIUS)
                            .absolute()
                            .inset_0()
                            .opacity(shown)
                    },
                ))
            } else {
                place.flex().items_center().justify_center().child(
                    div()
                        .text_size(px(16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(drawing_for(parts.now, tile.since)),
                )
            };
            let words = div()
                .w_full()
                .h(px(NAME_LINE))
                .text_size(px(16.0))
                .line_height(px(NAME_LINE))
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child(tile.label.clone());
            let box_of = div()
                .id(SharedString::from(format!("try-{index}")))
                .debug_selector(move || format!("try-{index}"))
                .flex_shrink_0()
                .when(index == parts.tries && index > 0, |el| el.ml(px(APART)))
                .w(px(pic_w.max(NARROWEST)))
                .flex()
                .flex_col()
                .gap(px(NAME_GAP))
                .child(place.child(ring))
                .child(words);
            if tile.made.is_none() {
                return box_of;
            }
            let (take, key) = (on_event.clone(), tile.key.clone());
            box_of
                .control(gpui::Role::RadioButton, tile.label.clone(), theme)
                .aria_selected(on_stage)
                .cursor_pointer()
                .on_click(move |_, _, _| {
                    take(StageEvent::Drawings(DrawingsEvent::Take(key.clone())));
                })
        });
    div()
        .absolute()
        .left_0()
        .bottom_0()
        .w(px(w))
        .h(px(h))
        .opacity(t)
        .occlude()
        .text_color(ink)
        .child(
            div()
                .id("drawn-tries-row")
                .debug_selector(|| "drawn-tries".into())
                .size_full()
                .overflow_x_scroll()
                .track_scroll(&parts.scroll)
                .pl(px(FILM_SIDE))
                .pt(px(PAD.0))
                .flex()
                .gap(px(GAP))
                .children(tiles)
                .child(div().flex_shrink_0().w(px(1.0))),
        )
}

struct LineDrag;

/// The try on the left of the line, over the one that has the stage. A press or a drag anywhere
/// on the picture moves the line. `frame` is the stage's picture, `rect` the drawing in it.
pub fn compare_over(
    beside: &Beside,
    frame: (f32, f32),
    rect: (f32, f32, f32, f32),
    corner: Pixels,
    on_event: Option<&StageEventHandler>,
) -> Stateful<Div> {
    let (left, top, w, h) = rect;
    let line = left + beside.at * w;
    let bounds: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::default();
    let (painted, pressed) = (bounds.clone(), bounds);
    let send = {
        let on_event = on_event.cloned();
        move |at: f32| {
            if let Some(on_event) = &on_event {
                on_event(StageEvent::Drawings(DrawingsEvent::Split(at)));
            }
        }
    };
    let (step, press, drag) = (send.clone(), send.clone(), send);
    let at = beside.at;
    let share = move |bounds: Bounds<Pixels>, x: Pixels| {
        ((f32::from(x - bounds.origin.x) - left) / w.max(1.0)).clamp(0.0, 1.0)
    };
    let number = |number: u64| {
        div()
            .absolute()
            .bottom(px(frame.1 - top - h + 14.0))
            .h(px(34.0))
            .px(px(14.0))
            .rounded(px(17.0))
            .bg(hexa(0x0b0f_14e6))
            .text_color(gpui::white())
            .text_size(px(16.0))
            .font_weight(FontWeight::SEMIBOLD)
            .flex()
            .items_center()
            .child(number.to_string())
    };
    let slider = crate::reach::slider(
        div().id("drawings-compare"),
        "Slide between the two drawings",
        format!("{:.0}%", at * 100.0),
        move |up, _, _| step((at + if up { 0.05 } else { -0.05 }).clamp(0.0, 1.0)),
    );
    slider
        .debug_selector(|| "drawings-line".into())
        .absolute()
        .inset_0()
        // reach: allow (a slider)
        .cursor_ew_resize()
        .on_mouse_down(MouseButton::Left, move |event, _, cx| {
            if let Some(bounds) = pressed.get() {
                press(share(bounds, event.position.x));
            }
            cx.stop_propagation();
        })
        .on_drag(LineDrag, |_, _, _, cx| cx.new(|_| gpui::Empty))
        .on_drag_move::<LineDrag>(move |event, _, _| {
            drag(share(event.bounds, event.event.position.x));
        })
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .h_full()
                .w(px(line))
                .overflow_hidden()
                .child(
                    img(beside.picture.clone())
                        .absolute()
                        .left_0()
                        .top_0()
                        .w(px(frame.0))
                        .h(px(frame.1))
                        .rounded(corner)
                        .object_fit(ObjectFit::Contain),
                ),
        )
        .child(
            div()
                .absolute()
                .left(px(line - 2.0))
                .top(px(top))
                .w(px(4.0))
                .h(px(h))
                .bg(gpui::white()),
        )
        .child(
            div()
                .absolute()
                .left(px(line - 18.0))
                // Low on the line, where it covers no face.
                .top(px(top + h * 0.8 - 18.0))
                .size(px(36.0))
                .rounded_full()
                .bg(gpui::white()),
        )
        .children((beside.at > 0.08).then(|| number(beside.numbers.0).left(px(left + 14.0))))
        .children(
            (beside.at < 0.92)
                .then(|| number(beside.numbers.1).right(px(frame.0 - left - w + 14.0))),
        )
        .child(
            canvas(
                move |bounds, _, _| painted.set(Some(bounds)),
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0(),
        )
}

/// What is drawn, which try it is, and all of what changed in it: the row has room for less.
pub fn drawings_name(state: &AppState, shows: &TriesShown, theme: &CecilTheme) -> impl IntoElement {
    let made = state.drawing_shown().filter(|_| !shows.plays);
    let change = made.and_then(|made| made.change.clone());
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(14.0))
        .text_color(ink(theme))
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(21.0))
                .line_height(px(28.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(shows.shown.title()),
        )
        .children(change.map(|change| {
            div()
                .min_w_0()
                .truncate()
                .text_size(px(17.0))
                .line_height(px(28.0))
                .child(tries::capital(&change))
        }))
}

/// The buttons over the row. In a `tight` place they say less, in a `bare` one only what must stay.
pub fn drawings_buttons(
    state: &AppState,
    shows: &TriesShown,
    (tight, bare): (bool, bool),
    theme: &CecilTheme,
    on_event: Option<&StageEventHandler>,
) -> Div {
    let video = !state.video_empty();
    let two = tries::neighbor(&state.making, &shows.shown).is_some();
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
    let compares = shows.beside.is_some();
    let back = if tight { "Video" } else { "Back to video" };
    let using = if tight { "Use it" } else { "Use this one" };
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(if tight { 4.0 } else { 8.0 }))
        .children(
            (shows.shown.moves && two && !shows.plays && !bare)
                .then(|| press("drawings-play", "Play", DrawingsEvent::Play)),
        )
        .children((two && !bare).then(|| {
            press("drawings-together", "Compare", DrawingsEvent::Compare).lit(if compares {
                0.6
            } else {
                0.0
            })
        }))
        .child(
            press("drawings-use", using, DrawingsEvent::Use).lit(if compares { 0.0 } else { 0.6 }),
        )
        .children(video.then(|| {
            press("drawings-back", back, DrawingsEvent::BackToVideo).spoken("Show the video again")
        }))
}
