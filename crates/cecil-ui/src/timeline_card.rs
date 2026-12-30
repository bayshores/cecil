//! The card of the agent under the pointer: its last change large, its words, how long it has been
//! at it, and Stop for a helper.

use std::sync::Arc;

use gpui::{
    Anchor, AnyElement, App, Hsla, RenderImage, Role, SharedString, Window, anchored, canvas,
    deferred, div, prelude::*, px, rgb,
};

use super::TimelineEvent;
use super::crew::OnEvent;
use super::says::{BubblePictures, INK, body, cell_box, ink_words, picture, words_width};
use crate::crew_says::wrap_in;
use crate::crew_walk::Worker;
use crate::reach::Reach;
use crate::theme::CecilTheme;
use crate::timeline_paint::{Mark, Place};

const WIDE: f32 = 280.0;
/// With one line of words. The foot has the time and Stop, which only a helper has.
const HIGH: f32 = 138.0;
const FOOT: f32 = 22.0;
const TAIL_W: f32 = 12.0;
const PAD: f32 = 12.0;
const LINE_H: f32 = 20.0;
/// From an agent's middle to the tip of the tail.
const BESIDE: f32 = 30.0;
/// How far the tail is over the ground the agents stand on.
const TAIL_UP: f32 = 30.0;

/// Where the card stands in a row `width` wide: its left end, and whether it is right of the agent.
fn stands(x: f32, width: f32) -> (f32, bool) {
    let whole = WIDE + TAIL_W;
    let right = x + BESIDE + whole <= width || x < width / 2.0;
    let left = if right {
        x + BESIDE
    } else {
        x - BESIDE - whole
    };
    (left, right)
}

/// How long a helper has been at it, or took. An agent of the person's own has no such time.
fn time_words(worker: &Worker, now_ms: i64) -> Option<String> {
    let helper = worker.helper.as_ref()?;
    let secs = (helper.left_ms.unwrap_or(now_ms) - helper.since_ms).max(0) / 1000;
    let (many, one) = match secs {
        0..60 => (secs.max(1), "second"),
        _ => (secs / 60, "minute"),
    };
    let more = if many == 1 { "" } else { "s" };
    Some(match helper.left_ms {
        Some(_) => format!("Took {many} {one}{more}"),
        None => format!("Started {many} {one}{more} ago"),
    })
}

/// The marks of the card, from its own top left corner, and how high it is.
fn marks(
    worker: &Worker,
    pictures: &BubblePictures,
    (right, tail): (bool, f32),
    now_ms: i64,
    window: &Window,
) -> (Vec<Mark>, f32) {
    let measure = |text: &str| words_width(text, window);
    let lines = wrap_in(&worker.did, WIDE - 2.0 * PAD, &measure);
    let words_h = (lines.len() - 1) as f32 * LINE_H;
    let foot = worker.helper.as_ref().map_or(0.0, |_| FOOT);
    let high = HIGH + words_h + foot;
    let color: Hsla = rgb(worker.who.color()).into();
    let mut marks = Vec::new();
    let start = if right { TAIL_W } else { 0.0 };
    body(&mut marks, (start, 0.0), (WIDE, high), color);
    side_tail(&mut marks, (start, tail), right, color);
    let left = start + PAD;
    for (index, line) in lines.into_iter().enumerate() {
        let place = Place::new(left, 11.0 + index as f32 * LINE_H, WIDE - PAD, LINE_H);
        marks.push(ink_words(place, line, 16.0));
    }
    let top = 36.0 + words_h;
    let mut show = |x: f32, w: f32, h: f32, image: &Arc<RenderImage>, name: &'static str| {
        let place = Place::new(x, top, w, h);
        marks.push(Mark::Picture {
            place,
            within: place,
            round: (0.0, 0.0),
            image: image.clone(),
        });
        marks.push(ink_words(Place::new(x, top + h + 1.0, w, 18.0), name, 15.0));
    };
    if let Some(pair) = &pictures.change {
        show(left, 126.0, 71.0, &pair.before, "Before");
        show(left + 130.0, 126.0, 71.0, &pair.after, "After");
    } else {
        picture(
            &mut marks,
            Place::new(left, top, 128.0, 72.0),
            None,
            pictures,
            color,
        );
        let done = (worker.helper.as_ref()).is_some_and(|helper| helper.left_ms.is_some());
        let doing = if done { "Done" } else { "Working on it" };
        let place = Place::new(left + 140.0, top + 26.0, 116.0, 20.0);
        marks.push(ink_words(place, doing, 16.0));
    }
    if let Some(time) = time_words(worker, now_ms) {
        let place = Place::new(left, high - 32.0, 170.0, 20.0);
        marks.push(ink_words(place, time, 15.0));
    }
    (marks, high)
}

/// The tail at the side of a body that begins at `start`, its tip `up` from the top.
fn side_tail(marks: &mut Vec<Mark>, (start, at): (f32, f32), right: bool, color: Hsla) {
    let paper: Hsla = rgb(super::says::PAPER).into();
    // `out` is away from the body: to the left of a card that stands right of its agent.
    let mut cell = |out: f32, wide: f32, high: f32, color| {
        let x = if right {
            start - out - wide
        } else {
            start + WIDE + out
        };
        marks.push(cell_box(x, at - high / 2.0, wide, high, color));
    };
    for (step, high) in [20.0, 12.0, 4.0].into_iter().enumerate() {
        cell(step as f32 * 4.0, 4.0, high, color);
    }
    cell(-4.0, 8.0, 12.0, paper);
    cell(4.0, 4.0, 4.0, paper);
}

/// What the row tells the card.
pub(super) struct Beside {
    /// The agent's middle, and the row's width and height.
    pub x: f32,
    pub width: f32,
    pub height: f32,
    pub now_ms: i64,
}

/// The card, over everything else in the row and always whole in the window.
pub(super) fn card(
    worker: &Worker,
    pictures: &BubblePictures,
    beside: Beside,
    theme: &CecilTheme,
    on_hover: impl Fn(&bool, &mut Window, &mut App) + 'static,
    on_event: OnEvent,
    window: &Window,
) -> AnyElement {
    let (left, right) = stands(beside.x, beside.width);
    let tail = (beside.height - TAIL_UP).clamp(40.0, HIGH - 40.0);
    let (marks, high) = marks(worker, pictures, (right, tail), beside.now_ms, window);
    let stop = (worker.helper.as_ref())
        .filter(|helper| helper.left_ms.is_none())
        .map(|_| {
            let id = worker.id.clone();
            div()
                .id("crew-card-stop")
                .control(Role::Button, format!("Stop: {}", worker.name), theme)
                .absolute()
                .right(px(if right { PAD } else { TAIL_W + PAD }))
                .bottom(px(8.0))
                .h(px(32.0))
                .px(px(18.0))
                .rounded(px(16.0))
                .flex()
                .items_center()
                .cursor_pointer()
                .bg(rgb(INK))
                .hover(|stop| stop.bg(rgb(0x2a323d)))
                .text_size(px(15.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(0xffffff))
                .child("Stop")
                .on_click(move |_, window, cx| {
                    on_event(TimelineEvent::StopHelper(id.clone()), window, cx);
                })
        });
    let paper = canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            for mark in &marks {
                mark.paint(bounds.origin, window, cx);
            }
        },
    );
    let card = div()
        .id("crew-card")
        .role(Role::Group)
        .aria_label(SharedString::from(format!(
            "{}: {}",
            worker.name, worker.did
        )))
        .relative()
        .w(px(WIDE + TAIL_W))
        .h(px(high))
        .occlude()
        // What is drawn over everything does not have the row's letters by itself.
        .font_family(window.text_style().font_family)
        .on_hover(on_hover)
        .child(paper.absolute().inset_0())
        .children(stop);
    div()
        .absolute()
        .left(px(left))
        .top_0()
        .child(
            deferred(
                anchored()
                    .anchor(Anchor::TopLeft)
                    .snap_to_window_with_margin(px(4.0))
                    .child(card),
            )
            .with_priority(1),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_stands_beside_its_agent_and_inside_the_row() {
        for x in [40.0, 300.0, 640.0, 900.0, 1240.0] {
            let (left, right) = stands(x, 1280.0);
            assert!(left >= 0.0 && left + WIDE + TAIL_W <= 1280.0, "{x}: {left}");
            let tip = if right { left } else { left + WIDE + TAIL_W };
            assert_eq!((tip - x).abs(), BESIDE);
        }
    }
}
