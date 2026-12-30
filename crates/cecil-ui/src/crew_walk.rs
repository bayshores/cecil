//! Where each agent at work stands under the film, and how it gets there. Plain time to place:
//! 12 drawings a second, whole steps, and nothing changes between two drawings.

use std::collections::HashMap;
use std::time::Duration;

use cecil_agent::call_work::Tool;

use crate::mascot_work::{Does, Who};

/// Points a character walks in one drawing.
const STEP: f32 = 32.0;
/// The room between the middles of two characters: one's tool never covers the other.
const APART: f32 = 116.0;
/// Drawings a character needs to stop before it works.
const STOPS: u64 = 2;
/// Drawings it uses its tool for at least: most calls are over before it is there.
const USES: u64 = 24;
/// Drawings between two that come in at once.
const AFTER: u64 = 5;

/// How long the way out takes for the one farthest from it.
pub(crate) fn way_out(workers: &[Worker], view: View) -> Duration {
    let first = places(workers, view).first().map_or(0.0, |(_, x)| *x);
    let drawings = ((view.width + APART - first) / STEP).ceil() as u64;
    Duration::from_millis(drawings * 1000 / 12)
}

/// What only an agent has that another agent started.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Helping {
    /// When it began, in Unix milliseconds.
    pub since_ms: i64,
    /// When it was done; `None` while it works, and then it can be stopped.
    pub left_ms: Option<i64>,
    /// It ended before its job was done.
    pub cut_off: bool,
}

/// An agent the timeline has a place for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Worker {
    pub id: String,
    pub who: Who,
    /// The middle of the part its last call names, in seconds of the film.
    pub at_secs: f64,
    /// Where that part starts and ends.
    pub part: (f64, f64),
    pub tool: Tool,
    /// Its call runs, or just ended. Between two calls it stands and thinks.
    pub busy: bool,
    /// It has not called for a long time: it sits down.
    pub quiet: bool,
    /// What it says now, and what it said about its last call.
    pub words: String,
    pub did: String,
    /// The version of the video its last edit made, and whether that was a moment ago.
    pub saved_rev: Option<u64>,
    pub news: bool,
    pub helper: Option<Helping>,
    /// What the person wrote to it, until it has read that.
    pub note: Option<String>,
    /// What it is called: its job, else its app.
    pub name: String,
}

/// The part of the film in view: its first second, its seconds and its width in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct View {
    pub start: f64,
    pub seconds: f64,
    pub width: f32,
}

impl View {
    fn x(self, secs: f64) -> f32 {
        ((secs - self.start) / self.seconds.max(0.001)) as f32 * self.width
    }
}

/// One drawing of one agent.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Drawn {
    pub id: String,
    pub who: Who,
    /// Its middle, in points from the left of the track.
    pub x: f32,
    pub to_left: bool,
    pub does: Does,
}

#[derive(Clone, Debug)]
struct Walk {
    worker: Worker,
    from: f32,
    to: f32,
    /// The drawing it set off at.
    since: u64,
    /// The drawing its tool rests at.
    uses_until: u64,
    /// It is done and walks out of the picture.
    leaves: bool,
}

impl Walk {
    /// Drawings the way takes.
    fn takes(&self) -> u64 {
        ((self.to - self.from).abs() / STEP).ceil() as u64
    }

    fn x(&self, beat: u64) -> f32 {
        let gone = beat.saturating_sub(self.since) as f32 * STEP;
        let way = self.to - self.from;
        self.from + way.signum() * gone.min(way.abs())
    }

    fn does(&self, beat: u64) -> Does {
        let (at, takes) = (beat.saturating_sub(self.since), self.takes());
        if at < takes {
            return [Does::StepA, Does::Pass, Does::StepB, Does::Pass][(beat % 4) as usize];
        }
        let at = at - takes;
        if takes > 0 && at < STOPS {
            return Does::Crouch;
        }
        if self.worker.busy || beat < self.uses_until {
            // A stroke is held for a few drawings, like the drawn figures.
            let stroke = [1, 1, 1, 1, 2, 0, 0, 0][(at % 8) as usize];
            Does::Use(self.worker.tool, stroke)
        } else if self.worker.quiet {
            Does::Sit
        } else if at % 24 == 23 {
            Does::Shut
        } else {
            Does::Stand
        }
    }
}

/// Every agent under the film, by its id.
#[derive(Clone, Debug, Default)]
pub(crate) struct Walks {
    walks: HashMap<String, Walk>,
}

impl Walks {
    /// Takes in who works where. With `still` everyone is at its place at once.
    pub(crate) fn follow(&mut self, workers: &[Worker], view: View, beat: u64, still: bool) {
        self.follow_to(places(workers, view), view.width + APART, beat, still);
    }

    /// The same for places that are known, from left to right. Everyone comes from `out`.
    pub(crate) fn follow_to(
        &mut self,
        placed: Vec<(Worker, f32)>,
        out: f32,
        beat: u64,
        still: bool,
    ) {
        let here: Vec<String> = placed.iter().map(|(one, _)| one.id.clone()).collect();
        let mut came = 0;
        // The one with the longest way goes in first.
        for (worker, to) in placed {
            let known = self.walks.contains_key(&worker.id);
            let new = || Walk {
                worker: worker.clone(),
                from: out,
                to: out,
                since: beat,
                uses_until: 0,
                leaves: false,
            };
            let walk = self.walks.entry(worker.id.clone()).or_insert_with(new);
            if walk.to != to {
                (walk.from, walk.to, walk.since) = (walk.x(beat), to, beat);
            }
            if !known {
                walk.since = beat + came * AFTER;
                came += 1;
            }
            if worker.busy {
                walk.uses_until = walk.since + walk.takes() + STOPS + USES;
            }
            walk.leaves = false;
            walk.worker = worker;
        }
        for (id, walk) in &mut self.walks {
            if !walk.leaves && !here.contains(id) {
                (walk.from, walk.to, walk.since) = (walk.x(beat), out, beat);
                walk.leaves = true;
            }
            if still {
                walk.from = walk.to;
            }
        }
        self.walks
            .retain(|_, walk| !walk.leaves || beat < walk.since + walk.takes());
    }

    /// It stands at its part.
    pub(crate) fn is_there(&self, id: &str, beat: u64) -> bool {
        (self.walks.get(id)).is_some_and(|walk| !walk.leaves && walk.x(beat) == walk.to)
    }

    /// Everyone's drawing at `beat`, from left to right.
    pub(crate) fn drawn(&self, beat: u64, still: bool) -> Vec<Drawn> {
        let mut all: Vec<Drawn> = (self.walks.iter())
            .map(|(id, walk)| Drawn {
                id: id.clone(),
                who: walk.worker.who,
                x: walk.x(beat),
                to_left: walk.to < walk.from && walk.x(beat) != walk.to,
                does: match (still, walk.worker.busy) {
                    (true, true) => Does::Use(walk.worker.tool, 0),
                    (true, false) => Does::Stand,
                    _ => walk.does(beat),
                },
            })
            .collect();
        all.sort_by(|a, b| a.x.total_cmp(&b.x).then_with(|| a.id.cmp(&b.id)));
        all
    }

    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.walks.is_empty()
    }
}

/// Each worker's middle: at its part, inside the track, and beside another at the same part.
fn places(workers: &[Worker], view: View) -> Vec<(Worker, f32)> {
    let apart = APART.min(view.width / workers.len().max(1) as f32);
    let edge = apart / 2.0;
    let last = (view.width - edge).max(edge);
    let mut placed: Vec<(Worker, f32)> = (workers.iter())
        .map(|worker| (worker.clone(), view.x(worker.at_secs).clamp(edge, last)))
        .collect();
    placed.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.id.cmp(&b.0.id)));
    let mut least = edge;
    for (_, x) in &mut placed {
        *x = x.max(least);
        least = *x + apart;
    }
    // What was pushed past the right end moves back, with its neighbors.
    let mut most = last;
    for (_, x) in placed.iter_mut().rev() {
        *x = x.min(most).round();
        most = *x - apart;
    }
    placed
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const VIEW: View = View {
        start: 0.0,
        seconds: 10.0,
        width: 1000.0,
    };

    pub(crate) fn worker(id: &str, at_secs: f64, busy: bool) -> Worker {
        Worker {
            helper: None,
            note: None,
            id: id.into(),
            who: Who::Claude,
            at_secs,
            part: (at_secs, at_secs),
            tool: Tool::Hammer,
            busy,
            quiet: false,
            words: String::new(),
            did: String::new(),
            saved_rev: None,
            news: false,
            name: String::new(),
        }
    }

    #[test]
    fn it_walks_to_the_part_of_its_call_works_there_and_walks_on() {
        let mut walks = Walks::default();
        walks.follow(&[worker("a", 5.0, true)], VIEW, 0, false);
        let at = |walks: &Walks, beat| walks.drawn(beat, false).remove(0);
        assert!(at(&walks, 0).x > 1000.0 && at(&walks, 0).to_left);
        assert!(matches!(
            at(&walks, 4).does,
            Does::StepA | Does::StepB | Does::Pass
        ));
        let there = at(&walks, 30);
        assert_eq!((there.x, there.to_left), (500.0, false));
        assert!(matches!(there.does, Does::Use(Tool::Hammer, _)));

        // It thinks: the tool rests, and it stays where it is.
        walks.follow(&[worker("a", 5.0, false)], VIEW, 31, false);
        assert_eq!(
            (at(&walks, 70).x, at(&walks, 70).does),
            (500.0, Does::Stand)
        );
        let long = Worker {
            quiet: true,
            ..worker("a", 5.0, false)
        };
        walks.follow(&[long], VIEW, 71, false);
        assert_eq!(at(&walks, 71).does, Does::Sit);
        // The next part: straight there, not by the way it came in.
        walks.follow(&[worker("a", 8.0, true)], VIEW, 80, false);
        assert_eq!(at(&walks, 80).x, 500.0);
        assert!(at(&walks, 83).x > 500.0 && !at(&walks, 83).to_left);
        assert_eq!(at(&walks, 100).x, 800.0);
        // Done: it walks out and is gone.
        walks.follow(&[], VIEW, 101, false);
        assert!(!walks.is_empty());
        walks.follow(&[], VIEW, 130, false);
        assert!(walks.is_empty());
    }

    #[test]
    fn nobody_stands_on_another_or_outside() {
        let four = ["a", "b", "c", "d"].map(|id| worker(id, 9.9, true));
        for width in [420.0, 1000.0] {
            let xs: Vec<f32> = (places(&four, View { width, ..VIEW }).iter())
                .map(|(_, x)| *x)
                .collect();
            let apart = APART.min(width / 4.0) - 1.0;
            assert!(
                xs.windows(2).all(|pair| pair[1] - pair[0] >= apart),
                "{xs:?}"
            );
            assert!(xs[0] >= 0.0 && xs[3] <= width, "{xs:?}");
            // The way out is as long as the first one's walk: no empty row after it.
            let way = (width + APART - xs[0]) / STEP / 12.0;
            let took = way_out(&four, View { width, ..VIEW }).as_secs_f32();
            assert!((took - way).abs() < 0.1, "{took} {way}");
        }
    }

    #[test]
    fn a_short_call_is_seen_and_two_that_come_at_once_keep_apart() {
        let mut walks = Walks::default();
        let both = |busy| [worker("a", 2.0, busy), worker("b", 8.0, busy)];
        walks.follow(&both(true), VIEW, 0, false);
        // Both calls are over long before anyone is there.
        walks.follow(&both(false), VIEW, 2, false);
        for beat in 6..60 {
            let drawn = walks.drawn(beat, false);
            assert!(drawn[1].x - drawn[0].x >= 80.0, "{beat}: {drawn:?}");
        }
        let uses = |beat| matches!(walks.drawn(beat, false)[0].does, Does::Use(..));
        assert!(uses(40) && !uses(80));
    }

    #[test]
    fn with_less_motion_it_is_simply_there() {
        let mut walks = Walks::default();
        walks.follow(&[worker("a", 5.0, true)], VIEW, 0, true);
        let first = walks.drawn(0, true);
        assert_eq!(
            (first[0].x, first[0].does),
            (500.0, Does::Use(Tool::Hammer, 0))
        );
        assert_eq!(first, walks.drawn(9, true));
        walks.follow(&[], VIEW, 1, true);
        assert!(walks.is_empty());
    }
}
