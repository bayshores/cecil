//! `match_shot {layer | layers, to, at?, light?, blur?, grain?, remove?}`: makes added layers look
//! as if the camera of a filmed layer had seen them.
//!
//! Three frames in a row of the clip are drawn as the video shows it, its grade included, and
//! measured: how dark its darkest
//! and how bright its brightest parts are in each color, how soft its sharpest edges are, and how
//! strong and coarse its grain is. What is set are ordinary parts: a curve, the layer's blur and a
//! grain, in the order a lens and a sensor would do it.

use cecil_anim::create_effect_animation;
use cecil_schema::{Animation, ColorSpace, Document, Layer, LayerType, Scene};
use serde_json::{Value, json};

use crate::reach_ops::Reached;

mod drawn;
use drawn::{Drawer, Frames, on_screen};

pub const HELP: &str = "match_shot {layer | layers, to, at?, light?, blur?, grain?, remove?}: makes added layers look as if the camera of a filmed layer `to` had seen them. cecil draws 3 frames in a row of the clip as the video shows it, its grade included, at scene time `at` (default: the middle of the time both are on screen) and measures its darkest and brightest parts in each color, how soft its sharpest edges are, and its grain. It sets a curve <layer>.match-light, the layer's blur (never less than it has) and a grain <layer>.match-grain. light, blur, grain: false leaves one off, a number from 0 to 2 makes it weaker or stronger (1 is as measured). Again replaces them; remove:true takes them off and gives the layer its own blur back. A shot too dark to measure is refused. The receipt gives what was measured. It does not find where the light comes from and makes no shadow: `stand` does, and `lightFrom` on smoke. Footage beside footage: match_color.";

const MOST_LAYERS: usize = 12;
const NAME: &str = "Match shot";
/// Where a layer keeps the blur a match gave it (`set`) and the one it had (`was`).
const BLUR_KEPT: &str = "matchShotBlur";
/// A shot whose brightest parts stay under this has nothing to measure.
const TOO_DARK: f64 = 0.1;
/// Side of the squares whose noise is measured.
const SQUARE: usize = 8;
/// A picture of cecil's grain effect with amount 1 has this much noise, before its weight by
/// brightness (`eval_organic_grain`: 0.42 times what its three sizes add up to).
const GRAIN_PER_AMOUNT: f64 = 0.105;
/// A step between two pixels, not softened at all, measures as this much blur.
const NO_BLUR: f64 = 0.4;

/// What the camera of a clip did to its picture, in pixels of the drawn frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Camera {
    pub dark: [f64; 3],
    pub bright: [f64; 3],
    pub blur: Option<f64>,
    pub grain: f64,
    pub grain_at: f64,
    pub grain_size: f64,
}

/// A pixel of the thing itself, not of the clear part around a cut-out.
fn filmed(p: &[u8]) -> bool {
    p[3] > 200
}

/// Whether more than a few pixels are clear inside the box that holds the picture: one thing cut
/// out of its shot, not a picture with bars beside it. How dark and bright that thing is says
/// nothing about the light it was filmed in: a black suit has no white.
fn has_clear_part(frame: &[u8], width: usize) -> bool {
    let pixels = frame.as_chunks::<4>().0;
    let (mut x0, mut x1, mut y0, mut y1, mut seen) = (usize::MAX, 0, usize::MAX, 0, 0);
    for (i, _) in pixels.iter().enumerate().filter(|(_, p)| filmed(*p)) {
        let (x, y) = (i % width, i / width);
        (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
        seen += 1;
    }
    if seen == 0 {
        return true;
    }
    let held = (x1 - x0 + 1) * (y1 - y0 + 1);
    (held - seen) * 200 > held
}

/// The layer whose picture shows the light `layer` was filmed in: for a cut-out the clip it was
/// cut from, while that is still in the scene.
fn whole_shot<'a>(scene: &'a Scene, layer: &'a Layer) -> &'a Layer {
    let from = layer.extra.get("cutoutOf").and_then(Value::as_str);
    from.and_then(|id| scene.layers.iter().find(|l| l.id == id))
        .unwrap_or(layer)
}

/// How bright a pixel is, 0 to 1. A clear one is no number, so no edge and no grain is read there.
fn luma(p: &[u8]) -> f64 {
    if !filmed(p) {
        return f64::NAN;
    }
    (0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2])) / 255.0
}

fn part(sorted: &[f64], share: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * share).round() as usize]
}

/// Measures frames of one size (RGBA).
pub(crate) fn measure(frames: &[Vec<u8>], width: usize, height: usize) -> Option<Camera> {
    let mut counts = [[0u64; 256]; 3];
    let (mut squares, mut edges, mut grays) = (Vec::new(), Vec::new(), Vec::new());
    for frame in frames {
        if width < 3 * SQUARE || height < 3 * SQUARE || frame.len() < width * height * 4 {
            return None;
        }
        for p in frame.as_chunks::<4>().0.iter().filter(|p| filmed(*p)) {
            for c in 0..3 {
                counts[c][p[c] as usize] += 1;
            }
        }
        let gray: Vec<f64> = frame.as_chunks::<4>().0.iter().map(|p| luma(p)).collect();
        for y in (0..=height - SQUARE).step_by(SQUARE) {
            for x in (0..=width - SQUARE).step_by(SQUARE) {
                squares.extend(square(&gray, width, x, y));
            }
        }
        grays.push(gray);
    }
    let level = |share: f64| {
        std::array::from_fn(|c| {
            let all: u64 = counts[c].iter().sum();
            let mut seen = 0;
            let at = counts[c].iter().position(|n| {
                seen += n;
                seen as f64 >= all as f64 * share
            });
            at.unwrap_or(255) as f64 / 255.0
        })
    };
    // The calmest squares show the grain alone, the others show what was filmed.
    squares.sort_by(|a, b| a.0.total_cmp(&b.0));
    let calm = &squares[..(squares.len() / 5).max(1).min(squares.len())];
    let middle = calm.get(calm.len() / 2).map_or(0.0, |s| s.0);
    let mean = |pick: fn(&(f64, f64, f64)) -> f64| {
        calm.iter().map(pick).sum::<f64>() / calm.len().max(1) as f64
    };
    // Grain breaks an edge into steps: the lines are smoothed first, more where there is more of
    // it, and that much is taken off the blur again.
    let passes = 2 * ((middle / 0.008).ceil() as usize).min(6);
    for gray in &grays {
        for y in (4..height - 4).step_by(3) {
            edges.extend(soft_edges(
                gray[y * width..(y + 1) * width].to_vec(),
                passes,
            ));
        }
        for x in (4..width - 4).step_by(3) {
            let column = (0..height).map(|y| gray[y * width + x]).collect();
            edges.extend(soft_edges(column, passes));
        }
    }
    edges.sort_by(f64::total_cmp);
    Some(Camera {
        dark: level(0.01),
        bright: level(0.99),
        blur: (edges.len() >= 40).then(|| {
            let measured = part(&edges, 0.3);
            (measured * measured - NO_BLUR * NO_BLUR - 0.5 * passes as f64)
                .max(0.0)
                .sqrt()
        }),
        grain: middle,
        grain_at: mean(|s| s.1),
        grain_size: 1.0 + 2.5 * mean(|s| s.2).clamp(0.0, 1.0),
    })
}

/// The noise of a square (its spread around a tilted plane), its brightness, and how much a pixel
/// is like the one beside it. None where the picture is burnt out or black: no grain shows there.
fn square(gray: &[f64], width: usize, x: usize, y: usize) -> Option<(f64, f64, f64)> {
    let n = (SQUARE * SQUARE) as f64;
    let half = (SQUARE - 1) as f64 / 2.0;
    let at = |i: usize, j: usize| gray[(y + j) * width + x + i];
    let (mut mean, mut tilt_x, mut tilt_y) = (0.0, 0.0, 0.0);
    for j in 0..SQUARE {
        for i in 0..SQUARE {
            let v = at(i, j);
            mean += v / n;
            tilt_x += v * (i as f64 - half);
            tilt_y += v * (j as f64 - half);
        }
    }
    if !(0.12..=0.85).contains(&mean) {
        return None;
    }
    let line: f64 = (0..SQUARE).map(|i| (i as f64 - half).powi(2)).sum::<f64>() * SQUARE as f64;
    let rest = |i: usize, j: usize| {
        at(i, j) - mean - tilt_x / line * (i as f64 - half) - tilt_y / line * (j as f64 - half)
    };
    let (mut own, mut beside) = (0.0, 0.0);
    for j in 0..SQUARE {
        for i in 0..SQUARE {
            let v = rest(i, j);
            own += v * v / n;
            if i + 1 < SQUARE {
                beside += v * rest(i + 1, j) / (n - SQUARE as f64);
            }
        }
    }
    Some((
        own.sqrt(),
        mean,
        if own > 1e-9 { beside / own } else { 0.0 },
    ))
}

/// How soft each clear edge along a line of pixels is, as the sigma of a blurred step: its height
/// over its steepest pixel. Each smoothing pass before that adds 0.5 to the square of the sigma.
fn soft_edges(mut line: Vec<f64>, passes: usize) -> Vec<f64> {
    for _ in 0..passes {
        let last = line.len() - 1;
        line = (0..=last)
            .map(|i| (line[i.saturating_sub(1)] + 2.0 * line[i] + line[(i + 1).min(last)]) / 4.0)
            .collect();
    }
    let mut found = Vec::new();
    let mut start = 0;
    for i in 1..line.len() {
        let step = line[i] - line[i - 1];
        let next = line.get(i + 1).map_or(0.0, |v| v - line[i]);
        if step * next > 0.0 && next.abs() > 0.004 {
            continue;
        }
        let rise = (line[i] - line[start]).abs();
        if rise > 0.2 {
            let steepest = (start + 1..=i)
                .map(|k| (line[k] - line[k - 1]).abs())
                .fold(0.0, f64::max);
            found.push(rise / steepest / (2.0 * std::f64::consts::PI).sqrt());
        }
        start = i;
    }
    found
}

/// How strongly cecil's grain effect shows at a brightness (`eval_organic_grain`).
fn grain_weight(brightness: f64) -> f64 {
    let ease = |a: f64, b: f64, x: f64| {
        let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let kept = ease(0.02, 0.34, brightness) * (1.0 - ease(0.55, 0.88, brightness));
    0.08 + 0.92 * kept.powf(1.1)
}

/// The grain setting that gives the clip's noise.
fn grain_amount(camera: &Camera) -> f64 {
    camera.grain / (GRAIN_PER_AMOUNT * grain_weight(camera.grain_at).max(0.3))
}

/// sRGB value to linear light.
fn to_linear(v: f64) -> f64 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// How much linear light one step of an sRGB value is, around `v`.
fn light_per_step(v: f64) -> f64 {
    let v = v.clamp(0.01, 0.99);
    (to_linear(v + 0.01) - to_linear(v - 0.01)) / 0.02
}

/// The curve of one color as three points: the layer's white lands on the clip's brightest. Its
/// dark parts are lifted to the clip's haze, never pushed down: that would leave a dark coat a
/// flat black shape.
fn curve(own: (f64, f64), clip: (f64, f64), amount: f64) -> Vec<[f64; 2]> {
    let to = |from: f64, to: f64| (from + (to - from) * amount).clamp(0.0, 1.0);
    let high = own.1.max(0.3);
    let lift = (clip.0 - own.0).max(0.0);
    let mut points = vec![[0.0, to(0.0, lift)], [high, to(high, clip.1.max(lift))]];
    if high < 1.0 {
        // On at the same slope: a glint stays the brightest.
        points.push([1.0, to(1.0, clip.1.max(lift) / high)]);
    }
    points
}

fn along(points: &[[f64; 2]], x: f64) -> f64 {
    let part = points.windows(2).find(|p| x <= p[1][0]);
    let [[x0, y0], [x1, y1]] = part.map_or([[0.0, 0.0], [1.0, 1.0]], |p| [p[0], p[1]]);
    y0 + (y1 - y0) * (x - x0) / (x1 - x0)
}

/// The points the curves effect gets. It works on the scene's own values: in a scene of linear
/// light the same change is written down for light, closer together where eyes see more.
fn effect_points(points: &[[f64; 2]], space: ColorSpace) -> Value {
    let short = |v: f64| (v * 1e5).round() / 1e5;
    let mut out = points.to_vec();
    if space == ColorSpace::LinearHdr {
        let steps = [
            0.0, 0.05, 0.1, 0.15, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0,
        ];
        out = steps
            .iter()
            .map(|&x| [to_linear(x), to_linear(along(points, x))])
            .collect();
    }
    json!(out.iter().map(|p| p.map(short)).collect::<Vec<_>>())
}

/// How strong a part is: false is 0, left out is 1.
fn strength(op: &Value, field: &str) -> Result<f64, String> {
    match op.get(field) {
        None | Some(Value::Null | Value::Bool(true)) => Ok(1.0),
        Some(Value::Bool(false)) => Ok(0.0),
        Some(v) => v
            .as_f64()
            .filter(|n| (0.0..=2.0).contains(n))
            .ok_or_else(|| format!("match_shot {field} is false or a number from 0 to 2.")),
    }
}

/// The mean brightness of the filmed pixels, or white where there are none.
fn mean_luma(frames: &Frames) -> f64 {
    let pixels = frames.all.iter().flat_map(|f| f.as_chunks::<4>().0);
    let (sum, count) = pixels
        .map(|p| luma(p))
        .filter(|v| !v.is_nan())
        .fold((0.0, 0u64), |(sum, count), v| (sum + v, count + 1));
    if count == 0 { 1.0 } else { sum / count as f64 }
}

fn hundredth(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// How strong each part of the match is.
struct Parts {
    light: f64,
    blur: f64,
    grain: f64,
}

/// The shot, measured at a moment.
struct Shot {
    at: f64,
    camera: Camera,
    /// Scene pixels to a measured one.
    scale: f64,
}

/// What a layer's own picture is like before the match.
#[derive(Default)]
struct Own {
    light: Option<([f64; 3], [f64; 3])>,
    /// In scene pixels, without the layer's blur setting.
    blur: f64,
    /// Its mean brightness.
    mean: Option<f64>,
}

pub fn apply(svc: &crate::AgentService, doc: &Document, op: &Value) -> Result<Reached, String> {
    let scene_id = op.get("sceneId").and_then(Value::as_str).unwrap_or("");
    let si = doc
        .scenes
        .iter()
        .position(|s| s.id == scene_id)
        .or((!doc.scenes.is_empty() && scene_id.is_empty()).then_some(0))
        .ok_or_else(|| format!("No scene \"{scene_id}\"."))?;
    let mut ids: Vec<&str> = Vec::new();
    let listed = op.get("layerIds").and_then(Value::as_array);
    for id in listed
        .into_iter()
        .flatten()
        .chain(op.get("layerId"))
        .filter_map(Value::as_str)
    {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if ids.is_empty() || ids.len() > MOST_LAYERS {
        return Err(format!(
            "match_shot needs layer or layers: 1 to {MOST_LAYERS} added layers."
        ));
    }
    let mut next = doc.clone();
    let mut taken = 0;
    for id in &ids {
        let layer = next.scenes[si].layers.iter_mut().find(|l| l.id == *id);
        let layer = layer.ok_or_else(|| format!("No layer \"{id}\" in this scene."))?;
        if layer.layer_type == LayerType::Audio {
            return Err(format!("match_shot: \"{}\" is a sound.", layer.name));
        }
        taken += usize::from(take_off(layer));
    }
    if op.get("remove").and_then(Value::as_bool) == Some(true) {
        return Ok(Reached {
            document: next,
            notes: vec![format!("match: taken off {taken} of {}", ids.len())],
        });
    }
    let notes = crate::shot_fix_ops::on_big_stack(|| put_on(svc, &mut next, si, &ids, op))?;
    Ok(Reached {
        document: next,
        notes,
    })
}

/// Measures the shot and gives its look to the layers, whose earlier match is off already.
fn put_on(
    svc: &crate::AgentService,
    next: &mut Document,
    si: usize,
    ids: &[&str],
    op: &Value,
) -> Result<Vec<String>, String> {
    let scene = next.scenes[si].clone();
    let find = |id: &str| scene.layers.iter().find(|l| l.id == id);
    let to = op
        .get("toId")
        .and_then(Value::as_str)
        .ok_or("match_shot needs to: the filmed layer to match.")?;
    let clip = find(to).ok_or_else(|| format!("No layer \"{to}\" in this scene."))?;
    if !matches!(clip.layer_type, LayerType::Video | LayerType::Image) {
        return Err(format!(
            "match_shot: to is a video or picture layer; \"{}\" is not.",
            clip.name
        ));
    }
    if ids.contains(&to) {
        return Err("match_shot: to is the filmed layer; leave it out of layers.".into());
    }
    let parts = Parts {
        light: strength(op, "light")?,
        blur: strength(op, "blur")?,
        grain: strength(op, "grain")?,
    };
    let added: Vec<&Layer> = ids.iter().filter_map(|id| find(id)).collect();
    let moments = moments(&scene, clip, &added, op.get("at"))?;
    let mut drawer = Drawer::new(svc, next)?;
    let shot = measure_shot(&mut drawer, &scene, clip, &moments)?;
    let camera = &shot.camera;
    let mut told = Vec::new();
    for layer in added {
        let own = own_look(&mut drawer, &scene, layer, &shot, &parts)?;
        let changed = next.scenes[si].layers.iter_mut().find(|l| l.id == layer.id);
        told.push(give(
            changed.expect("found above"),
            &scene,
            &shot,
            &own,
            &parts,
        )?);
    }
    let shown = |c: [f64; 3]| c.map(|v| (v * 255.0).round() as i64);
    let clip_told = json!({
        "darkest": shown(camera.dark), "brightest": shown(camera.bright),
        "blur": camera.blur.map(|b| hundredth(b * shot.scale)),
        "grain": hundredth(camera.grain * 255.0),
        "grainSize": hundredth(camera.grain_size * shot.scale),
    });
    let mut notes = vec![format!(
        "match: {}",
        json!({ "to": clip.name, "at": hundredth(shot.at), "clip": clip_told, "layers": told })
    )];
    if camera.blur.is_none() {
        notes.push("match: the clip has too few clear edges to measure its blur; set the layer's blur by eye.".into());
    }
    Ok(notes)
}

/// The scene times to measure at, best first: `at`, or the middle and the quarters of the time the
/// shot shows together with as many of the added layers as it ever does.
fn moments(
    scene: &Scene,
    clip: &Layer,
    added: &[&Layer],
    at: Option<&Value>,
) -> Result<Vec<f64>, String> {
    if let Some(v) = at.filter(|v| !v.is_null()) {
        let time = v
            .as_f64()
            .filter(|t| *t >= 0.0)
            .ok_or("match_shot at is a scene time in seconds, from 0.")?;
        if !on_screen(scene, clip, time) {
            return Err(format!(
                "match_shot: \"{}\" is not on screen at {time} s; give an at when it shows.",
                clip.name
            ));
        }
        return Ok(vec![time]);
    }
    const LOOKS: usize = 96;
    let with: Vec<(f64, usize)> = (0..LOOKS)
        .map(|i| scene.duration * (i as f64 + 0.5) / LOOKS as f64)
        .filter(|&t| on_screen(scene, clip, t))
        .map(|t| (t, added.iter().filter(|l| on_screen(scene, l, t)).count()))
        .collect();
    let most = with
        .iter()
        .map(|(_, n)| *n)
        .max()
        .ok_or_else(|| format!("match_shot: \"{}\" is never on screen.", clip.name))?;
    let times: Vec<f64> = with.iter().filter(|w| w.1 == most).map(|w| w.0).collect();
    let mut best = [2, 1, 3]
        .map(|quarter| times[times.len() * quarter / 4])
        .to_vec();
    best.dedup();
    Ok(best)
}

fn measure_shot(
    drawer: &mut Drawer,
    scene: &Scene,
    clip: &Layer,
    moments: &[f64],
) -> Result<Shot, String> {
    for &at in moments {
        let frames = drawer.frames(scene, clip, clip, at)?;
        let camera = measure(&frames.all, frames.width, frames.height)
            .ok_or("match_shot: the clip is too small to measure.")?;
        if camera.bright.iter().any(|v| *v >= TOO_DARK) {
            return Ok(Shot {
                at,
                camera,
                scale: frames.scale,
            });
        }
    }
    Err(format!(
        "match_shot: \"{}\" is too dark to measure at {} s. Give an at when it is brighter. Nothing was changed.",
        clip.name,
        hundredth(moments[0])
    ))
}

/// Footage has darkest and brightest parts and a blur of its own; a drawn layer uses all of them,
/// and is looked at only where its brightness counts: for grain in linear light.
fn own_look(
    drawer: &mut Drawer,
    scene: &Scene,
    layer: &Layer,
    shot: &Shot,
    parts: &Parts,
) -> Result<Own, String> {
    let footage = matches!(layer.layer_type, LayerType::Video | LayerType::Image);
    let level = scene.color_space == ColorSpace::LinearHdr && parts.grain > 0.0;
    if !(footage && (parts.light > 0.0 || parts.blur > 0.0) || level) {
        return Ok(Own::default());
    }
    let mut whole = whole_shot(scene, layer).clone();
    whole.blur = 0.0;
    let frames = drawer.frames(scene, &whole, layer, shot.at)?;
    let mut own = Own {
        mean: Some(mean_luma(&frames)),
        ..Own::default()
    };
    if footage && let Some(seen) = measure(&frames.all, frames.width, frames.height) {
        own.blur = seen.blur.map_or(0.0, |b| b * frames.scale);
        let cut = |frame: &Vec<u8>| has_clear_part(frame, frames.width);
        own.light = (!frames.all.iter().any(cut)).then_some((seen.dark, seen.bright));
    }
    Ok(own)
}

/// Sets the curve, the grain and the blur on one layer, and says what it set.
fn give(
    layer: &mut Layer,
    scene: &Scene,
    shot: &Shot,
    own: &Own,
    parts: &Parts,
) -> Result<Value, String> {
    let camera = &shot.camera;
    let mut add = |key: &str, part: &str, params: Value| {
        let params = serde_json::from_value(params).expect("an object");
        let id = format!("{}.{part}", layer.id);
        create_effect_animation(key, layer, 0.0, scene.duration, id, &params)
            .map(|mut made| {
                made.name = NAME.into();
                layer.animations.push(Animation::Effect(made));
            })
            .map_err(|e| format!("The {key} effect could not be made: {e}"))
    };
    let curves: [Vec<[f64; 2]>; 3] = std::array::from_fn(|c| {
        let own = own.light.map_or((0.0, 1.0), |(d, b)| (d[c], b[c]));
        curve(own, (camera.dark[c], camera.bright[c]), parts.light)
    });
    if parts.light > 0.0 {
        let [red, green, blue] = curves
            .each_ref()
            .map(|points| effect_points(points, scene.color_space));
        add(
            "curves",
            "match-light",
            json!({ "red": red, "green": green, "blue": blue }),
        )?;
    }
    let amount = hundredth((grain_amount(camera) * parts.grain).clamp(0.0, 1.0));
    if amount >= 0.01 {
        // Grain is added to the scene's own values: the same step of light shows more in the dark.
        let set = own
            .mean
            .filter(|_| scene.color_space == ColorSpace::LinearHdr);
        let set = set.map_or(amount, |mean| {
            let level = if parts.light > 0.0 {
                along(&curves[1], mean)
            } else {
                mean
            };
            (amount * light_per_step(level) * 1e4).round().min(1e4) / 1e4
        });
        let size = hundredth((camera.grain_size * shot.scale).clamp(0.5, 8.0));
        add(
            "grain",
            "match-grain",
            json!({ "amount": set, "size": size, "monochrome": false }),
        )?;
    }
    let soft = camera.blur.map_or(0.0, |b| b * shot.scale * parts.blur);
    let soft = hundredth((soft * soft - own.blur * own.blur).max(0.0).sqrt());
    if soft >= 0.3 && soft > layer.blur {
        let kept = json!({ "set": soft, "was": layer.blur });
        layer.extra.insert(BLUR_KEPT.into(), kept);
        layer.blur = soft;
    }
    Ok(json!({ "layer": layer.name, "blur": hundredth(layer.blur), "grain": amount }))
}

/// Takes an earlier match off, and says whether there was one. Its effects are known by their
/// name, as a copy of a layer has other ids. The layer's own blur comes back, unless somebody set
/// another one since.
fn take_off(layer: &mut Layer) -> bool {
    let before = layer.animations.len();
    layer.animations.retain(|a| {
        !matches!(a, Animation::Effect(e)
            if e.name == NAME && matches!(e.effect.as_str(), "curves" | "grain"))
    });
    let kept = layer.extra.remove(BLUR_KEPT);
    if let Some(kept) = &kept
        && kept["set"].as_f64() == Some(layer.blur)
    {
        layer.blur = kept["was"].as_f64().unwrap_or(0.0);
    }
    kept.is_some() || layer.animations.len() < before
}

#[cfg(test)]
mod tests;
