//! Layers pinned above people (`pin {above:true}`): where each tag goes so that no two meet.
//!
//! A tag sits over its own head, or higher (or under the chin) while other tags and heads leave no
//! room there. It glides back down once there is room for long enough to be worth the move, so tags
//! stay near their people and do not hop. Tags that still meet for a moment move aside softly.
//! This runs after every edit, as a longer name or a new tag changes what fits.

use cecil_quality::Rect;
use cecil_schema::{Document, Layer, Scene, SceneTrack};
use cecil_text::FontRegistry;

use crate::AgentService;
use crate::stage_media::StageMedia;
use crate::track_op::{LOW_CONFIDENCE, file_box_at, round};

/// Places a second. The renderer draws straight lines between them.
const FPS: f64 = 20.0;
/// How far up a tag may go, in tags; -1 is under the chin.
const LEVELS: std::ops::RangeInclusive<i32> = -1..=5;

/// The rim tags stay out of, as a share of the picture (`safe_zone` checks 5%).
const SAFE: f64 = 0.055;

/// What it costs to go one level up or down, beside a moment (a fifth of a second) one level too
/// high. More keeps tags calmer, less keeps them nearer.
const MOVE: f64 = 2.0;
const HIGHER: f64 = 0.35;
/// Half a glide, in those moments.
const GLIDE: usize = 3;

/// Groups in groups, as far as a tag's size is looked for.
const MOST_DEEP: usize = 8;

struct Tag {
    layer: usize,
    size: [f64; 2],
    /// The middle of what is drawn, from the middle of the layer's box.
    middle: [f64; 2],
    offset: [f64; 2],
    /// On each moment: the head's middle and size, and how surely it is seen.
    head: Vec<[f64; 5]>,
}

impl Tag {
    /// The tag's middle, moved so that all of it is in the safe part of the picture.
    fn inside(&self, x: f64, wide: f64, edge: f64) -> f64 {
        let side = edge + self.size[0] / 2.0;
        if side * 2.0 < wide {
            x.clamp(side, wide - side)
        } else {
            x
        }
    }

    /// The tag's middle at a level, or between two.
    fn place(&self, level: f64, i: usize) -> [f64; 2] {
        let [x, y, _, h, _] = self.head[i];
        let [_, tall] = self.size;
        let gap = (tall * 0.3).max(8.0);
        let over = y - h / 2.0 - gap - tall / 2.0;
        let y = if level < 0.0 {
            let under = y + h / 2.0 + gap + tall / 2.0;
            over + (under - over) * -level
        } else {
            over - level * (tall + gap)
        };
        [x + self.offset[0], y + self.offset[1]]
    }
}

/// How far two boxes (middle, size) reach into each other, both ways; 0 when they do not meet.
fn meeting(a: [f64; 2], a_size: [f64; 2], b: [f64; 2], b_size: [f64; 2]) -> [f64; 2] {
    let into = [0, 1].map(|k| (a_size[k] + b_size[k]) / 2.0 - (a[k] - b[k]).abs());
    if into[0] > 0.0 && into[1] > 0.0 {
        into
    } else {
        [0.0, 0.0]
    }
}

/// Each number as the mean of those around it, near ones counting most.
fn softened(line: &[f64], reach: f64) -> Vec<f64> {
    let far = (reach * 3.0).ceil() as usize;
    (0..line.len())
        .map(|i| {
            let (mut sum, mut all) = (0.0, 0.0);
            let (from, to) = (i.saturating_sub(far), (i + far + 1).min(line.len()));
            for (j, value) in (from..).zip(&line[from..to]) {
                let off = (j as f64 - i as f64) / reach;
                let weight = (-off * off / 2.0).exp();
                sum += value * weight;
                all += weight;
            }
            sum / all
        })
        .collect()
}

/// What a pin's receipt adds: how a tag sits, and `low`, the seconds its track is unsure.
pub(crate) fn pin_note(above: bool, low: &str) -> String {
    match (above, low) {
        (true, "") => ", above the head and clear of other tags".into(),
        (true, low) => format!(", above the head and clear of other tags; hidden at {low}"),
        (false, "") => String::new(),
        (false, low) => format!(
            "; the track is unsure at {low}; the layer holds still there (check track_lost)"
        ),
    }
}

/// What shows of a layer, in its own box: the letters of a text (its box may be wider), all that is
/// in a group, else the box.
fn shown(layer: &Layer, all: &[Layer], fonts: Option<&FontRegistry>, deep: usize) -> Rect {
    let mut inside = (all.iter())
        .filter(|l| l.visible && l.parent_id.as_ref() == Some(&layer.id) && deep < MOST_DEEP)
        .map(|child| {
            let part = shown(child, all, fonts, deep + 1);
            let (x, y) = (child.width / 2.0, child.height / 2.0);
            let across = [part.x0, part.x1].map(|v| child.x + x + (v - x) * child.scale_x);
            let down = [part.y0, part.y1].map(|v| child.y + y + (v - y) * child.scale_y);
            Rect {
                x0: across[0].min(across[1]),
                y0: down[0].min(down[1]),
                x1: across[0].max(across[1]),
                y1: down[0].max(down[1]),
            }
        });
    if let Some(first) = inside.next() {
        return inside.fold(first, |a, b| Rect {
            x0: a.x0.min(b.x0),
            y0: a.y0.min(b.y0),
            x1: a.x1.max(b.x1),
            y1: a.y1.max(b.y1),
        });
    }
    cecil_quality::check_view::ink_box(layer, fonts).unwrap_or(Rect {
        x0: 0.0,
        y0: 0.0,
        x1: layer.width,
        y1: layer.height,
    })
}

/// What is drawn of a tag, as its size and its middle from the middle of the layer's box.
fn drawn(layer: &Layer, all: &[Layer], fonts: Option<&FontRegistry>) -> [[f64; 2]; 2] {
    let ink = shown(layer, all, fonts, 0);
    let (sx, sy) = (layer.scale_x, layer.scale_y);
    let middle = [
        (ink.x0 + ink.x1 - layer.width) / 2.0,
        (ink.y0 + ink.y1 - layer.height) / 2.0,
    ];
    [
        [(ink.x1 - ink.x0) * sx.abs(), (ink.y1 - ink.y0) * sy.abs()],
        [middle[0] * sx, middle[1] * sy],
    ]
}

/// Puts every tag of the document in its place.
pub(crate) fn lay(svc: &AgentService, doc: &mut Document, fonts: Option<&FontRegistry>) {
    let tag = |layer: &Layer| layer.pin.as_ref().is_some_and(|p| p.above);
    if !doc.scenes.iter().any(|s| s.layers.iter().any(tag)) {
        return;
    }
    let mut own = None;
    let fonts = fonts.unwrap_or_else(|| {
        own.insert({
            let mut fonts = svc.base_fonts();
            StageMedia::new(svc.media()).register_fonts(&mut fonts, doc);
            fonts
        })
    });
    for scene in &mut doc.scenes {
        lay_scene(scene, Some(fonts));
    }
}

/// The level of every tag at every moment.
fn choose_levels(tags: &[Tag], count: usize, frame: [f64; 2], edge: [f64; 2]) -> Vec<Vec<f64>> {
    // Every fourth moment is enough to choose by.
    let looked: Vec<usize> = (0..count).step_by(4).collect();
    let steps: Vec<i32> = LEVELS.collect();
    let bad_at = |a: usize, level: i32, k: usize, levels: &[Vec<i32>]| -> f64 {
        let (tag, i) = (&tags[a], looked[k]);
        let here = tag.head[i][4];
        if here < 0.05 {
            return 0.0;
        }
        let area = (tag.size[0] * tag.size[1]).max(1.0);
        let at = tag.place(f64::from(level), i);
        let mut bad = if level < 0 {
            4.0 * HIGHER
        } else {
            HIGHER * f64::from(level)
        };
        let out = (edge[1] + tag.size[1] / 2.0 - at[1])
            .max(at[1] + tag.size[1] / 2.0 - frame[1] + edge[1])
            .max(0.0);
        bad += 20.0 * out / tag.size[1].max(1.0);
        for (b, other) in tags.iter().enumerate().filter(|(b, _)| *b != a) {
            let both = other.head[i][4];
            // A glide takes a little over a second: there must be room from before it until after.
            let touch = [
                k.saturating_sub(GLIDE),
                k,
                (k + GLIDE).min(looked.len() - 1),
            ]
            .map(|k| {
                let i = looked[k];
                let (at, there) = (
                    tag.place(f64::from(level), i),
                    other.place(f64::from(levels[b][k]), i),
                );
                let [x, y] = meeting(at, tag.size, there, other.size);
                // Touching at all is bad, covering is worse.
                let bad = if x > 0.0 { 2.0 } else { 0.0 } + 10.0 * x * y / area;
                bad * other.head[i][4]
            });
            bad += touch.into_iter().fold(0.0, f64::max);
            let [hx, hy, hw, hh, _] = other.head[i];
            let [x, y] = meeting(at, tag.size, [hx, hy], [hw, hh]);
            bad += 5.0 * both * x * y / area.min((hw * hh).max(1.0));
        }
        bad * here
    };
    // Past the head, from over it to under the chin, is a move to avoid.
    let moving = |from: i32, to: i32| {
        let past = if (from < 0) == (to < 0) { 0.0 } else { 4.0 };
        MOVE * (f64::from((from - to).abs()) + past)
    };
    // Who chooses first decides which arrangement comes out, so several are tried: the nearest
    // person (farthest down the picture) first, from the left, from the right, every other one.
    let mean = |a: usize, k: usize| tags[a].head.iter().map(|h| h[k]).sum::<f64>();
    let sorted = |k: usize| {
        let mut order: Vec<usize> = (0..tags.len()).collect();
        order.sort_by(|a, b| mean(*a, k).total_cmp(&mean(*b, k)));
        order
    };
    let (left, far) = (sorted(0), sorted(1));
    let near: Vec<usize> = far.iter().rev().copied().collect();
    let right: Vec<usize> = left.iter().rev().copied().collect();
    let other = |from: usize| -> Vec<usize> {
        let first = left.iter().skip(from).step_by(2);
        first
            .chain(left.iter().skip(1 - from).step_by(2))
            .copied()
            .collect()
    };
    let mut best: Option<(f64, Vec<Vec<i32>>)> = None;
    for order in [near, far, left.clone(), right, other(0), other(1)] {
        let mut levels = vec![vec![0; looked.len()]; tags.len()];
        for a in order.iter().cycle().take(order.len() * 4).copied() {
            // The cheapest way through all moments: `so_far` for each level, `came` from which.
            let mut so_far = vec![0.0; steps.len()];
            let mut came = Vec::with_capacity(looked.len());
            for k in 0..looked.len() {
                let hidden = tags[a].head[looked[k]][4] < 0.05;
                let (next, from): (Vec<f64>, Vec<usize>) = (steps.iter())
                    .map(|&to| {
                        let way = |n: usize| {
                            let free = k == 0 || hidden;
                            so_far[n] + if free { 0.0 } else { moving(steps[n], to) }
                        };
                        let best = (0..steps.len()).min_by(|x, y| way(*x).total_cmp(&way(*y)));
                        let best = best.unwrap_or(0);
                        (way(best) + bad_at(a, to, k, &levels), best)
                    })
                    .unzip();
                so_far = next;
                came.push(from);
            }
            let mut at = (0..steps.len()).min_by(|x, y| so_far[*x].total_cmp(&so_far[*y]));
            for k in (0..looked.len()).rev() {
                let n = at.unwrap_or(0);
                levels[a][k] = steps[n];
                at = Some(came[k][n]);
            }
        }
        let cost = (0..tags.len())
            .map(|a| {
                let line = &levels[a];
                let stay: f64 = (0..looked.len())
                    .map(|k| bad_at(a, line[k], k, &levels))
                    .sum();
                stay + line.windows(2).map(|w| moving(w[0], w[1])).sum::<f64>()
            })
            .sum::<f64>();
        if best.as_ref().is_none_or(|(least, _)| cost < *least) {
            best = Some((cost, levels));
        }
    }
    let levels = best.map(|(_, levels)| levels).unwrap_or_default();
    (levels.iter())
        .map(|line| {
            let every: Vec<f64> = (0..count).map(|i| f64::from(line[i / 4])).collect();
            softened(&every, 4.0)
        })
        .collect()
}

fn lay_scene(scene: &mut Scene, fonts: Option<&FontRegistry>) {
    let frame = [scene.width, scene.height];
    // The part of the picture that no screen or app covers.
    let edge = frame.map(|side| side * SAFE);
    let tracks = scene.tracks.clone().unwrap_or_default();
    let tagged: Vec<(usize, &SceneTrack)> = (scene.layers.iter().enumerate())
        .filter_map(|(i, layer)| {
            let pin = layer.pin.as_ref().filter(|p| p.above)?;
            let track = tracks.iter().find(|t| t.name == pin.track)?;
            (!track.samples.is_empty()).then_some((i, track))
        })
        .collect();
    let start = (tagged.iter())
        .map(|(_, t)| t.samples[0][0])
        .fold(f64::INFINITY, f64::min);
    let end = (tagged.iter())
        .filter_map(|(_, t)| t.samples.last())
        .map(|s| s[0])
        .fold(start, f64::max);
    if tagged.is_empty() || !start.is_finite() {
        return;
    }
    // Over a long scene the places lie farther apart, so the tags last until its end.
    let most = crate::track_op::MAX_PIN_SAMPLES - 1;
    let count = (((end - start) * FPS).round() as usize).clamp(1, most) + 1;
    let step = ((end - start) / most as f64).max(1.0 / FPS);
    let time = |i: usize| start + i as f64 * step;
    let tags: Vec<Tag> = (tagged.iter())
        .map(|(index, track)| {
            let layer = &scene.layers[*index];
            let rows: Vec<[f64; 6]> = (0..count)
                .map(|i| file_box_at(&track.samples, time(i)))
                .collect();
            let line = |k: usize, reach: f64| {
                softened(&rows.iter().map(|r| r[k]).collect::<Vec<_>>(), reach)
            };
            let lines = [line(1, 2.5), line(2, 3.0), line(3, 5.0), line(4, 5.0)];
            // A tag fades in and out over about a quarter of a second.
            // Clips that play one after the other have people of their own.
            let ends = [0, track.samples.len() - 1].map(|i| track.samples[i][0]);
            let plays = |t: f64| t > ends[0] - 0.15 && t < ends[1] + 0.15;
            let [size, middle] = drawn(layer, &scene.layers, fonts);
            // Someone mostly out of the picture has no tag: inside it, it would be over another.
            let side = edge[0] + size[0] / 2.0;
            let reaches = |x: f64, w: f64| {
                let inside = x.clamp(
                    side.min(frame[0] / 2.0),
                    (frame[0] - side).max(frame[0] / 2.0),
                );
                (x - inside).abs() < (size[0] + w) / 2.0
            };
            let sure: Vec<f64> = (rows.iter().enumerate())
                .map(|(i, r)| {
                    r[5] >= LOW_CONFIDENCE && plays(time(i)) && reaches(lines[0][i], lines[2][i])
                })
                .map(|seen| f64::from(u8::from(seen)))
                .collect();
            let sure = softened(&sure, 1.6);
            Tag {
                layer: *index,
                size,
                middle,
                offset: layer.pin.as_ref().map_or([0.0; 2], |p| p.offset),
                head: (0..count)
                    .map(|i| [lines[0][i], lines[1][i], lines[2][i], lines[3][i], sure[i]])
                    .collect(),
            }
        })
        .collect();

    let levels = choose_levels(&tags, count, frame, edge);

    // What still meets moves aside, each half the way, and softly over time.
    let mut aside = vec![vec![0.0; count]; tags.len()];
    for i in 0..count {
        let mut x: Vec<f64> = (0..tags.len())
            .map(|a| tags[a].place(levels[a][i], i)[0])
            .collect();
        let home = x.clone();
        for _ in 0..30 {
            for a in 0..tags.len() {
                for b in a + 1..tags.len() {
                    if tags[a].head[i][4].min(tags[b].head[i][4]) < 0.05 {
                        continue;
                    }
                    let at = |k: usize| [x[k], tags[k].place(levels[k][i], i)[1]];
                    let wide = |k: usize| [tags[k].size[0] + 10.0, tags[k].size[1]];
                    let [into, _] = meeting(at(a), wide(a), at(b), wide(b));
                    let way = if home[a] <= home[b] { 0.5 } else { -0.5 };
                    x[a] -= into * way;
                    x[b] += into * way;
                }
            }
            // Someone at the edge has their tag inside the picture, also on their way out.
            for (a, tag) in tags.iter().enumerate() {
                x[a] = tag.inside(x[a], frame[0], edge[0]);
            }
        }
        for a in 0..tags.len() {
            aside[a][i] = x[a] - home[a];
        }
    }
    for (a, tag) in tags.iter().enumerate() {
        let moved = softened(&aside[a], 3.0);
        let path = (0..count).map(|i| {
            let [x, y] = tag.place(levels[a][i], i);
            let away = [0, 1].map(|k| tag.offset[k] + tag.middle[k]);
            let x = tag.inside(x + moved[i], frame[0], edge[0]);
            let [x, y] = [x - away[0], y - away[1]];
            let [_, _, w, h, sure] = tag.head[i];
            let [x, y, w, h] = [x, y, w, h].map(|v| round(v, 1));
            [round(time(i), 3), x, y, w, h, round(sure, 2)]
        });
        if let Some(pin) = &mut scene.layers[tag.layer].pin {
            pin.path = path.collect();
        }
    }
}

#[cfg(test)]
mod tests;
