//! The song on the big picture: the recording above, the remix below, and a ribbon from every
//! stretch to the place it went. While the song is split, its four parts grow in between. When it
//! comes and goes, and what a press does, is in `shell_song_stage.rs`.

use std::cell::Cell;
use std::rc::Rc;

use cecil_schema::SongPart;
use gpui::{
    AnyElement, App, Bounds, Div, FontWeight, Hsla, MouseButton, PathBuilder, Pixels, Point,
    SharedString, Window, canvas, div, point, prelude::*, px,
};

use crate::cinema::{self, ButtonSize, button};
use crate::icon_button::icon_button;
use crate::icons::Icon;
use crate::reach::Reach;
use crate::stage::{StageEvent, StageEventHandler};
use crate::state::song_stage::{Ribbon, SongStage, SplitSoFar, Wave, fault_words, section_name};
use crate::theme::{CecilTheme, hexa};
use crate::timeline::song_rows::part_name;
use crate::timeline_paint::{Mark, Place};

/// The names at the left, and the space beside them.
const NAME: (f32, f32) = (84.0, 12.0);
const NAME_H: f32 = 32.0;
const SECTIONS_H: f32 = 26.0;
/// From one bar of a wave to the next.
const STEP: f32 = 4.0;
/// A drag this far points at a stretch; less is a click.
const DRAG: f32 = 4.0;

#[derive(Clone, Debug, PartialEq)]
pub enum SongStageEvent {
    Show,
    BackToVideo,
    /// The note is about this ribbon.
    Point(usize),
    /// The note is about these seconds of the recording. The drag goes on until `Pointed`.
    PointOriginal(f64, f64),
    Pointed,
    LetGo,
    HearOriginal,
    /// The picked piece as the remix was before the last note.
    HearBefore,
    /// A fault, by its place in the list.
    HearFault(usize),
}

/// The view at one moment.
#[derive(Clone)]
pub struct SongParts {
    pub stage: SongStage,
    /// How far each ribbon has come down (0 to 1), and how bright it is.
    pub landed: Vec<f32>,
    pub lit: Vec<f32>,
    /// The second of the remix that is heard now, or of the recording while there is no remix.
    pub playhead: Option<f64>,
    pub picked: Option<usize>,
    /// The seconds of the recording the note is about.
    pub original: Option<(f64, f64)>,
}

struct Colors {
    ink: Hsla,
    /// The waves and ribbons at rest.
    calm: Hsla,
    box_fill: Hsla,
}

impl Colors {
    fn of(theme: &CecilTheme) -> Self {
        let dark = theme.mode.is_dark();
        let shade = |dark_one, light_one| hexa(if dark { dark_one } else { light_one });
        Self {
            ink: cinema::ink(theme),
            calm: shade(0xc9d8e8ff, 0x223345ff),
            box_fill: shade(0xc9d8e817, 0x22334517),
        }
    }
}

/// Where everything stands in a view `w` wide and `h` high.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Places {
    /// The waves begin here, and how wide they are.
    x: f32,
    width: f32,
    sections: bool,
    original: (f32, f32),
    ribbons: (f32, f32),
    remix: (f32, f32),
}

impl Places {
    fn of(w: f32, h: f32) -> Self {
        let sections = h >= 260.0;
        let top = if sections { SECTIONS_H } else { 0.0 };
        let room = h - top;
        let original = (room * 0.23).clamp(34.0, 112.0);
        let remix = (room * 0.27).clamp(38.0, 132.0);
        let gap = (room * 0.03).clamp(4.0, 12.0);
        let x = NAME.0 + NAME.1;
        Self {
            x,
            width: (w - x).max(60.0),
            sections,
            original: (top, original),
            ribbons: (top + original + gap, h - remix - gap),
            remix: (h - remix, remix),
        }
    }

    fn at(&self, second: f64, whole: f64) -> f32 {
        self.x + (second / whole) as f32 * self.width
    }

    fn second(&self, x: f32, whole: f64) -> f64 {
        f64::from(((x - self.x) / self.width).clamp(0.0, 1.0)) * whole
    }
}

fn over(x: f32, y: f32, w: f32, h: f32) -> Div {
    (div().absolute().left(px(x)).top(px(y))).w(px(w)).h(px(h))
}

fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The view, `w` wide and `h` high.
pub fn song_view(
    parts: &SongParts,
    theme: &CecilTheme,
    (w, h): (f32, f32),
    on_event: &StageEventHandler,
) -> Div {
    let whole = div()
        .relative()
        .w(px(w))
        .h(px(h))
        .text_color(cinema::ink(theme));
    if let Some(splits) = &parts.stage.splits {
        return whole.children(split_view(&parts.stage, splits, theme, (w, h)));
    }
    whole.children(remix_view(parts, theme, (w, h), on_event))
}

fn name(words: &'static str, y: f32, height: f32, colors: &Colors) -> AnyElement {
    let h = NAME_H.min(height);
    over(0.0, y + (height - h) * 0.5, NAME.0, h)
        .rounded(px(h * 0.5))
        .bg(colors.box_fill)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(14.0))
        .font_weight(FontWeight::MEDIUM)
        .child(crate::reach::says(words))
        .into_any_element()
}

/// How loud a wave is under bar `index` of `count`.
fn level_at(levels: &[f32], index: usize, count: usize) -> f32 {
    let first = index * levels.len() / count.max(1);
    let last = ((index + 1) * levels.len() / count.max(1)).max(first + 1);
    let some = levels.get(first..last.min(levels.len())).unwrap_or(&[]);
    some.iter().sum::<f32>() / some.len().max(1) as f32
}

/// One bar of a wave, or a dot where nothing is yet.
fn bar(x: f32, middle: f32, h: f32, fill: Hsla) -> Mark {
    Mark::Box {
        place: Place::new(x, middle - h * 0.5, 2.0, h),
        radius: 1.0,
        fill,
        line: None,
    }
}

/// The bars of a wave `room` wide from `x` on; `look` gives how high (0 to 1) and how bright the
/// bar at a place is.
fn bars(
    wave: &Wave,
    (x, y, room, height): (f32, f32, f32, f32),
    look: impl Fn(f32) -> (f32, Hsla),
) -> Vec<Mark> {
    let count = (room / STEP).floor().max(1.0) as usize;
    let levels: Vec<f32> = (0..count)
        .map(|index| level_at(&wave.levels, index, count))
        .collect();
    let loudest = levels.iter().copied().fold(0.02_f32, f32::max);
    (0..count)
        .map(|index| {
            let at = x + index as f32 * STEP;
            let (high, fill) = look(at);
            let level = levels[index] / loudest;
            bar(at, y + height * 0.5, (level * height * high).max(2.0), fill)
        })
        .collect()
}

fn dots((x, y, room): (f32, f32, f32), fill: Hsla) -> impl Iterator<Item = Mark> {
    let count = (room / STEP).floor().max(0.0) as usize;
    (0..count).map(move |index| bar(x + index as f32 * STEP, y, 2.0, fill))
}

fn line(x: f32, y: f32, h: f32, ink: Hsla) -> Mark {
    Mark::Box {
        place: Place::new(x - 1.0, y, 2.0, h),
        radius: 0.0,
        fill: ink,
        line: None,
    }
}

fn split_view(
    stage: &SongStage,
    splits: &SplitSoFar,
    theme: &CecilTheme,
    (w, h): (f32, f32),
) -> Vec<AnyElement> {
    let colors = Colors::of(theme);
    let places = Places::of(w, h);
    let (x, room) = (places.x, places.width);
    let gap = (h * 0.035).clamp(4.0, 18.0);
    let row = ((h - 4.0 * gap) / 5.0).max(16.0);
    let seconds = stage.original.seconds.max(splits.until).max(1.0);
    let until = x + (splits.until / seconds) as f32 * room;
    // The second time only the singing is gone through.
    let done = if splits.again { x + room } else { until };
    let calm = colors.calm.opacity(0.75);
    let mut marks = bars(&stage.original, (x, 0.0, room, row), |_| (1.0, colors.ink));
    let mut names = vec![name("Original", 0.0, row, &colors)];
    // All four on one scale, so a quiet part looks quiet.
    let loudest = (splits.levels.iter().flatten()).fold(0.05_f32, |a, b| a.max(*b));
    for (index, part) in SongPart::ALL.into_iter().enumerate() {
        let y = (index + 1) as f32 * (row + gap);
        let mut levels = splits.levels[index].clone();
        // The scale's own loudest moment, out of sight past the end.
        levels.iter_mut().for_each(|level| *level /= loudest);
        let wave = Wave {
            levels,
            seconds: splits.until,
        };
        let count = ((done - x) / STEP).floor().max(0.0) as usize;
        marks.extend((0..count).map(|bar_at| {
            let level = level_at(&wave.levels, bar_at, count);
            let high = (level * row).max(2.0);
            bar(x + bar_at as f32 * STEP, y + row * 0.5, high, calm)
        }));
        let rest = x + count as f32 * STEP;
        let faint = colors.calm.opacity(0.3);
        marks.extend(dots((rest, y + row * 0.5, x + room - rest), faint));
        if splits.again && part == SongPart::Vocals {
            marks.push(line(until, y, row, colors.ink));
        }
        names.push(name(part_name(part), y, row, &colors));
    }
    if !splits.again {
        marks.push(line(until, 0.0, h, colors.ink));
    }
    let mut all = vec![painted(marks, Vec::new())];
    all.extend(names);
    all
}

/// The marks and the ribbons under them, over the whole view.
fn painted(marks: Vec<Mark>, ribbons: Vec<(Shape, f32, Hsla)>) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            for (shape, landed, fill) in &ribbons {
                shape.paint(bounds.origin, *landed, *fill, window);
            }
            for mark in &marks {
                mark.paint(bounds.origin, window, cx);
            }
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

/// A ribbon as it is drawn: from `top` (left and right) at one height down to `foot` at another.
#[derive(Clone, Copy, Debug)]
struct Shape {
    top: (f32, f32),
    foot: (f32, f32),
    y: (f32, f32),
}

impl Shape {
    fn of(ribbon: &Ribbon, places: &Places, whole: f64) -> Self {
        let side = |(from, to): (f64, f64)| {
            let (from, to) = (places.at(from, whole), places.at(to, whole));
            // A little air, so two beside each other are two.
            (from, (to - 2.0).max(from + 2.0))
        };
        Self {
            top: side(ribbon.from),
            foot: side(ribbon.to),
            y: places.ribbons,
        }
    }

    fn paint(&self, origin: Point<Pixels>, landed: f32, fill: Hsla, window: &mut Window) {
        if landed <= 0.0 {
            return;
        }
        let at = |x: f32, y: f32| point(origin.x + px(x), origin.y + px(y));
        let (top, foot) = self.y;
        let middle = (top + foot) * 0.5;
        let mut path = PathBuilder::fill();
        path.move_to(at(self.top.0, top));
        path.cubic_bezier_to(
            at(self.foot.0, foot),
            at(self.top.0, middle),
            at(self.foot.0, middle),
        );
        path.line_to(at(self.foot.1, foot));
        path.cubic_bezier_to(
            at(self.top.1, top),
            at(self.foot.1, middle),
            at(self.top.1, middle),
        );
        path.close();
        let Ok(path) = path.build() else {
            return;
        };
        let seen = Bounds::from_corners(
            at(-20.0, top),
            at(20_000.0, top + (foot - top) * ease(landed)),
        );
        window.with_content_mask(Some(gpui::ContentMask { bounds: seen }), |window| {
            window.paint_path(path, fill);
        });
    }

    fn holds(&self, x: f32, y: f32) -> bool {
        let (top, foot) = self.y;
        let share = (y - top) / (foot - top).max(1.0);
        if !(0.0..=1.0).contains(&share) {
            return false;
        }
        // The curve's own height for a step along it is not straight: found by halving.
        let (mut low, mut high) = (0.0_f32, 1.0_f32);
        for _ in 0..12 {
            let t = (low + high) * 0.5;
            let down = 1.5 * t * (1.0 - t) * (1.0 - t) + 1.5 * t * t * (1.0 - t) + t * t * t;
            if down < share {
                low = t;
            } else {
                high = t;
            }
        }
        let across = ease(low);
        let side = |from: f32, to: f32| from + (to - from) * across;
        x >= side(self.top.0, self.foot.0) && x <= side(self.top.1, self.foot.1)
    }
}

fn remix_view(
    parts: &SongParts,
    theme: &CecilTheme,
    (w, h): (f32, f32),
    on_event: &StageEventHandler,
) -> Vec<AnyElement> {
    let colors = Colors::of(theme);
    let places = Places::of(w, h);
    let stage = &parts.stage;
    let whole = stage.seconds();
    let lit = |index: usize| parts.lit.get(index).copied().unwrap_or(0.0);
    // A short chop would be a thin line among many: it shows while it is picked, heard or new.
    let short = |ribbon: &Ribbon| ribbon.to.1 - ribbon.to.0 < stage.bar * 1.01;
    let landed = |index: usize| parts.landed.get(index).copied().unwrap_or(1.0);
    let shapes: Vec<Shape> = (stage.ribbons.iter())
        .map(|ribbon| Shape::of(ribbon, &places, whole))
        .collect();
    // The brightest ribbon at a place decides how bright the wave is there.
    let bright = |x: f32, side: fn(&Shape) -> (f32, f32)| {
        (shapes.iter().enumerate())
            .filter(|(_, shape)| x >= side(shape).0 && x < side(shape).1)
            .map(|(index, _)| lit(index))
            .fold(0.0, f32::max)
    };
    let rest = if stage.ribbons.is_empty() { 0.75 } else { 0.42 };
    let shade = |light: f32| {
        if light > 0.5 {
            colors.ink.opacity(rest + (1.0 - rest) * light)
        } else {
            colors.calm.opacity(rest + (1.0 - rest) * light)
        }
    };

    let (y, height) = places.original;
    let length = (stage.original.seconds / whole) as f32 * places.width;
    let chosen = (parts.original).map(|(a, z)| (places.at(a, whole), places.at(z, whole)));
    let mut marks = bars(&stage.original, (places.x, y, length, height), |x| {
        let picked = chosen.is_some_and(|(a, z)| x >= a && x < z);
        let light = bright(x, |shape| shape.top);
        (1.0, shade(if picked { 1.0 } else { light }))
    });
    let faint = colors.calm.opacity(0.3);
    let (remix_y, remix_h) = places.remix;
    let mut end = places.x;
    if let Some(remix) = &stage.remix {
        let length = (remix.seconds / whole) as f32 * places.width;
        end += length;
        let place = (places.x, remix_y, length, remix_h);
        marks.extend(bars(remix, place, |x| {
            // A bar rises once the ribbon over it is down.
            let down = (shapes.iter().enumerate())
                .filter(|(_, shape)| x >= shape.foot.0 - 2.0 && x < shape.foot.1 + 2.0)
                .map(|(index, _)| landed(index))
                .fold(None, |a: Option<f32>, b| Some(a.map_or(b, |a| a.max(b))));
            let high = ease((down.unwrap_or(1.0) - 0.6) / 0.4);
            (high, shade(bright(x, |shape| shape.foot)))
        }));
    }
    let rest_of = places.x + places.width - end;
    marks.extend(dots((end, remix_y + remix_h * 0.5, rest_of), faint));
    if let Some(at) = parts.playhead.filter(|at| (0.0..=whole).contains(at)) {
        let (y, height) = if stage.remix.is_some() {
            places.remix
        } else {
            places.original
        };
        let x = places.at(at, whole);
        marks.push(line(x, y - 4.0, height + 8.0, colors.ink));
    }

    // The bright ones over the others.
    let mut order: Vec<usize> = (0..shapes.len()).collect();
    order.sort_by(|a, b| lit(*a).total_cmp(&lit(*b)));
    let ribbons = (order.into_iter())
        .map(|index| {
            // What plays alone stands out from the band under it.
            let own = if short(&stage.ribbons[index]) {
                0.0
            } else if stage.ribbons[index].parts.len() == 1 {
                0.24
            } else {
                0.14
            };
            let light = lit(index);
            let fill = if light > 0.5 { colors.ink } else { colors.calm };
            let fill = fill.opacity(own + (0.86 - own) * light);
            (shapes[index], landed(index), fill)
        })
        .collect();
    let mut all = vec![painted(marks, ribbons)];
    all.push(name("Original", y, height, &colors));
    all.push(name("Remix", remix_y, remix_h, &colors));
    if places.sections {
        all.extend(section_names(&stage.sections, &places, whole));
    }
    all.push(original_catcher(&places, whole, on_event));
    let seen = (stage.ribbons.iter().zip(&shapes).enumerate())
        .filter(|(index, (ribbon, _))| !short(ribbon) || lit(*index) > 0.5)
        .map(|(index, (_, shape))| (index, *shape));
    all.push(ribbon_catcher(seen.collect(), &places, on_event));
    for (index, (ribbon, shape)) in stage.ribbons.iter().zip(&shapes).enumerate() {
        all.push(ribbon_button(
            index, ribbon, shape, stage, &places, theme, on_event,
        ));
    }
    if let Some(mb) = stage.fetches {
        let (top, foot) = places.ribbons;
        let words = format!("Getting the tool that splits songs ({mb} MB). This happens once.");
        let words = over(places.x, top, places.width, foot - top)
            .flex()
            .items_center()
            .justify_center()
            .text_center()
            .text_size(px(15.0))
            .child(crate::reach::says(words));
        all.push(words.into_any_element());
    }
    // The reason of a picked piece stands where the words of a fault would.
    let words = parts.picked.is_none();
    all.extend(faults(stage, words, (&places, theme), on_event));
    if let Some((ribbon, shape)) =
        (parts.picked).and_then(|index| Some((stage.ribbons.get(index)?, shapes.get(index)?)))
    {
        let index = parts.picked.unwrap_or_default();
        let changed = stage.changed.contains(&index);
        all.push(reason(ribbon, shape, (&places, theme), changed, on_event));
    }
    all
}

/// The names over the recording; one that would run into the next is left out.
fn section_names(sections: &[(f64, String)], places: &Places, whole: f64) -> Vec<AnyElement> {
    const LETTER: f32 = 8.0;
    let mut free = 0.0;
    let mut names = Vec::new();
    for (at, kind) in sections {
        let (x, words) = (places.at(*at, whole), section_name(kind));
        let width = words.chars().count() as f32 * LETTER;
        if x < free || x + width > places.x + places.width {
            continue;
        }
        free = x + width + 10.0;
        let id = SharedString::from(format!("section-{at}"));
        names.push(
            over(x, 0.0, width + 8.0, 20.0)
                .text_size(px(14.0))
                .font_weight(FontWeight::MEDIUM)
                .child(crate::reach::words(id, words))
                .into_any_element(),
        );
    }
    names
}

fn send(on_event: &StageEventHandler, event: SongStageEvent) {
    on_event(StageEvent::Song(event));
}

/// A press on a ribbon points at it, one beside them lets go.
fn ribbon_catcher(
    shapes: Vec<(usize, Shape)>,
    places: &Places,
    on_event: &StageEventHandler,
) -> AnyElement {
    let bounds: Rc<Cell<Bounds<Pixels>>> = Rc::default();
    let (seen, on_event) = (bounds.clone(), on_event.clone());
    let (top, foot) = places.ribbons;
    let left = places.x;
    over(left, top, places.width, foot - top)
        .id("song-ribbons")
        // reach: allow (each ribbon is a button of its own on the remix)
        .cursor_pointer()
        .child(
            canvas(move |bounds, _, _| seen.set(bounds), |_, (), _, _| {})
                .absolute()
                .inset_0(),
        )
        .on_mouse_down(MouseButton::Left, move |press, _, cx| {
            let from = bounds.get().origin;
            let x = f32::from(press.position.x - from.x) + left;
            let y = f32::from(press.position.y - from.y) + top;
            let hit = shapes.iter().rfind(|(_, shape)| shape.holds(x, y));
            send(
                &on_event,
                hit.map_or(SongStageEvent::LetGo, |(index, _)| {
                    SongStageEvent::Point(*index)
                }),
            );
            cx.stop_propagation();
        })
        .into_any_element()
}

/// The place of a ribbon on the remix.
fn ribbon_button(
    index: usize,
    ribbon: &Ribbon,
    shape: &Shape,
    stage: &SongStage,
    places: &Places,
    theme: &CecilTheme,
    on_event: &StageEventHandler,
) -> AnyElement {
    let (y, height) = places.remix;
    let (from, to) = (stage.in_scene(ribbon.to.0), stage.in_scene(ribbon.to.1));
    let spoken = format!("{}, {}", crate::timeline::range_label(from, to), ribbon.why);
    let (on_press, on_key) = (on_event.clone(), on_event.clone());
    over(shape.foot.0, y, shape.foot.1 - shape.foot.0, height)
        .id(SharedString::from(format!("song-ribbon-{index}")))
        .debug_selector(move || format!("song-ribbon-{index}"))
        .rounded(px(6.0))
        .cursor_pointer()
        .control(gpui::Role::Button, spoken, theme)
        .also_by_key(move |_, _| send(&on_key, SongStageEvent::Point(index)))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            send(&on_press, SongStageEvent::Point(index));
            cx.stop_propagation();
        })
        .into_any_element()
}

thread_local! {
    /// Where a press on the recording began, and whether it became a drag.
    static PRESS: Cell<Option<(f32, bool)>> = const { Cell::new(None) };
}

/// A drag along the recording points at a stretch of it.
fn original_catcher(places: &Places, whole: f64, on_event: &StageEventHandler) -> AnyElement {
    let bounds: Rc<Cell<Bounds<Pixels>>> = Rc::default();
    let (seen, own) = (bounds.clone(), *places);
    let second = move |x: Pixels, bounds: Bounds<Pixels>| {
        own.second(f32::from(x - bounds.origin.x) + own.x, whole)
    };
    let (on_drag, on_press) = (on_event.clone(), on_event.clone());
    let follow = canvas(
        move |bounds, _, _| seen.set(bounds),
        move |bounds, (), window, _| {
            if PRESS.get().is_none() {
                return;
            }
            let on_move = on_drag.clone();
            window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, phase, _, _| {
                let (Some((from, dragged)), true) = (PRESS.get(), phase.bubble()) else {
                    return;
                };
                let x = f32::from(ev.position.x);
                if dragged || (x - from).abs() > DRAG {
                    PRESS.set(Some((from, true)));
                    let (a, b) = (second(px(from), bounds), second(ev.position.x, bounds));
                    send(&on_move, SongStageEvent::PointOriginal(a.min(b), a.max(b)));
                }
            });
            let on_up = on_drag.clone();
            window.on_mouse_event(move |_: &gpui::MouseUpEvent, phase, window, _| {
                if let (Some((_, dragged)), true) = (PRESS.get(), phase.bubble()) {
                    PRESS.set(None);
                    if dragged {
                        send(&on_up, SongStageEvent::Pointed);
                    }
                    window.refresh();
                }
            });
        },
    );
    let (y, height) = places.original;
    over(places.x, y, places.width, height)
        .id("song-original")
        .debug_selector(|| "song-original".into())
        // reach: allow (a note says in words which part of the song it is about)
        .cursor_crosshair()
        .child(follow.absolute().inset_0())
        .on_mouse_down(
            MouseButton::Left,
            move |press, window: &mut Window, cx: &mut App| {
                PRESS.set(Some((f32::from(press.position.x), false)));
                send(&on_press, SongStageEvent::LetGo);
                window.refresh();
                cx.stop_propagation();
            },
        )
        .into_any_element()
}

/// A dark or light plate over the ribbons, right above the remix.
fn chip((x, y, width): (f32, f32, f32), theme: &CecilTheme) -> Div {
    over(x, y, width, 40.0)
        .rounded(px(10.0))
        .bg(if theme.mode.is_dark() {
            hexa(0x000000dd)
        } else {
            hexa(0xfffffff2)
        })
}

/// Where the remix sounds wrong: a frame around the place, and over it what is wrong. A press plays
/// it. Words that would run into the ones before are left to the frame.
fn faults(
    stage: &SongStage,
    with_words: bool,
    (places, theme): (&Places, &CecilTheme),
    on_event: &StageEventHandler,
) -> Vec<AnyElement> {
    const LETTER: f32 = 6.7;
    const LEAST: f32 = 14.0;
    const ROW: f32 = 46.0;
    let (y, height) = places.remix;
    let (whole, room) = (stage.seconds(), places.x + places.width);
    // Where the next words may begin, in the row right over the remix and in the one above it.
    let rows = if places.ribbons.1 - places.ribbons.0 > 2.0 * ROW + 20.0 {
        2
    } else {
        1
    };
    let mut free = [0.0_f32; 2];
    let mut all = Vec::new();
    for (index, fault) in stage.faults.iter().enumerate() {
        let (from, to) = (
            places.at(fault.at, whole),
            places.at(fault.at + fault.seconds, whole),
        );
        let middle = (from + to) * 0.5;
        let half = ((to - from) * 0.5).max(LEAST * 0.5);
        let words = fault_words(fault);
        let press = |on_event: &StageEventHandler| {
            let on_event = on_event.clone();
            move |_: &gpui::MouseDownEvent, _: &mut Window, cx: &mut App| {
                send(&on_event, SongStageEvent::HearFault(index));
                cx.stop_propagation();
            }
        };
        let on_key = on_event.clone();
        let at = stage.in_scene(fault.at);
        let spoken = format!(
            "{words}, at {}. Play it.",
            crate::timeline::range_label(at, at + fault.seconds)
        );
        all.push(
            over(middle - half, y, half * 2.0, height)
                .id(SharedString::from(format!("song-fault-{index}")))
                .debug_selector(move || format!("song-fault-{index}"))
                .rounded(px(5.0))
                .border_2()
                .border_color(theme.err)
                .cursor_pointer()
                .control(gpui::Role::Button, spoken, theme)
                .also_by_key(move |_, _| send(&on_key, SongStageEvent::HearFault(index)))
                .on_mouse_down(MouseButton::Left, press(on_event))
                .into_any_element(),
        );
        let width = words.chars().count() as f32 * LETTER + 28.0;
        let left = (middle - width * 0.5).clamp(0.0, (room - width).max(0.0));
        // They may stand a little to the right, as long as they are over their place.
        let row = (0..rows).find(|row| free[*row] < middle - 12.0 && free[*row] + width <= room);
        let Some(row) = row.filter(|_| with_words) else {
            continue;
        };
        let left = left.max(free[row]);
        free[row] = left + width + 8.0;
        all.push(
            chip(
                (left, places.ribbons.1 - 48.0 - row as f32 * ROW, width),
                theme,
            )
            .id(SharedString::from(format!("song-fault-words-{index}")))
            // reach: allow (the frame under it is the button)
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(14.0))
            .font_weight(FontWeight::MEDIUM)
            .on_mouse_down(MouseButton::Left, press(on_event))
            .child(crate::reach::says(words))
            .into_any_element(),
        );
    }
    all
}

/// Over a picked ribbon: why it is there, and the recording at that place.
fn reason(
    ribbon: &Ribbon,
    shape: &Shape,
    (places, theme): (&Places, &CecilTheme),
    changed: bool,
    on_event: &StageEventHandler,
) -> AnyElement {
    const LETTER: f32 = 6.0;
    let buttons = if changed { 254.0 } else { 112.0 };
    let room = places.x + places.width;
    let words = ribbon.why.chars().count() as f32 * LETTER + 28.0;
    let width = (words + buttons).min(room);
    let middle = (shape.foot.0 + shape.foot.1) * 0.5;
    let left = (middle - width * 0.5).clamp(0.0, (room - width).max(0.0));
    let (on_hear, on_before) = (on_event.clone(), on_event.clone());
    chip((left, places.ribbons.1 - 48.0, width), theme)
        .id("song-reason")
        .pl(px(14.0))
        .pr(px(5.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_size(px(14.0))
                .child(crate::reach::words("song-why", ribbon.why.clone())),
        )
        .children(changed.then(|| {
            button("song-hear-before", "Hear last version", theme)
                .size(ButtonSize::Small)
                .on_click(move |_, _, _| send(&on_before, SongStageEvent::HearBefore))
        }))
        .child(
            button("song-hear-original", "Hear original", theme)
                .size(ButtonSize::Small)
                .on_click(move |_, _, _| send(&on_hear, SongStageEvent::HearOriginal)),
        )
        .into_any_element()
}

/// The buttons of the row under the song: what is about a shot waits until the video is back.
pub fn song_buttons(
    can_undo: bool,
    size: ButtonSize,
    theme: &CecilTheme,
    on_event: Option<&StageEventHandler>,
) -> Div {
    let on_undo = on_event.cloned();
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(8.0))
        .children(can_undo.then(|| {
            icon_button("voice-undo", Icon::Undo, "Undo", theme)
                .size(size)
                .on_click(move |_, _, _| {
                    if let Some(on_event) = &on_undo {
                        on_event(StageEvent::Undo);
                    }
                })
        }))
}

/// The button that brings the song onto the big picture, or the video back.
pub fn song_switch(
    on_stage: bool,
    (tight, size): (bool, ButtonSize),
    theme: &CecilTheme,
    on_event: Option<&StageEventHandler>,
) -> AnyElement {
    let (words, spoken, event) = match (on_stage, tight) {
        (true, false) => (
            "Back to video",
            "Show the video again",
            SongStageEvent::BackToVideo,
        ),
        (true, true) => ("Video", "Show the video again", SongStageEvent::BackToVideo),
        (false, false) => (
            "See how the song was cut",
            "See how the song was cut",
            SongStageEvent::Show,
        ),
        (false, true) => ("Remix", "See how the song was cut", SongStageEvent::Show),
    };
    let on_event = on_event.cloned();
    button("stage-song", words, theme)
        .size(size)
        .spoken(spoken)
        .on_click(move |_, _, _| {
            if let Some(on_event) = &on_event {
                send(on_event, event.clone());
            }
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_on_a_ribbon_finds_it_wherever_it_bends() {
        let shape = Shape {
            top: (100.0, 200.0),
            foot: (500.0, 560.0),
            y: (50.0, 250.0),
        };
        assert!(shape.holds(150.0, 52.0) && shape.holds(530.0, 248.0));
        assert!(!shape.holds(150.0, 248.0) && !shape.holds(150.0, 40.0));
        // Halfway down it is halfway across.
        assert!(shape.holds(340.0, 150.0) && !shape.holds(290.0, 150.0));
    }

    #[test]
    fn the_waves_and_the_ribbons_keep_apart_in_the_smallest_view() {
        for (w, h) in [
            (608.0, 130.0),
            (608.0, 200.0),
            (912.0, 470.0),
            (1400.0, 800.0),
        ] {
            let places = Places::of(w, h);
            let (top, foot) = places.ribbons;
            assert!(places.original.0 + places.original.1 < top, "{places:?}");
            assert!(top + 20.0 < foot && foot < places.remix.0, "{places:?}");
            assert!(places.remix.0 + places.remix.1 <= h + 0.01, "{places:?}");
        }
    }
}
