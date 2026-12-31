//! The agents at work without a part of the film: they stand on the message box. The one that leads
//! is first and says what it does.

use std::time::Duration;

use gpui::{
    App, Hsla, IntoElement, RenderOnce, Role, SharedString, Window, canvas, div, prelude::*, px,
    rgb,
};

use super::Place;
pub(crate) use super::card::OnStop;
use super::card::{Beside, Pointed, Spot, card};
use super::crew::{now_ms, paint};
use super::says::{body, ink_words, side_tail, words_width};
use crate::crew_says::{Said, Speaker, Talks, wrap_in};
use crate::crew_walk::{Walks, Worker};
use crate::mascots::Clock;
use crate::motion::{motion_reduced, wake_at};
use crate::reach::Reach;
use crate::theme::CecilTheme;
use crate::timeline_paint::Mark;

/// How high the row is. The tallest tool reaches a little over it.
pub(crate) const HIGH: f32 = 64.0;
/// The middle of the first agent, and from its middle to the tip of its bubble's tail.
const FIRST: f32 = 40.0;
const BESIDE: f32 = 58.0;
/// The room an agent takes that says nothing, and from the last one's middle to the end: its tool
/// is at its right.
const EACH: f32 = 84.0;
const LAST: f32 = 52.0;
const TAIL_W: f32 = 12.0;
const LINE_H: f32 = 18.0;
/// The least room for words that is worth a bubble.
const LEAST: f32 = 120.0;

/// Where each of `count` agents stands in `width`, and the room for the words of the first.
fn stand(count: usize, width: f32) -> (Vec<f32>, f32) {
    let start = FIRST + BESIDE;
    let others = count.saturating_sub(1);
    let right = |at: usize| width - LAST - (others - 1 - at) as f32 * EACH;
    let ends = if others == 0 { width } else { right(0) - 36.0 };
    let room = ends - start;
    if room >= LEAST {
        let rest = (0..others).map(right);
        return (std::iter::once(FIRST).chain(rest).collect(), room);
    }
    let each = EACH.min((width - FIRST - LAST) / others.max(1) as f32);
    let xs = (0..count).map(|at| FIRST + at as f32 * each).collect();
    (xs, 0.0)
}

#[derive(Default)]
struct Stage {
    walks: Walks,
    clock: Clock,
    talks: Talks,
    pointed: Pointed,
}

/// The row of agents on the message box.
#[derive(IntoElement)]
pub(crate) struct BoxRow {
    /// The one that leads first.
    pub workers: Vec<Worker>,
    pub width: f32,
    pub theme: CecilTheme,
    pub on_stop: OnStop,
}

impl RenderOnce for BoxRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let stage = window.use_keyed_state("message-box-crew", cx, |_, _| Stage::default());
        let still = motion_reduced(cx);
        let runs = !still && window.is_window_active();
        let (xs, room) = stand(self.workers.len(), self.width);
        let placed: Vec<(Worker, f32)> = self.workers.iter().cloned().zip(xs).collect();
        let first = self.workers.first().filter(|_| room > 0.0);
        let (drawn, said, open, due) = stage.update(cx, |stage, _| {
            let beat = stage.clock.beat(runs, crate::motion::now());
            let out = self.width + EACH;
            stage.walks.follow_to(placed, out, beat, still);
            let speaker = first.map(|one| Speaker {
                id: one.id.clone(),
                there: stage.walks.is_there(&one.id, beat),
                part: one.part,
                words: one.words.clone(),
                did: one.did.clone(),
                busy: one.busy,
                saved: None,
                news: false,
            });
            stage.talks.follow(speaker.as_slice(), beat);
            (stage.pointed).keep(|id| self.workers.iter().any(|worker| worker.id == id));
            let drawn = stage.walks.drawn(beat, still);
            let said = stage.talks.said(beat, still);
            let next = (beat + 1..beat + 24).find(|at| {
                stage.walks.drawn(*at, false) != drawn || stage.talks.said(*at, false) != said
            });
            let due = runs.then(|| stage.clock.wait_for(next.unwrap_or(beat + 24)));
            (drawn, said, stage.pointed.open(), due.flatten())
        });
        if let Some(due) = due {
            wake_at(due, window, cx);
        }
        let marks = match (first, said.first()) {
            (Some(one), Some(said)) => bubble(said, room, rgb(one.who.color()).into(), &|text| {
                words_width(text, window)
            }),
            _ => Vec::new(),
        };
        let spoken = self
            .workers
            .iter()
            .map(|one| format!("{}: {}", one.name, one.words))
            .collect::<Vec<_>>()
            .join(". ");
        let points = |spot: Spot, id: &str| {
            let (stage, id) = (stage.clone(), id.to_string());
            move |on: &bool, _: &mut Window, cx: &mut App| {
                stage.update(cx, |stage, cx| {
                    stage.pointed.point(*on, spot, &id);
                    cx.notify();
                });
            }
        };
        // Who has a bubble says it already.
        let silent = (self.workers.iter()).filter(|one| first.is_none_or(|it| it.id != one.id));
        let places: Vec<_> = silent
            .filter_map(|one| {
                let x = drawn.iter().find(|drawn| drawn.id == one.id)?.x;
                let (stage, id) = (stage.clone(), one.id.clone());
                let place = div()
                    .absolute()
                    .left(px(x - 34.0))
                    .top_0()
                    .w(px(68.0))
                    .h_full()
                    .id(SharedString::from(format!("note-box-{}", one.id)))
                    .on_hover(points(Spot::Body, &one.id))
                    .control(
                        Role::Button,
                        format!("{}: {}", one.name, one.words),
                        &self.theme,
                    )
                    .also_by_key(move |_, cx| {
                        stage.update(cx, |stage, cx| {
                            stage.pointed.pick(&id);
                            cx.notify();
                        });
                    });
                Some(place)
            })
            .collect();
        let card = open.and_then(|id| {
            let worker = self.workers.iter().find(|worker| worker.id == id)?;
            let x = drawn.iter().find(|one| one.id == id)?.x;
            // Its seconds go on.
            wake_at(crate::motion::now() + Duration::from_secs(1), window, cx);
            let beside = Beside {
                x,
                width: self.width,
                height: HIGH,
                now_ms: now_ms(),
                pictures: None,
            };
            let hover = points(Spot::Card, &id);
            let on_stop = self.on_stop.clone();
            Some(card(worker, beside, &self.theme, hover, on_stop, window))
        });
        let picture = canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                for one in &drawn {
                    paint(bounds, one, window);
                }
                for mark in &marks {
                    mark.paint(bounds.origin, window, cx);
                }
            },
        );
        div()
            .id("message-box-crew")
            .role(Role::Group)
            .aria_label(spoken)
            .w_full()
            .h(px(HIGH))
            .relative()
            .child(picture.absolute().inset_0())
            .children(places)
            .children(card)
    }
}

/// The bubble beside the first agent, as wide as its words, in at most `room`.
fn bubble(said: &Said, room: f32, color: Hsla, measure: &dyn Fn(&str) -> f32) -> Vec<Mark> {
    let mut marks = Vec::new();
    if said.size < 2 {
        return marks;
    }
    let lines = wrap_in(&said.words, room - TAIL_W - 32.0, measure);
    let widest = lines.iter().map(|line| measure(line)).fold(0.0, f32::max);
    let wide = ((widest + 32.0) / 4.0).ceil() * 4.0;
    let high = 24.0 + (lines.len() as f32 * LINE_H / 4.0).floor() * 4.0;
    let (left, top) = (FIRST + BESIDE + TAIL_W, ((HIGH - high) / 2.0).floor() - 2.0);
    body(&mut marks, (left, top), (wide, high), color);
    side_tail(&mut marks, (left, top + high / 2.0), true, color);
    let first = top + (high - lines.len() as f32 * LINE_H) / 2.0;
    let mut out = said.out;
    for (index, line) in lines.iter().enumerate() {
        let shown: Vec<&str> = line.split_whitespace().take(out).collect();
        out -= shown.len();
        let place = Place::new(
            left + 16.0,
            first + index as f32 * LINE_H,
            wide - 16.0,
            LINE_H,
        );
        marks.push(ink_words(place, shown.join(" "), 16.0));
    }
    marks
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Modifiers, Render, TestAppContext, point};

    use super::*;
    use crate::crew_walk::Helping;
    use crate::crew_walk::tests::worker;
    use crate::motion::MotionPrefs;

    /// The row under 200 points of chat.
    struct Panel {
        workers: Vec<Worker>,
        stopped: Rc<RefCell<Vec<String>>>,
    }

    impl Render for Panel {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            let stopped = self.stopped.clone();
            div().w(px(340.0)).pt(px(200.0)).child(BoxRow {
                workers: self.workers.clone(),
                width: 340.0,
                theme: CecilTheme::dark(),
                on_stop: Rc::new(move |id, _, _| stopped.borrow_mut().push(id)),
            })
        }
    }

    #[gpui::test]
    fn pointing_at_a_helper_shows_its_card_over_the_box_and_stops_it(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(MotionPrefs { reduce: true }));
        let helper = Worker {
            did: "Checking the red word".into(),
            helper: Some(Helping {
                since_ms: now_ms() - 5_000,
                left_ms: None,
                cut_off: false,
            }),
            ..worker("h", 0.0, true)
        };
        let workers = vec![worker("lead", 0.0, true), helper];
        let stopped = Rc::<RefCell<Vec<String>>>::default();
        let panel = Panel {
            workers: workers.clone(),
            stopped: stopped.clone(),
        };
        let (_, cx) = cx.add_window_view(|_, _| panel);
        let (xs, _) = stand(2, 340.0);
        let mut point_at = |x: f32, y: f32| {
            cx.simulate_mouse_move(point(px(x), px(y)), None, Modifiers::default());
            cx.run_until_parked();
            cx.debug_bounds("crew-card-stop")
        };
        assert!(point_at(xs[0], 240.0).is_none(), "it has a bubble");
        let stop = point_at(xs[1], 240.0).expect("the card is open");
        assert!(f32::from(stop.bottom()) < 200.0, "it leaves the row free");
        let (x, y) = (f32::from(stop.center().x), f32::from(stop.center().y));
        assert!(point_at(x, y).is_some(), "it stays under the pointer");
        cx.simulate_click(stop.center(), Modifiers::default());
        assert_eq!(*stopped.borrow(), ["h"]);
    }

    #[test]
    fn everyone_on_the_note_box_is_in_it_and_the_first_has_room_to_talk() {
        for width in [250.0, 340.0, 520.0] {
            for count in 1..6 {
                let (xs, room) = stand(count, width);
                assert_eq!((xs.len(), xs[0]), (count, FIRST));
                assert!(xs.windows(2).all(|two| two[0] < two[1]), "{xs:?}");
                assert!(xs[count - 1] <= width - FIRST, "{width} {xs:?}");
                if let Some(second) = xs.get(1).filter(|_| room > 0.0) {
                    let ends = FIRST + BESIDE + room;
                    assert!(ends <= second - 35.0, "{width} {xs:?}");
                }
            }
        }
        assert!(stand(1, 250.0).1 > 0.0 && stand(2, 340.0).1 > 0.0);
    }
}
