//! The speech bubbles over the agents in the timeline: paper with an edge in the agent's color, in
//! the same whole cells as the characters. `crew_says` says what is in them and where they stand.

use std::sync::Arc;

use cecil_agent::call_work::Tool;
use gpui::{
    App, Bounds, FontWeight, Hsla, Pixels, RenderImage, SharedString, TextRun, Window, hsla, px,
    rgb,
};

use crate::change_view::ChangePair;
use crate::crew_says::{Bubble, Pictures, Said, arrange};
use crate::crew_walk::{Drawn, Worker};
use crate::mascot_art::{Pose, runs};
use crate::mascot_work::Does;
use crate::state::AppState;
use crate::timeline_paint::{Mark, Place};

/// A bubble with its tail, and a little air over it.
pub(super) const HIGH: f32 = 60.0;
const BODY_H: f32 = 52.0;
const CLOSED_H: f32 = 44.0;
pub(super) const TAIL_H: f32 = 12.0;
/// The bubbles' cells, and how thick their edge is.
const CELL: f32 = 4.0;
/// Air between a head and the tail over it.
const AIR: f32 = 4.0;
const WORDS: f32 = 16.0;
const LINE_H: f32 = 18.0;
const PICTURE: (f32, f32) = (64.0, 36.0);
const PAPER: u32 = 0xf3f6fa;
pub(super) const INK: u32 = 0x0c1016;
const NIGHT: u32 = 0x0b0f14;

/// What can stand in one agent's bubble.
#[derive(Clone)]
pub(super) struct BubblePictures {
    /// The part it works on, as it is now.
    now: Option<Arc<RenderImage>>,
    /// Its last change.
    pub change: Option<ChangePair>,
    pub known: Pictures,
    /// The sound at its part, when that is what it works on.
    sound: Vec<f32>,
}

impl BubblePictures {
    pub(super) fn of(state: &AppState, worker: &Worker) -> Self {
        let known = (worker.saved_rev).map_or(Pictures::Never, |rev| {
            crate::crew_pictures::known(state, rev)
        });
        let sound = match worker.tool {
            Tool::Headphones => sound_at(state, worker.at_secs),
            _ => Vec::new(),
        };
        let shot = super::preview_shot_spans(state, None)
            .into_iter()
            .find(|(_, start, end)| worker.at_secs >= *start && worker.at_secs < *end);
        let now = shot.and_then(|(index, start, end)| {
            let id = &state.storyboard[index].id;
            let share = ((worker.at_secs - start) / (end - start).max(0.001)) as f32;
            let place = crate::shot_pictures::place_at(id, share);
            crate::shot_pictures::get(id, place)
        });
        Self {
            now,
            change: (worker.saved_rev).and_then(|rev| crate::crew_pictures::pair(state, rev)),
            known,
            sound,
        }
    }

    fn any(&self, said: &Said) -> bool {
        self.now.is_some()
            || !self.sound.is_empty()
            || (said.change.is_some() && self.change.is_some())
    }
}

/// The loudness of the song around `at`, in as many bars as a bubble's picture has room for.
fn sound_at(state: &AppState, at: f64) -> Vec<f32> {
    const AROUND: f64 = 1.5;
    let bars = (PICTURE.0 / CELL) as usize;
    let song = state.layers.iter().find(|layer| {
        state.lanes.waves.contains_key(&layer.id) && layer.start_secs <= at && layer.end_secs > at
    });
    let Some((song, wave)) = song.and_then(|s| Some((s, state.lanes.waves.get(&s.id)?))) else {
        return Vec::new();
    };
    let length = (song.end_secs - song.start_secs).max(0.001);
    (0..bars)
        .map(|bar| {
            let secs = at - AROUND + 2.0 * AROUND * (bar as f64 + 0.5) / bars as f64;
            let share = (secs - song.start_secs) / length;
            if !(0.0..1.0).contains(&share) {
                return 0.0;
            }
            wave.get((share * wave.len() as f64) as usize)
                .copied()
                .unwrap_or(0.0)
        })
        .collect()
}

/// All bubbles of one drawing, ready to paint.
pub(super) struct Bubbles {
    marks: Vec<Mark>,
    /// Where each agent's bubble is, for the pointer.
    pub places: Vec<(String, Place)>,
}

impl Bubbles {
    pub(super) fn of(
        said: &[Said],
        drawn: &[Drawn],
        workers: &[Worker],
        pictures: &[BubblePictures],
        (width, row_h): (f32, f32),
        hidden: Option<&str>,
        window: &Window,
    ) -> Self {
        // Who talks has a place, a worker and pictures; the three lists are about the same agents.
        let of = |one: &Said| {
            let index = workers.iter().position(|worker| worker.id == one.id)?;
            let x = drawn.iter().find(|drawn| drawn.id == one.id)?.x;
            Some((x, &workers[index], pictures.get(index)?))
        };
        let (said, about): (Vec<Said>, Vec<_>) = (said.iter())
            .filter_map(|one| Some((one.clone(), of(one)?)))
            .unzip();
        let xs: Vec<f32> = about.iter().map(|(x, ..)| *x).collect();
        let pictured: Vec<bool> = (said.iter().zip(&about))
            .map(|(one, (_, _, pictures))| pictures.any(one))
            .collect();
        let measure = |text: &str| words_width(text, window);
        let (mut marks, mut places) = (Vec::new(), Vec::new());
        for bubble in arrange(&said, &xs, &pictured, width, &measure) {
            let (_, worker, pictures) = about[bubble.of];
            let foot = row_h - head(worker) - AIR;
            let place = Place::new(bubble.left, foot - HIGH, bubble.width, HIGH);
            places.push((worker.id.clone(), place));
            // Its card says it all.
            if hidden == Some(worker.id.as_str()) {
                continue;
            }
            let color: Hsla = rgb(worker.who.color()).into();
            draw(&mut marks, &bubble, &said[bubble.of], pictures, foot, color);
        }
        Self { marks, places }
    }

    pub(super) fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        for mark in &self.marks {
            mark.paint(bounds.origin, window, cx);
        }
    }
}

pub(super) fn words_width(text: &str, window: &Window) -> f32 {
    let mut font = window.text_style().font();
    font.weight = FontWeight::BOLD;
    let run = TextRun {
        len: text.len(),
        font,
        color: hsla(0.0, 0.0, 0.0, 1.0),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = (window.text_system()).shape_line(text.to_string().into(), px(WORDS), &[run], None);
    f32::from(line.width())
}

/// How high an agent is while it works, so its bubble stands still over it.
fn head(worker: &Worker) -> f32 {
    let works = runs(Pose::Work(worker.who, Does::Use(worker.tool, 0), false));
    let cells = works.iter().map(|run| run.up + 1).max().unwrap_or(0);
    cells as f32 * worker.who.cell()
}

pub(super) fn cell_box(x: f32, y: f32, w: f32, h: f32, fill: Hsla) -> Mark {
    Mark::Box {
        place: Place::new(x, y, w, h),
        radius: 0.0,
        fill,
        line: None,
    }
}

/// Dark words on paper.
pub(super) fn ink_words(place: Place, text: impl Into<SharedString>, size: f32) -> Mark {
    Mark::Words {
        place,
        text: text.into(),
        size,
        weight: FontWeight::BOLD,
        color: rgb(INK).into(),
    }
}

/// Paper `w` by `h` with an edge, its corners in whole cells.
pub(super) fn body(
    marks: &mut Vec<Mark>,
    (left, top): (f32, f32),
    (w, h): (f32, f32),
    color: Hsla,
) {
    let mut fill = |x: f32, y: f32, w: f32, h: f32, color| {
        marks.push(cell_box(left + x, top + y, w, h, color));
    };
    for (e, color) in [(0.0, color), (CELL, rgb(PAPER).into())] {
        let (w, h) = (w - 2.0 * e, h - 2.0 * e);
        fill(e + 8.0, e, w - 16.0, h, color);
        fill(e + 4.0, e + 4.0, w - 8.0, h - 8.0, color);
        fill(e, e + 8.0, w, h - 16.0, color);
    }
}

/// The tail at the side of a body whose edge is at `edge`, its tip at height `at`. `to_left`: the
/// body stands right of who talks.
pub(super) fn side_tail(marks: &mut Vec<Mark>, (edge, at): (f32, f32), to_left: bool, color: Hsla) {
    let paper: Hsla = rgb(PAPER).into();
    let mut cell = |out: f32, wide: f32, high: f32, color| {
        let x = if to_left {
            edge - out - wide
        } else {
            edge + out
        };
        marks.push(cell_box(x, at - high / 2.0, wide, high, color));
    };
    for (step, high) in [20.0, 12.0, 4.0].into_iter().enumerate() {
        cell(step as f32 * CELL, CELL, high, color);
    }
    cell(-CELL, 2.0 * CELL, 12.0, paper);
    cell(CELL, CELL, CELL, paper);
}

/// The empty bubble: a body `w` by `h` whose tail ends at `foot`, `tail` from its left end.
pub(super) fn shape(
    marks: &mut Vec<Mark>,
    (left, foot): (f32, f32),
    (w, h): (f32, f32),
    tail: f32,
    color: Hsla,
) {
    let paper: Hsla = rgb(PAPER).into();
    let top = foot - TAIL_H - h;
    body(marks, (left, top), (w, h), color);
    let mut fill = |x: f32, y: f32, w: f32, h: f32, color| {
        marks.push(cell_box(left + x, top + y, w, h, color));
    };
    for (step, wide) in [20.0, 12.0, 4.0].into_iter().enumerate() {
        fill(tail - wide / 2.0, h + step as f32 * CELL, wide, CELL, color);
    }
    fill(tail - 6.0, h - CELL, 12.0, 2.0 * CELL, paper);
    fill(tail - 2.0, h + CELL, 4.0, CELL, paper);
}

fn draw(
    marks: &mut Vec<Mark>,
    bubble: &Bubble,
    said: &Said,
    pictures: &BubblePictures,
    foot: f32,
    color: Hsla,
) {
    let open = !bubble.lines.is_empty();
    let body_h = if open { BODY_H } else { CLOSED_H };
    // It pops open around its tail, in whole cells.
    let grown = match said.size {
        0 => 0.45,
        1 => 0.8,
        _ => 1.0,
    };
    let cells = |v: f32| (v / CELL).round() * CELL;
    if grown < 1.0 {
        let (w, tail) = (cells(bubble.width * grown), cells(bubble.tail * grown));
        let left = bubble.left + bubble.tail - tail;
        let size = (w, cells(body_h * grown).max(24.0));
        shape(marks, (left, foot), size, tail, color);
        return;
    }
    let (left, tail) = (bubble.left, bubble.tail);
    shape(marks, (left, foot), (bubble.width, body_h), tail, color);
    let top = foot - TAIL_H - body_h;
    let mut start = 16.0;
    if pictures.any(said) {
        start = 8.0 + PICTURE.0 + 10.0;
        // Closed, the picture is smaller, inside the edge.
        let size = if open { PICTURE } else { (56.0, 28.0) };
        let place = Place::new(left + 8.0, top + 8.0, size.0, size.1);
        picture(marks, place, said.change, pictures, color);
    }
    let first = top + (body_h - bubble.lines.len() as f32 * LINE_H) / 2.0;
    let mut out = said.out;
    for (index, line) in bubble.lines.iter().enumerate() {
        let shown: Vec<&str> = line.split_whitespace().take(out).collect();
        out -= shown.len();
        let y = first + index as f32 * LINE_H;
        let place = Place::new(left + start, y, bubble.width - start, LINE_H);
        marks.push(ink_words(place, shown.join(" "), WORDS));
    }
    if said.done && open {
        // A small sign on the edge, away from the tail.
        let x = if tail < bubble.width / 2.0 {
            bubble.width - 64.0
        } else {
            12.0
        };
        let (x, y) = (left + x, top + body_h - CELL);
        marks.push(cell_box(x, y, 52.0, 12.0, color));
        marks.push(cell_box(x + CELL, y, 44.0, 16.0, color));
        marks.push(ink_words(
            Place::new(x + 11.0, y - 1.0, 40.0, 15.0),
            "Done",
            14.0,
        ));
    }
}

/// The picture: the change wiping in, the sound, or the part as it is.
pub(super) fn picture(
    marks: &mut Vec<Mark>,
    place: Place,
    change: Option<(u64, f32)>,
    pictures: &BubblePictures,
    color: Hsla,
) {
    let Place { x, y, w, h } = place;
    let mut show = |image: &Arc<RenderImage>, within: Place| {
        marks.push(Mark::Picture {
            place,
            within,
            round: (0.0, 0.0),
            image: image.clone(),
        });
    };
    if let (Some((_, part)), Some(pair)) = (change, &pictures.change) {
        let seen = (w * part).round();
        show(&pair.before, place);
        if seen > 0.0 {
            show(&pair.after, Place::new(x, y, seen, h));
        }
        if part > 0.0 && part < 1.0 {
            marks.push(cell_box(x + seen, y, 2.0, h, rgb(0xffffff).into()));
        }
    } else if !pictures.sound.is_empty() {
        marks.push(cell_box(x, y, w, h, rgb(NIGHT).into()));
        // As many bars as fit, each on whole points.
        let each = (w / pictures.sound.len() as f32).floor().max(CELL);
        for (bar, level) in pictures.sound.iter().take((w / each) as usize).enumerate() {
            let tall = (level * (h - 4.0)).max(2.0);
            let bar_x = x + 1.0 + bar as f32 * each;
            let wide = (each / 2.0).floor();
            marks.push(cell_box(bar_x, y + (h - tall) / 2.0, wide, tall, color));
        }
    } else if let Some(now) = &pictures.now {
        show(now, place);
    }
}
