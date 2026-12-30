//! Shapes as a viewer tells them apart: by form, color, place and the words they stand by. The
//! approved film's shapes are used up one by one, so a second ring beside an approved one is new,
//! and an approved one that was moved, recolored a little, retimed or cut in two is not.

use cecil_schema::{Animation, Layer, LayerType, Paint, Scene};
use serde::{Deserialize, Serialize};

use super::seen::{
    Area, SAME_COLOR, Text, close_colors, color_word, colors, described, has_words, share_words,
};

/// A shape this near to words, as a share of the frame's height, belongs to them.
const NEAR: f64 = 0.04;
/// Thinner than this share of the frame's height, a shape is a line.
const THIN: f64 = 0.02;
/// A shape over this share of both sides of the frame covers the picture.
const WHOLE: f64 = 0.9;
/// Moved or resized by less than this share of the frame, a shape is still the same one.
const NUDGE: f64 = 0.15;
/// How far, in seconds, a part of a shape that was cut in two may reach past the shape's time.
const SLACK: f64 = 1.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Form {
    Box,
    Circle,
    Star,
    Drawn,
    Line,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Place {
    Behind,
    Beside,
    /// Away from all words.
    Away,
    Whole,
}

/// A shape on screen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Shape {
    pub form: Form,
    /// Only its edge is drawn: a ring, a frame.
    pub outline: bool,
    pub colors: Vec<[u8; 3]>,
    pub place: Place,
    /// The words it stands by.
    pub by: Vec<String>,
    /// Its middle and its size, as shares of the frame.
    pub spot: [f64; 4],
    pub time: (f64, f64),
}

impl Shape {
    /// The shape `layer` draws, or `None` when it paints none.
    pub(super) fn of(
        scene: &Scene,
        layer: &Layer,
        order: usize,
        time: (f64, f64),
        texts: &[Text],
    ) -> Option<Self> {
        let form = match layer.layer_type {
            LayerType::Rectangle | LayerType::Group => Form::Box,
            LayerType::Ellipse => Form::Circle,
            LayerType::Star => Form::Star,
            LayerType::Path => Form::Drawn,
            _ => return None,
        };
        let stroked = layer.stroke_width > 0.0;
        let sees_through = layer.glass.is_some() || layer.background_blur.is_some();
        if !(layer.fill_enabled || stroked || sees_through) {
            return None;
        }
        let area = Area::of(scene, layer);
        let whole = area.w >= scene.width * WHOLE && area.h >= scene.height * WHOLE;
        let thin = !whole && area.w.min(area.h) <= scene.height * THIN;
        let near = |text: &&Text| {
            text.time.0 < time.1
                && time.0 < text.time.1
                && area.shared(&text.area, scene.height * NEAR) > 0.0
        };
        let by: Vec<&Text> = texts.iter().filter(|text| !whole && near(text)).collect();
        let behind = |text: &&Text| {
            let least = (area.w * area.h).min(text.area.w * text.area.h);
            text.order > order && area.shared(&text.area, 0.0) >= least * 0.5
        };
        let place = if whole {
            Place::Whole
        } else if by.is_empty() {
            Place::Away
        } else if !thin && by.iter().any(behind) {
            Place::Behind
        } else {
            Place::Beside
        };
        let mut words: Vec<String> = by.iter().map(|text| text.words.clone()).collect();
        words.sort();
        words.dedup();
        let paint = if layer.fill_enabled {
            Some(&layer.fill)
        } else {
            stroked.then_some(&layer.stroke)
        };
        let across = |value: f64| value / scene.width.max(1.0);
        let down = |value: f64| value / scene.height.max(1.0);
        Some(Self {
            form: if thin { Form::Line } else { form },
            outline: (!layer.fill_enabled && stroked) || layer.donut > 0.0,
            colors: paint.map(colors).unwrap_or_default(),
            place,
            by: words,
            spot: [
                across(area.x + area.w / 2.0),
                down(area.y + area.h / 2.0),
                across(area.w),
                down(area.h),
            ],
            time,
        })
    }

    /// The color of a plain shape that covers the whole picture and lets nothing through: the
    /// background, for whoever watches.
    pub(super) fn ground(&self, layer: &Layer) -> Option<[u8; 3]> {
        let plain = self.place == Place::Whole
            && self.form == Form::Box
            && layer.fill_enabled
            && layer.opacity >= 1.0
            && matches!(layer.fill, Paint::Solid(_))
            && layer.glass.is_none()
            && layer.background_blur.is_none()
            && layer.blend_mode == "normal";
        plain.then(|| self.colors.first().copied()).flatten()
    }

    pub(super) fn name(&self, layer: &Layer) -> String {
        // A shape is described by where it is, unless its name is a whole description.
        if let Some(name) = described(&layer.name) {
            return name;
        }
        let what = match (self.form, self.outline) {
            (Form::Box, false) => "box",
            (Form::Box, true) => "frame",
            (Form::Circle, false) => "circle",
            (Form::Circle, true) => "ring",
            (Form::Star, _) => "star",
            (Form::Drawn, _) => "drawn shape",
            (Form::Line, _) => "line",
        };
        let color = self.colors.first().map(|color| color_word(*color));
        match self.place {
            Place::Behind => format!("a {what} behind the words"),
            Place::Beside => format!("a {what} next to the words"),
            Place::Away => {
                let grows = if grows(layer) { " that grows" } else { "" };
                match color {
                    Some("orange") => format!("an orange {what}{grows}"),
                    Some(color) => format!("a {color} {what}{grows}"),
                    None => format!("a {what}{grows}"),
                }
            }
            Place::Whole => match color {
                Some(color) => format!("{color} over the whole picture"),
                None => "a layer over the whole picture".to_string(),
            },
        }
    }

    /// The very same shape, but for what saving a number costs.
    pub(super) fn same(&self, own: &Self) -> bool {
        self.nudged(own) && self.colors == own.colors && self.far_from(own) < 1e-6
    }

    /// The same form a little further on, larger or smaller.
    fn nudged(&self, own: &Self) -> bool {
        let thin = |form| matches!(form, Form::Box | Form::Line);
        (self.form == own.form || (thin(self.form) && thin(own.form)))
            && self.outline == own.outline
            && (self.place == Place::Whole) == (own.place == Place::Whole)
            && (self.spot.iter().zip(&own.spot)).all(|(a, b)| (a - b).abs() <= NUDGE)
    }

    /// Can stand for `own` of the approved film, wherever and whenever it is now.
    fn stands_for(&self, own: &Self, words: &str) -> bool {
        if self.nudged(own) {
            return true;
        }
        if (self.form, self.outline) != (own.form, own.outline) {
            return false;
        }
        // Beside words that are new themselves, any shape of the same kind will do.
        let known = self.by.iter().any(|text| has_words(words, text));
        let by_words = matches!(self.place, Place::Behind | Place::Beside);
        if by_words && self.place == own.place && (!known || share_words(&own.by, &self.by)) {
            return true;
        }
        // Moved elsewhere it is still that shape, but not behind words that had none.
        let loose = |place| matches!(place, Place::Beside | Place::Away);
        (self.place == own.place || (loose(self.place) && loose(own.place)))
            && self.place != Place::Behind
            && self.colors.len() == own.colors.len()
            && (self.colors.iter().zip(&own.colors)).all(|(a, b)| close_colors(a, b, SAME_COLOR))
    }

    /// How far it is from `own`, in place, size and time.
    fn far_from(&self, own: &Self) -> f64 {
        let spot: f64 = (self.spot.iter().zip(&own.spot))
            .map(|(a, b)| (a - b).abs())
            .sum();
        spot + ((self.time.0 - own.time.0).abs() + (self.time.1 - own.time.1).abs()) * 0.01
    }
}

/// True when an animation makes the layer larger.
fn grows(layer: &Layer) -> bool {
    layer.animations.iter().any(|animation| {
        let (Animation::In(timed) | Animation::Out(timed) | Animation::Custom(timed)) = animation
        else {
            return false;
        };
        ["scale", "scaleX", "width"].iter().any(|key| {
            let value = |values: &cecil_schema::AnimatedValues| values.get(*key)?.as_f64();
            matches!((value(&timed.from), value(&timed.to)), (Some(from), Some(to)) if to > from)
        })
    })
}

/// Which of `shown` no shape of the approved film (`own`) stands for. Every approved shape stands
/// for one, or for the parts it was cut into.
pub(super) fn unmatched(shown: &[&Shape], own: &[&Shape], words: &str) -> Vec<bool> {
    // The approved shapes each one can stand for, the nearest first.
    let options: Vec<Vec<usize>> = (shown.iter())
        .map(|shape| {
            let mut options: Vec<(f64, usize)> = (own.iter().enumerate())
                .filter(|(_, own)| shape.stands_for(own, words))
                .map(|(at, own)| (shape.far_from(own), at))
                .collect();
            options.sort_by(|a, b| a.0.total_cmp(&b.0));
            options.into_iter().map(|(_, at)| at).collect()
        })
        .collect();
    // The nearest are served first, so the one left over is the one that was added.
    let nearest = |at: usize| {
        let best = options[at].first();
        best.map_or(f64::INFINITY, |best| shown[at].far_from(own[*best]))
    };
    let mut order: Vec<usize> = (0..shown.len()).collect();
    order.sort_by(|a, b| nearest(*a).total_cmp(&nearest(*b)));
    let mut taken: Vec<Option<usize>> = vec![None; own.len()];
    let mut left = vec![false; shown.len()];
    for at in order {
        left[at] = !serve(at, &options, &mut taken, &mut vec![false; own.len()]);
    }
    // The other parts of a shape that was cut in two: at its place, within its time, one at a time.
    let mut parts: Vec<Vec<usize>> = (taken.iter())
        .map(|by| by.iter().copied().collect())
        .collect();
    for at in 0..shown.len() {
        if !left[at] {
            continue;
        }
        let shape = shown[at];
        let part_of = options[at].iter().copied().find(|slot| {
            let whole = own[*slot];
            let apart = |other: &usize| {
                let other = shown[*other].time;
                shape.time.0 >= other.1 - 0.05 || other.0 >= shape.time.1 - 0.05
            };
            shape.nudged(whole)
                && shape.time.0 >= whole.time.0 - SLACK
                && shape.time.1 <= whole.time.1 + SLACK
                && parts[*slot].iter().all(apart)
        });
        if let Some(slot) = part_of {
            parts[slot].push(at);
            left[at] = false;
        }
    }
    left
}

/// Finds an approved shape for `at`, and another one for whoever has it when there is one.
fn serve(
    at: usize,
    options: &[Vec<usize>],
    taken: &mut [Option<usize>],
    tried: &mut [bool],
) -> bool {
    if let Some(free) = (options[at].iter()).find(|slot| taken[**slot].is_none()) {
        taken[*free] = Some(at);
        return true;
    }
    for slot in &options[at] {
        if std::mem::replace(&mut tried[*slot], true) {
            continue;
        }
        let holder = taken[*slot].expect("no free one");
        if serve(holder, options, taken, tried) {
            taken[*slot] = Some(at);
            return true;
        }
    }
    false
}
