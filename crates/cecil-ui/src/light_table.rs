//! The light table: what the agent draws, as sheets of paper on the big picture. This says where
//! every sheet lies at a moment and how much of its picture is revealed; `light_table.wgsl` paints it.
//! A click looks for its sheet with the same places. How the window uses it is in `shell_making.rs`.
//!
//! Times are seconds of the table's own clock. Nothing here waits or draws: a table that lies still
//! gives the same rows again, so nothing is painted.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use cecil_agent::making::{Try, Work};
use cecil_ops::{OperationContext, apply_operations};
use cecil_schema::{Document, create_document};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Sheets on the table; a movement may have more drawings, and plays them all.
pub const MOST_SHEETS: usize = 6;
const LAND: f64 = 0.42;
/// The empty paper is seen for a moment before the lines come.
const BEFORE_LINES: f64 = 0.28;
/// Seconds for the lines, and again for the paint.
const REVEAL: f64 = 1.2;
/// `drawn` of a sheet whose picture is all there.
const DONE: f64 = 2.1;
/// Seconds a movement plays before it rests.
const PLAYS_FOR: f64 = 6.0;
const FAN: f64 = 0.8;
/// How near the camera is at rest, and with a picture that fills the frame.
const REST_ZOOM: f64 = 0.93;
const FULL_ZOOM: f64 = 1.26;
const FULL_DOWN: f64 = 27.0;
/// Picture's share of the canvas, and the paper's margins around it (units of a 1080 canvas).
const PICTURE: f64 = 0.833_333_3;
const MARGIN: (f64, f64) = (38.0, 62.0);

const LIST: &str = "sheets";
const CODE: &str = include_str!("light_table.wgsl");

/// Where a sheet lies: its middle from the middle of the canvas, its turn, its size, and how far it
/// is over the table.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pose {
    x: f64,
    y: f64,
    turn: f64,
    big: f64,
    up: f64,
}

fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

impl Pose {
    fn toward(self, to: Self, t: f64) -> Self {
        Self {
            x: mix(self.x, to.x, t),
            y: mix(self.y, to.y, t),
            turn: mix(self.turn, to.turn, t),
            big: mix(self.big, to.big, t),
            up: mix(self.up, to.up, t),
        }
    }
}

/// A way from one place to the next.
#[derive(Clone, Copy, Debug)]
struct Glide {
    from: Pose,
    to: Pose,
    start: f64,
    takes: f64,
    /// It is taken up from the table on its way.
    lifts: bool,
}

impl Glide {
    fn at(&self, t: f64) -> Pose {
        // With reduced motion a move takes no time: the sheet is there at once.
        let share = if self.takes > 0.0 {
            ((t - self.start) / self.takes).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let mut pose = self.from.toward(self.to, 1.0 - (1.0 - share).powi(4));
        if self.lifts {
            let over = (share * std::f64::consts::PI).sin();
            pose.up += over;
            pose.big += 0.1 * over;
        }
        pose
    }

    fn ends(&self) -> f64 {
        self.start + self.takes
    }
}

struct Sheet {
    /// None: the picture is still being drawn.
    made: Option<Try>,
    /// When its lines begin.
    lines_at: f64,
    /// Its place in the pile, for a tidy mess that stays the same.
    lies: u64,
    glide: Glide,
}

impl Sheet {
    fn drawn(&self, t: f64) -> f64 {
        match self.made {
            Some(_) => ((t - self.lines_at) / REVEAL).clamp(0.0, DONE),
            None => 0.0,
        }
    }

    fn revealed_at(&self) -> f64 {
        match self.made {
            Some(_) => self.lines_at + REVEAL * DONE,
            None => self.glide.ends(),
        }
    }
}

/// What the person can do with the table now.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableShows {
    /// What is drawn, and which one lies on top: "The rider, drawing 3".
    pub name: String,
    /// Finished drawings on the table.
    pub drawings: usize,
    pub fanned: bool,
    /// While they are spread out: the name of each, and a spot on it that no other one covers
    /// (thousandths of the canvas).
    pub spots: Vec<(String, u16, u16)>,
    /// An older drawing the person took back to the front, by its name in the project.
    pub picked: Option<String>,
}

#[derive(Default)]
pub struct LightTable {
    name: String,
    plays: Option<f64>,
    /// Every drawing of a movement, in order.
    movement: Vec<Try>,
    sheets: Vec<Sheet>,
    laid: u64,
    flips_from: Option<f64>,
    fanned: bool,
    spots: Vec<(String, u16, u16)>,
    canvas: (u32, u32),
    picked: bool,
    still: bool,
    /// The document without the rows of this moment, and the pictures and shape it was made for.
    base: Option<(Vec<PathBuf>, (u32, u32), Document)>,
    shown: Option<(Vec<Vec<f64>>, Arc<Document>)>,
}

/// A number from -0.5 to 0.5 that belongs to `seed`.
fn chance(seed: u64, salt: u64) -> f64 {
    let mixed = (seed.wrapping_mul(31) + salt).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (mixed >> 40) as f64 / f64::from(1_u32 << 24) - 0.5
}

/// A canvas in units of a 1080 one, and the pixels of a unit.
fn units((w, h): (u32, u32)) -> (f64, f64, f64) {
    let unit = f64::from(w.min(h)).max(1.0) / 1080.0;
    (f64::from(w) / unit, f64::from(h) / unit, unit)
}

/// Where a sheet of the pile lies.
fn pile(lies: u64) -> Pose {
    Pose {
        x: chance(lies, 1) * 46.0,
        y: chance(lies, 2) * 26.0,
        turn: chance(lies, 3) * 0.075,
        big: 1.0,
        up: 0.0,
    }
}

impl LightTable {
    /// Brings the table up to date with what the agent makes. As the table is laid, what was made
    /// up to `seen` (in milliseconds) lies there already. `still` is reduced motion.
    pub fn follow(&mut self, work: &Work, seen: u64, canvas: (u32, u32), t: f64, still: bool) {
        self.still = still;
        self.canvas = canvas;
        let known = work.name == self.name && work.plays.is_some() == self.plays.is_some();
        let opens = !known;
        if opens {
            *self = Self {
                name: work.name.clone(),
                still,
                canvas,
                ..Self::default()
            };
        }
        self.plays = work.plays;
        let last = work.tries.len().saturating_sub(MOST_SHEETS);
        let mut landed = false;
        for made in &work.tries[last..] {
            let there = (self.sheets.iter()).any(|sheet| {
                sheet
                    .made
                    .as_ref()
                    .is_some_and(|m| m.picture == made.picture)
            });
            if there {
                continue;
            }
            // The empty sheet that waited gets the first picture that is done.
            if let Some(waits) = self.sheets.iter_mut().find(|sheet| sheet.made.is_none()) {
                waits.made = Some(made.clone());
                waits.lines_at = t.max(waits.glide.ends());
            } else {
                let old = opens && made.at <= seen;
                // One sheet after the other, when several are new.
                let after = if old { t } else { t.max(self.landed_until()) };
                self.lay(Some(made.clone()), after, old);
                landed |= !old;
                continue;
            }
            landed = true;
        }
        self.movement = match work.plays {
            Some(_) => work.tries.clone(),
            None => Vec::new(),
        };
        if work.under_way == 0 {
            self.sheets.retain(|sheet| sheet.made.is_some());
        } else if self.sheets.iter().all(|sheet| sheet.made.is_some()) {
            // It lands once the picture before it has been seen.
            let after = self.busy_until().max(t);
            self.lay(None, after, false);
            landed = true;
        }
        let over = self.sheets.len().saturating_sub(MOST_SHEETS);
        self.sheets.drain(..over);
        if landed {
            self.picked = false;
            if self.fanned {
                self.fan(false, t);
            }
        }
        if work.plays.is_some() && self.movement.len() > 1 && (landed || opens) {
            let revealed = self.sheets.iter().filter(|s| s.made.is_some());
            let from = revealed.map(Sheet::revealed_at).fold(t, f64::max) + 0.3;
            self.flips_from = Some(from);
            // The next empty sheet waits until the movement was played.
            if let Some(waits) = self.sheets.iter_mut().find(|sheet| sheet.made.is_none()) {
                waits.glide.start = waits.glide.start.max(from + PLAYS_FOR);
            }
        }
    }

    fn lay(&mut self, made: Option<Try>, t: f64, there_already: bool) {
        self.laid += 1;
        let to = pile(self.laid);
        let side = if self.laid % 2 == 1 { 1.0 } else { -1.0 };
        let from = Pose {
            x: 1500.0 * side,
            y: 900.0,
            turn: -0.6 * side,
            big: 1.25,
            up: 1.0,
        };
        let done = there_already || self.still;
        self.sheets.push(Sheet {
            made,
            lines_at: if done {
                f64::MIN / 4.0
            } else {
                t + BEFORE_LINES
            },
            lies: self.laid,
            glide: Glide {
                from: if done { to } else { from },
                to,
                start: t,
                takes: if done { 0.0 } else { LAND },
                lifts: false,
            },
        });
    }

    /// Spreads the sheets out side by side, or puts them on one pile again.
    pub fn fan(&mut self, out: bool, t: f64) {
        self.fanned = out;
        self.flips_from = None;
        let (w, h, unit) = units(self.canvas);
        // A tall video has less room beside the middle.
        let room = w / 1920.0;
        self.spots.clear();
        let count = self.sheets.len() as f64;
        // Few sheets are large and lie side by side, many overlap.
        let big = (0.60 - 0.03 * count).clamp(0.42, 0.54);
        let step = ((960.0 - 870.0 * big) * 2.0 / (count - 1.0).max(1.0)).min(1800.0 * big);
        for (index, sheet) in self.sheets.iter_mut().enumerate() {
            let aside = index as f64 - (count - 1.0) * 0.5;
            let turn = aside * 0.155;
            let to = if out {
                Pose {
                    x: aside * step * room,
                    y: (1500.0 - turn.cos() * 1560.0) * room,
                    turn: turn * 0.8,
                    big,
                    up: 0.0,
                }
            } else {
                pile(sheet.lies)
            };
            if let Some(made) = sheet.made.as_ref().filter(|_| out) {
                let (sin, cos) = to.turn.sin_cos();
                let (dx, dy) = (-0.3 * w * to.big, -0.25 * h * to.big);
                let zoom = REST_ZOOM * unit;
                let across = 0.5 + (to.x + dx * cos - dy * sin) * zoom / f64::from(self.canvas.0);
                let down = 0.5 + (to.y + dx * sin + dy * cos) * zoom / f64::from(self.canvas.1);
                let share = |x: f64| (x.clamp(0.0, 1.0) * 1000.0).round() as u16;
                let name = format!("Drawing {}", made.number);
                self.spots.push((name, share(across), share(down)));
            }
            sheet.glide = Glide {
                from: sheet.glide.at(t),
                to,
                start: if self.still {
                    t
                } else {
                    t + 0.05 * index as f64
                },
                takes: if self.still { 0.0 } else { FAN },
                lifts: false,
            };
        }
    }

    /// The person clicked at `at` (0 to 1 of the canvas). True: a sheet was there and comes to
    /// the front, and the others go back to the pile.
    pub fn take(&mut self, at: (f64, f64), t: f64) -> bool {
        self.sheet_at(at, t)
            .is_some_and(|index| self.take_sheet(index, t))
    }

    /// The same for the finished drawing with this place in `spots`.
    pub fn take_spot(&mut self, spot: usize, t: f64) -> bool {
        let made = |(_, sheet): &(usize, &Sheet)| sheet.made.is_some();
        let found = self.sheets.iter().enumerate().filter(made).nth(spot);
        let index = found.map(|(index, _)| index);
        index.is_some_and(|index| self.take_sheet(index, t))
    }

    fn take_sheet(&mut self, index: usize, t: f64) -> bool {
        if !self.fanned || self.sheets[index].made.is_none() {
            return false;
        }
        let newest = self.sheets.iter().rposition(|sheet| sheet.made.is_some());
        self.fan(false, t);
        self.picked = newest != Some(index);
        let mut sheet = self.sheets.remove(index);
        sheet.glide.lifts = !self.still;
        sheet.glide.start = t;
        self.sheets.push(sheet);
        true
    }

    /// The topmost sheet at a point of the canvas.
    fn sheet_at(&self, at: (f64, f64), t: f64) -> Option<usize> {
        let (w, h, _) = units(self.canvas);
        let (zoom, down) = self.camera(t);
        let px = (at.0 - 0.5) * w / zoom;
        let py = (at.1 - 0.5) * h / zoom - down;
        let half = (w * PICTURE * 0.5 + MARGIN.0, h * PICTURE * 0.5 + MARGIN.1);
        self.sheets.iter().rposition(|sheet| {
            let pose = sheet.glide.at(t);
            let (sin, cos) = pose.turn.sin_cos();
            let (dx, dy) = (px - pose.x, py - pose.y);
            let (x, y) = (dx * cos + dy * sin, dy * cos - dx * sin);
            x.abs() <= half.0 * pose.big && y.abs() <= half.1 * pose.big
        })
    }

    /// Which drawing of the movement is shown at `t`: there and back again.
    fn flip(&self, t: f64) -> Option<&Try> {
        let from = self.flips_from.filter(|_| !self.still)?;
        let (plays, count) = (self.plays?, self.movement.len());
        if count < 2 || t < from || t >= from + PLAYS_FOR {
            return None;
        }
        let round = 2 * (count - 1);
        let step = ((t - from) * plays) as usize % round;
        self.movement.get(step.min(round - step))
    }

    /// How near the camera is, and how far down the table it looks.
    fn camera(&self, t: f64) -> (f64, f64) {
        let ease = |x: f64| {
            let x = x.clamp(0.0, 1.0);
            x * x * (3.0 - 2.0 * x)
        };
        let near = (self
            .flips_from
            .filter(|_| !self.still && self.movement.len() > 1))
        .map_or(0.0, |from| {
            ease((t - from) / 0.9) * (1.0 - ease((t - from - PLAYS_FOR + 0.75) / 0.75))
        });
        (mix(REST_ZOOM, FULL_ZOOM, near), FULL_DOWN * near)
    }

    /// When the last sheet on its way lies on the table.
    fn landed_until(&self) -> f64 {
        let ends = self.sheets.iter().map(|sheet| sheet.glide.ends());
        ends.fold(f64::MIN, f64::max)
    }

    fn busy_until(&self) -> f64 {
        let sheets = self.sheets.iter();
        let ends = sheets.map(|sheet| sheet.glide.ends().max(sheet.revealed_at()));
        let flips = self.flips_from.filter(|_| !self.still);
        ends.chain(flips.map(|from| from + PLAYS_FOR))
            .fold(f64::MIN, f64::max)
    }

    /// Something still moves, so the next frame has to be drawn.
    pub fn moves(&self, t: f64) -> bool {
        t <= self.busy_until() + 0.05
    }

    pub fn is_empty(&self) -> bool {
        self.sheets.is_empty()
    }

    pub fn shows(&self) -> TableShows {
        let mut done = self.sheets.iter().filter_map(|sheet| sheet.made.as_ref());
        let drawings = done.clone().count();
        let top = done.next_back();
        let name = match (top, self.plays) {
            (Some(top), None) => format!("{}, drawing {}", self.name, top.number),
            _ => self.name.clone(),
        };
        let mut letters = name.chars();
        let name = letters.next().map_or_else(String::new, |first| {
            first.to_uppercase().chain(letters).collect()
        });
        TableShows {
            name,
            drawings,
            fanned: self.fanned,
            spots: self.spots.clone(),
            picked: top.filter(|_| self.picked).map(|top| top.name.clone()),
        }
    }

    /// The table at `t` as a document of the video's shape. The same one again: nothing moved.
    /// `source` gives a picture's address for the renderer; `shade` is how dark a shadow is.
    pub fn document(
        &mut self,
        t: f64,
        shade: f64,
        source: impl Fn(&Try) -> Option<String>,
    ) -> Option<Arc<Document>> {
        let canvas = self.canvas;
        let flips = self.flip(t).cloned();
        let top = self.sheets.iter().rposition(|sheet| sheet.made.is_some());
        let mut pictures: Vec<Try> = Vec::new();
        let (zoom, down) = self.camera(t);
        let near = down / FULL_DOWN;
        let mut rows = vec![vec![zoom, down, near, shade]];
        let mut under = -1.0;
        for (index, sheet) in self.sheets.iter().enumerate() {
            let pose = sheet.glide.at(t);
            let mut drawn = sheet.drawn(t);
            let mut slot = -1.0;
            if let Some(made) = &sheet.made {
                slot = pictures.len() as f64;
                let flipped = flips.as_ref().filter(|_| top == Some(index));
                if flipped.is_some() {
                    drawn = DONE;
                }
                pictures.push(flipped.unwrap_or(made).clone());
            }
            if t >= sheet.glide.start || sheet.glide.takes == 0.0 {
                rows.push(vec![pose.x, pose.y, pose.turn, pose.big]);
                rows.push(vec![pose.up, drawn, slot, under]);
            }
            if slot >= 0.0 {
                under = slot;
            }
        }
        let files: Vec<PathBuf> = pictures.iter().map(|made| made.picture.clone()).collect();
        let made_for = (self.base.as_ref()).is_some_and(|(f, c, _)| *f == files && *c == canvas);
        if made_for
            && let Some((before, document)) = &self.shown
            && *before == rows
        {
            return Some(Arc::clone(document));
        }
        if !made_for {
            let sources: Option<Vec<String>> = pictures.iter().map(source).collect();
            // The same id: the renderer keeps the pictures it has read.
            let id = self.base.take().map(|(.., document)| document.id);
            self.base = Some((files, canvas, base_document(&sources?, canvas, id)?));
        }
        let mut document = self.base.as_ref()?.2.clone();
        document.data_lists = Some(BTreeMap::from([(LIST.to_string(), rows.clone())]));
        let document = Arc::new(document);
        self.shown = Some((rows, Arc::clone(&document)));
        Some(document)
    }
}

/// The document of the table: one hidden layer for each picture, and the program that reads them.
fn base_document(sources: &[String], (w, h): (u32, u32), id: Option<String>) -> Option<Document> {
    let mut document = create_document();
    if let Some(id) = id {
        document.id = id;
    }
    let scene = document.scenes.first_mut()?;
    let scene_id = scene.id.clone();
    (scene.width, scene.height) = (f64::from(w), f64::from(h));
    scene.duration = 600.0;
    scene.layers.clear();
    let place = |more: Value| {
        let mut place = json!({ "x": 0, "y": 0, "width": w, "height": h });
        if let (Some(place), Value::Object(more)) = (place.as_object_mut(), more) {
            place.extend(more);
        }
        place
    };
    let mut ops = vec![json!({ "type": "set_data", "name": LIST, "rows": [[1, 0, 0, 0]] })];
    for slot in 0..MOST_SHEETS {
        let (kind, own) = match sources.get(slot) {
            Some(src) => (
                "image",
                json!({ "src": src, "visible": false, "id": format!("s{slot}") }),
            ),
            None => (
                "rectangle",
                json!({ "visible": false, "id": format!("s{slot}") }),
            ),
        };
        ops.push(
            json!({ "type": "add_layer", "sceneId": scene_id, "layerType": kind,
            "properties": place(own) }),
        );
    }
    let inputs: BTreeMap<String, String> = (0..MOST_SHEETS)
        .map(|slot| (format!("s{slot}"), format!("s{slot}")))
        .collect();
    ops.push(
        json!({ "type": "add_layer", "sceneId": scene_id, "layerType": "rectangle",
        "properties": place(json!({ "fill": "#000000", "id": "table" })) }),
    );
    ops.push(json!({ "type": "add_animation", "sceneId": scene_id, "layerId": "table", "effect": "program",
        "name": "light table", "start": 0, "duration": 600, "code": CODE,
        "inputs": inputs, "data": [LIST] }));
    match apply_operations(&document, &ops, &OperationContext::default()) {
        Ok(done) => Some(done.document),
        Err(error) => {
            eprintln!("cecil: the light table cannot be laid out: {error}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CANVAS: (u32, u32) = (1920, 1080);

    fn made(number: u64) -> Try {
        Try {
            number,
            picture: PathBuf::from(format!("/drawings/{number}.png")),
            src: None,
            name: format!("rider try {number}"),
            at: number,
        }
    }

    fn work(tries: u64, under_way: usize, plays: Option<f64>) -> Work {
        Work {
            name: "rider".into(),
            tries: (1..=tries).map(made).collect(),
            plays,
            under_way,
            at: tries,
        }
    }

    fn rows(table: &mut LightTable, t: f64) -> Vec<Vec<f64>> {
        let source = |made: &Try| Some(format!("/api/media/{}.png", made.number));
        let document = table.document(t, 0.6, source).expect("a document");
        document.data_lists.as_ref().expect("rows")[LIST].clone()
    }

    #[test]
    fn an_empty_sheet_waits_and_gets_the_picture_when_it_is_done() {
        let mut table = LightTable::default();
        table.follow(&work(1, 0, None), 100, CANVAS, 0.0, false);
        assert!(!table.moves(1.0), "an old drawing lies there already");
        table.follow(&work(1, 1, None), 100, CANVAS, 1.0, false);
        // Camera, the old drawing, and the empty sheet over it that the old one shines through.
        let waiting = rows(&mut table, 40.0);
        assert_eq!(waiting.len(), 5);
        assert_eq!(waiting[4][1..], [0.0, -1.0, 0.0]);
        assert!(!table.moves(40.0), "nothing is painted while it waits");
        table.follow(&work(2, 0, None), 100, CANVAS, 40.0, false);
        assert_eq!(rows(&mut table, 40.0).len(), 5, "no second sheet");
        assert!(table.moves(41.0));
        assert_eq!(rows(&mut table, 43.0)[4][1..], [DONE, 1.0, 0.0]);
        assert_eq!(table.shows().name, "Rider, drawing 2");
    }

    #[test]
    fn a_movement_plays_there_and_back_and_then_rests() {
        let mut table = LightTable::default();
        table.follow(&work(3, 0, Some(8.0)), 100, CANVAS, 0.0, false);
        let from = table.flips_from.expect("it plays");
        let seen: Vec<u64> = (0..5)
            .map(|step| {
                table
                    .flip(from + 0.01 + f64::from(step) / 8.0)
                    .unwrap()
                    .number
            })
            .collect();
        assert_eq!(seen, [1, 2, 3, 2, 1]);
        assert!(table.moves(from + 3.0) && !table.moves(from + PLAYS_FOR + 0.1));
        // With reduced motion the last drawing lies there.
        table.follow(&work(4, 0, Some(8.0)), 100, CANVAS, 20.0, true);
        assert!(table.flip(21.0).is_none() && !table.moves(20.1));
    }

    #[test]
    fn a_click_takes_the_sheet_that_is_seen_there() {
        let mut table = LightTable::default();
        table.follow(&work(3, 0, None), 100, CANVAS, 0.0, false);
        assert!(!table.take((0.5, 0.5), 1.0), "a pile is not picked from");
        table.fan(true, 1.0);
        assert!(!table.take((0.5, 0.02), 5.0), "no sheet up there");
        assert!(table.take((0.22, 0.5), 5.0));
        assert_eq!(table.shows().picked.as_deref(), Some("rider try 1"));
        // The keyboard's way: every sheet has a spot of its own.
        table.fan(true, 6.0);
        let spots = table.shows().spots;
        assert_eq!(spots.len(), 3);
        for (index, (_, x, y)) in spots.iter().enumerate() {
            let at = (f64::from(*x) / 1000.0, f64::from(*y) / 1000.0);
            assert_eq!(table.sheet_at(at, 8.0), Some(index));
        }
        assert!(table.take_spot(1, 8.0));
        // A new drawing lies on top of the one that was taken back.
        table.follow(&work(4, 0, None), 100, CANVAS, 9.0, false);
        assert_eq!((table.shows().picked, table.shows().drawings), (None, 4));
        // Another subject never lies on the same pile. What nobody has seen lands.
        let other = Work {
            name: "hall".into(),
            ..work(1, 0, None)
        };
        table.follow(&other, 0, CANVAS, 10.0, false);
        assert!(table.moves(11.0));
        assert_eq!(table.shows().name, "Hall, drawing 1");
        assert_eq!(table.sheets.len(), 1);
    }
}
