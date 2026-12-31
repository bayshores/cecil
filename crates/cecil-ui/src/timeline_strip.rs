//! What the person wrote to a helper, as a strip of paper: it falls into the row, slides to the
//! helper and lies folded beside it until the helper has read it. Then the helper picks it up.

use std::collections::HashMap;

use cecil_agent::call_work::Tool;
use gpui::{Hsla, Window, rgb};

use super::says::{INK, cell_box, ink_words, words_width};
use crate::crew_walk::{Drawn, Worker};
use crate::mascot_work::Does;
use crate::timeline_paint::{Mark, Place};

/// Drawings it takes from the shots to the ground, and points it slides in one drawing.
const FALLS: u64 = 4;
const SLIDES: f32 = 64.0;
/// Where it comes in: under the message box, as a share of the row.
const FROM: f32 = 0.75;
/// Drawings the helper bends down for it, and then holds it.
const BENDS: u64 = 2;
const HOLDS: u64 = 18;
/// From the middle of the helper to the middle of the folded paper.
const BESIDE: f32 = 47.0;
/// The most letters on it.
const LETTERS: usize = 32;
const PAPER: u32 = 0xf3f6fa;

#[derive(Clone, Debug)]
struct Strip {
    words: String,
    since: u64,
    /// It lies beside its helper, and goes where that goes.
    there: bool,
    /// The drawing the helper bends down at.
    picked: Option<u64>,
}

impl Strip {
    /// The drawing it is there at, when it has to go from `from` to `to`.
    fn lands(&self, from: f32, to: f32) -> u64 {
        self.since + FALLS + ((to - from).abs() / SLIDES).ceil() as u64
    }
}

/// One drawing of one strip.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct StripDrawn {
    /// Its middle, and how far it is on its way down, 0 to 1.
    x: f32,
    down: f32,
    /// The words on it; `None` once it is folded.
    words: Option<String>,
}

/// The strips on their way or waiting, by helper.
#[derive(Clone, Debug, Default)]
pub(super) struct Strips {
    strips: HashMap<String, Strip>,
}

impl Strips {
    pub(super) fn follow(
        &mut self,
        workers: &[Worker],
        drawn: &[Drawn],
        width: f32,
        beat: u64,
        still: bool,
    ) {
        for worker in workers {
            let known = self.strips.get(&worker.id);
            let new = known.is_none_or(|strip| strip.picked.is_some());
            if let Some(note) = worker.note.as_ref().filter(|_| new) {
                let strip = Strip {
                    words: short(note),
                    since: beat,
                    there: false,
                    picked: None,
                };
                self.strips.insert(worker.id.clone(), strip);
            }
        }
        self.strips.retain(|id, strip| {
            let Some(worker) = workers.iter().find(|worker| worker.id == *id) else {
                return false;
            };
            // One that ended without reading it leaves it to the agent that leads.
            let ended = (worker.helper.as_ref()).is_none_or(|helper| helper.left_ms.is_some());
            if ended && strip.picked.is_none() {
                return false;
            }
            if let Some(one) = drawn.iter().find(|one| one.id == *id) {
                strip.there |= still || beat >= strip.lands(width * FROM, one.x - BESIDE);
            }
            if worker.note.is_none() && strip.there && strip.picked.is_none() {
                strip.picked = Some(beat);
            }
            let read = strip
                .picked
                .is_some_and(|at| still || beat >= at + BENDS + HOLDS);
            !read
        });
    }

    /// The strips at `beat`. Who picks one up does that instead of its work.
    pub(super) fn draw(&self, drawn: &mut [Drawn], width: f32, beat: u64) -> Vec<StripDrawn> {
        let mut all = Vec::new();
        for one in drawn {
            let Some(strip) = self.strips.get(&one.id) else {
                continue;
            };
            let (from, to) = (width * FROM, one.x - BESIDE);
            if let Some(at) = strip.picked.filter(|_| one.x == one.x.round()) {
                match beat.saturating_sub(at) {
                    bent if bent < BENDS => one.does = Does::Crouch,
                    held if held < BENDS + HOLDS => {
                        one.does = Does::Use(Tool::Paper, 0);
                        continue;
                    }
                    _ => continue,
                }
            }
            let gone = beat.saturating_sub(strip.since);
            let there = strip.there || beat >= strip.lands(from, to);
            let slid = gone.saturating_sub(FALLS) as f32 * SLIDES;
            all.push(StripDrawn {
                x: match there {
                    true => to,
                    false => from + (to - from).signum() * slid.min((to - from).abs()),
                },
                down: if there {
                    1.0
                } else {
                    (gone as f32 / FALLS as f32).min(1.0)
                },
                words: (!there).then(|| strip.words.clone()),
            });
        }
        all
    }
}

/// The start of a message, on one line.
fn short(note: &str) -> String {
    let line = note.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= LETTERS {
        return line;
    }
    let cut: String = line.chars().take(LETTERS - 3).collect();
    format!("{}...", cut.trim_end())
}

/// The strip in a row `row_h` high, its corners in whole cells.
pub(super) fn marks(one: &StripDrawn, row_h: f32, window: &Window) -> Vec<Mark> {
    let paper: Hsla = rgb(PAPER).into();
    let Some(words) = &one.words else {
        let (left, top) = ((one.x - 10.0).round(), row_h - 16.0);
        return vec![
            cell_box(left, top, 20.0, 16.0, paper),
            cell_box(left + 4.0, top + 4.0, 12.0, 2.0, rgb(INK).into()),
            cell_box(left + 4.0, top + 10.0, 8.0, 2.0, rgb(INK).into()),
        ];
    };
    let w = ((words_width(words, window) + 24.0) / 4.0).ceil() * 4.0;
    let (left, top) = (
        ((one.x - w / 2.0) / 4.0).round() * 4.0,
        ((row_h * one.down - 28.0) / 4.0).round() * 4.0,
    );
    vec![
        cell_box(left, top + 4.0, w, 20.0, paper),
        cell_box(left + 4.0, top, w - 8.0, 28.0, paper),
        ink_words(
            Place::new(left + 12.0, top + 4.0, w - 16.0, 20.0),
            words.clone(),
            16.0,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crew_walk::{Helping, View, Walks};

    #[test]
    fn a_strip_waits_beside_its_helper_until_the_helper_read_it() {
        let mut worker = crate::crew_walk::tests::worker("a", 2.0, false);
        let helping = |left_ms| Helping {
            since_ms: 0,
            left_ms,
            cut_off: false,
        };
        (worker.helper, worker.note) = (Some(helping(None)), Some("make  the\nlamp blue".into()));
        let view = View {
            start: 0.0,
            seconds: 10.0,
            width: 1000.0,
        };
        let (mut walks, mut strips) = (Walks::default(), Strips::default());
        let mut at = |worker: &Worker, beat| {
            let workers = std::slice::from_ref(worker);
            walks.follow(workers, view, beat, false);
            let mut drawn = walks.drawn(beat, false);
            strips.follow(workers, &drawn, view.width, beat, false);
            let paper = strips.draw(&mut drawn, view.width, beat).pop();
            (paper, drawn[0].does)
        };
        let note = worker.note.take();
        assert_eq!(at(&worker, 0).0, None);
        worker.note = note;
        let first = at(&worker, 40).0.expect("it falls");
        assert_eq!((first.x, first.down), (750.0, 0.0));
        assert_eq!(first.words.as_deref(), Some("make the lamp blue"));
        let slides = at(&worker, 47).0.expect("it slides");
        assert!(slides.x < 750.0 && slides.down == 1.0 && slides.words.is_some());
        for beat in [80, 200] {
            let waits = at(&worker, beat).0.expect("it waits");
            assert_eq!((waits.x, waits.words), (200.0 - BESIDE, None));
        }
        worker.note = None;
        assert_eq!(at(&worker, 201).1, Does::Crouch);
        let (paper, does) = at(&worker, 201 + BENDS);
        assert_eq!((paper, does), (None, Does::Use(Tool::Paper, 0)));
        assert_ne!(at(&worker, 201 + BENDS + HOLDS).1, does, "back to work");
        // One that ends before it reads has nothing to pick up.
        worker.note = Some("slower".into());
        at(&worker, 300);
        (worker.helper, worker.note) = (Some(helping(Some(1))), None);
        assert_eq!(at(&worker, 340).0, None);
    }
}
