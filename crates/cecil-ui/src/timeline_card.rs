//! The card of the agent under the pointer: its last change large, its words, how long it has been
//! at it, and Stop for a helper.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    Anchor, AnyElement, App, Hsla, RenderImage, Role, SharedString, Window, anchored, canvas,
    deferred, div, prelude::*, px, rgb,
};

use super::says::{
    BubblePictures, INK, TAIL_H, body, ink_words, picture, shape, side_tail, words_width,
};
use crate::crew_says::wrap_in;
use crate::crew_walk::Worker;
use crate::reach::Reach;
use crate::theme::CecilTheme;
use crate::timeline_paint::{Mark, Place};

const WIDE: f32 = 280.0;
/// With one line of words. The foot has the time and Stop, which only a helper has.
const HIGH: f32 = 138.0;
const FOOT: f32 = 22.0;
/// The same without pictures: the words alone, and what the foot adds.
const LOW: f32 = 42.0;
const LOW_FOOT: f32 = 35.0;
const TAIL_W: f32 = 12.0;
const PAD: f32 = 12.0;
const LINE_H: f32 = 20.0;
/// From an agent's middle to the tip of the tail.
const BESIDE: f32 = 30.0;
/// How far the tail is over the ground the agents stand on.
const TAIL_UP: f32 = 30.0;
/// How near the end of a card its tail may stand under it.
const TAIL_IN: f32 = 18.0;

/// Stops the helper with this id.
pub(crate) type OnStop = Rc<dyn Fn(String, &mut Window, &mut App)>;

/// What of an agent the pointer is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Spot {
    Body,
    Bubble,
    Card,
}

/// Whose card is open in a row of agents.
#[derive(Default)]
pub(super) struct Pointed {
    /// The agents under the pointer, the newest last: its card is open.
    under: Vec<(Spot, String)>,
    /// The agent whose card the keyboard opened.
    picked: Option<String>,
}

impl Pointed {
    pub(super) fn point(&mut self, on: bool, spot: Spot, agent: &str) {
        (self.under).retain(|(at, id)| (*at, id.as_str()) != (spot, agent));
        if on {
            self.picked = None;
            self.under.push((spot, agent.to_string()));
        }
    }

    /// The keyboard opens the card of `agent`, or closes it again.
    pub(super) fn pick(&mut self, agent: &str) {
        let opens = self.picked.as_deref() != Some(agent);
        self.picked = opens.then(|| agent.to_string());
    }

    /// Forgets everyone who is not `here` any more.
    pub(super) fn keep(&mut self, here: impl Fn(&str) -> bool) {
        self.under.retain(|(_, id)| here(id));
        self.picked = self.picked.take().filter(|id| here(id));
    }

    /// Whose card is open.
    pub(super) fn open(&self) -> Option<String> {
        let under = self.under.last().map(|(_, id)| id);
        under.or(self.picked.as_ref()).cloned()
    }
}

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
        Some(_) if helper.cut_off => format!("Stopped after {many} {one}{more}"),
        Some(_) => format!("Took {many} {one}{more}"),
        None => format!("Started {many} {one}{more} ago"),
    })
}

/// Where a card over its agent starts, and where its tail is from there.
fn stands_over(x: f32, width: f32) -> (f32, f32) {
    let left = (x - WIDE / 2.0).clamp(0.0, (width - WIDE).max(0.0));
    (left, (x - left).clamp(TAIL_IN, WIDE - TAIL_IN))
}

/// Where the tail of a card is.
#[derive(Clone, Copy)]
enum Tail {
    /// At its side, so far from the top. `right`: the card stands right of the agent.
    Side { right: bool, down: f32 },
    /// Under it, so far from its left end.
    Under(f32),
}

/// The marks of the card, from its own top left corner, and how high its paper is. An agent
/// without a part of the film has no pictures.
fn marks(
    worker: &Worker,
    pictures: Option<&BubblePictures>,
    tail: Tail,
    now_ms: i64,
    window: &Window,
) -> (Vec<Mark>, f32) {
    let measure = |text: &str| words_width(text, window);
    let lines = wrap_in(&worker.did, WIDE - 2.0 * PAD, &measure);
    let words_h = (lines.len() - 1) as f32 * LINE_H;
    let (high, foot) = pictures.map_or((LOW, LOW_FOOT), |_| (HIGH, FOOT));
    let high = high + words_h + worker.helper.as_ref().map_or(0.0, |_| foot);
    let color: Hsla = rgb(worker.who.color()).into();
    let mut marks = Vec::new();
    let start = match tail {
        Tail::Side { right: true, .. } => TAIL_W,
        _ => 0.0,
    };
    match tail {
        Tail::Side { right, down } => {
            body(&mut marks, (start, 0.0), (WIDE, high), color);
            let edge = if right { start } else { start + WIDE };
            side_tail(&mut marks, (edge, down), right, color);
        }
        Tail::Under(at) => shape(&mut marks, (0.0, high + TAIL_H), (WIDE, high), at, color),
    }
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
    if let Some(pair) = pictures.and_then(|pictures| pictures.change.as_ref()) {
        show(left, 126.0, 71.0, &pair.before, "Before");
        show(left + 130.0, 126.0, 71.0, &pair.after, "After");
    } else if let Some(pictures) = pictures {
        picture(
            &mut marks,
            Place::new(left, top, 128.0, 72.0),
            None,
            pictures,
            color,
        );
        let doing = match &worker.helper {
            Some(helper) if helper.cut_off => "Not finished",
            Some(helper) if helper.left_ms.is_some() => "Done",
            _ => "Working on it",
        };
        let place = Place::new(left + 140.0, top + 26.0, 116.0, 20.0);
        marks.push(ink_words(place, doing, 16.0));
    }
    if let Some(time) = time_words(worker, now_ms) {
        let place = Place::new(left, high - 32.0, 170.0, 20.0);
        marks.push(ink_words(place, time, 15.0));
    }
    (marks, high)
}

/// What the row tells the card.
pub(super) struct Beside<'a> {
    /// The agent's middle, and the row's width and height.
    pub x: f32,
    pub width: f32,
    pub height: f32,
    pub now_ms: i64,
    /// Its part of the film. An agent without one has its card over it, not beside it.
    pub pictures: Option<&'a BubblePictures>,
}

/// The card, over everything else in the row and always whole in the window.
pub(super) fn card(
    worker: &Worker,
    beside: Beside<'_>,
    theme: &CecilTheme,
    on_hover: impl Fn(&bool, &mut Window, &mut App) + 'static,
    on_stop: OnStop,
    window: &Window,
) -> AnyElement {
    let (left, tail) = if beside.pictures.is_some() {
        let (left, right) = stands(beside.x, beside.width);
        let down = (beside.height - TAIL_UP).clamp(40.0, HIGH - 40.0);
        (left, Tail::Side { right, down })
    } else {
        let (left, at) = stands_over(beside.x, beside.width);
        (left, Tail::Under(at))
    };
    let (marks, high) = marks(worker, beside.pictures, tail, beside.now_ms, window);
    // The room of the tail, at the right and under the paper.
    let (after, under, wide, anchor) = match tail {
        Tail::Side { right: true, .. } => (0.0, 0.0, WIDE + TAIL_W, Anchor::TopLeft),
        Tail::Side { right: false, .. } => (TAIL_W, 0.0, WIDE + TAIL_W, Anchor::TopLeft),
        Tail::Under(_) => (0.0, TAIL_H, WIDE, Anchor::BottomLeft),
    };
    let stop = (worker.helper.as_ref())
        .filter(|helper| helper.left_ms.is_none())
        .map(|_| {
            let id = worker.id.clone();
            div()
                .id("crew-card-stop")
                .debug_selector(|| "crew-card-stop".into())
                .control(Role::Button, format!("Stop: {}", worker.name), theme)
                .absolute()
                .right(px(after + PAD))
                .bottom(px(under + 8.0))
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
                    on_stop(id.clone(), window, cx);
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
        .w(px(wide))
        .h(px(high + under))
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
                    .anchor(anchor)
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
        // Over a narrow row it stays in it, and its tail is at the agent.
        for (x, width) in [
            (40.0, 364.0),
            (228.0, 364.0),
            (312.0, 364.0),
            (150.0, 284.0),
        ] {
            let (left, tail) = stands_over(x, width);
            assert!(left >= 0.0 && left + WIDE <= width, "{x}: {left}");
            assert_eq!(left + tail, x);
        }
    }

    #[test]
    fn a_helper_that_broke_off_did_not_take_its_time_and_finish() {
        let mut worker = crate::crew_walk::tests::worker("h", 0.0, false);
        let mut left = |left_ms, cut_off| {
            worker.helper = Some(crate::crew_walk::Helping {
                since_ms: 0,
                left_ms,
                cut_off,
            });
            time_words(&worker, 70_000).expect("a helper has a time")
        };
        assert_eq!(left(None, false), "Started 1 minute ago");
        assert_eq!(left(Some(21_000), false), "Took 21 seconds");
        assert_eq!(left(Some(21_000), true), "Stopped after 21 seconds");
    }

    #[test]
    fn the_card_stays_while_the_pointer_goes_from_the_agent_to_it() {
        let mut pointed = Pointed::default();
        pointed.pick("a");
        assert_eq!(pointed.open().as_deref(), Some("a"), "by the keyboard");
        pointed.point(true, Spot::Body, "b");
        // Which of the two the pointer tells first is not known.
        pointed.point(true, Spot::Card, "b");
        pointed.point(false, Spot::Body, "b");
        assert_eq!(pointed.open().as_deref(), Some("b"));
        pointed.point(false, Spot::Card, "b");
        assert_eq!(pointed.open(), None);
    }
}
