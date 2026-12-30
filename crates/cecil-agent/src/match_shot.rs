//! `match_shot {layer | layers, to, at?, light?, blur?, grain?, remove?}`: makes added layers look
//! as if the camera of a filmed layer had seen them.
//!
//! Three frames in a row are read from the clip at its own size and measured: how dark its darkest
//! and how bright its brightest parts are in each color, how soft its sharpest edges are, and how
//! strong and coarse its grain is. What is set are ordinary parts: a curve, the layer's blur and a
//! grain, in the order a lens and a sensor would do it.

use cecil_anim::{create_effect_animation, media_frame_state};
use cecil_render_gpu::ExternalLayerSource;
use cecil_schema::{Animation, Document, Layer, LayerType, Scene};
use serde_json::{Value, json};

use crate::reach_ops::Reached;
use crate::stage_media::StageMedia;

pub const HELP: &str = "match_shot {layer | layers, to, at?, light?, blur?, grain?, remove?}: makes added layers look as if the camera of a filmed layer `to` had seen them. cecil reads 3 frames in a row of the clip at scene time `at` (default: the middle of the scene) and measures its darkest and brightest parts in each color, how soft its sharpest edges are, and its grain. It sets a curve <layer>.match-light, the layer's blur (never less than it has) and a grain <layer>.match-grain. light, blur, grain: false leaves one off, a number from 0 to 2 makes it weaker or stronger (1 is as measured). Again replaces them; remove:true takes them off. The receipt gives what was measured. It does not find where the light comes from and makes no shadow: `stand` does, and `lightFrom` on smoke. Footage beside footage: match_color.";

/// The largest file side that is read (cecil never decodes 4K here).
const MAX_SIDE: f64 = 2048.0;
const MOST_LAYERS: usize = 12;
const NAME: &str = "Match shot";
/// The last part of a match that also set the layer's blur.
const NAME_WITH_BLUR: &str = "Match shot and blur";
/// Side of the squares whose noise is measured.
const SQUARE: usize = 8;
/// A picture of cecil's grain effect with amount 1 has this much noise, before its weight by
/// brightness (`eval_organic_grain`: 0.42 times what its three sizes add up to).
const GRAIN_PER_AMOUNT: f64 = 0.105;
/// A step between two pixels, not softened at all, measures as this much blur.
const NO_BLUR: f64 = 0.4;

/// What the camera of a clip did to its picture, in pixels of the file.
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

/// Whether more than a few pixels are clear: one thing cut out of its shot. How dark and bright
/// that thing is says nothing about the light it was filmed in: a black suit has no white.
fn has_clear_part(frame: &[u8]) -> bool {
    let clear = frame
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| !filmed(*p))
        .count();
    clear * 200 > frame.len() / 4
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

/// The curve of one color: the layer's white lands on the clip's brightest. Its dark parts are
/// lifted to the clip's haze, never pushed down: that would leave a dark coat a flat black shape.
fn curve(own: (f64, f64), clip: (f64, f64), amount: f64) -> Value {
    let to =
        |from: f64, to: f64| ((from + (to - from) * amount).clamp(0.0, 1.0) * 1e4).round() / 1e4;
    let high = own.1.max(0.3);
    let lift = (clip.0 - own.0).max(0.0);
    let mut points = vec![
        json!([0.0, to(0.0, lift)]),
        json!([high, to(high, clip.1.max(lift))]),
    ];
    if high < 1.0 {
        // On at the same slope: a glint stays the brightest.
        points.push(json!([1.0, to(1.0, clip.1.max(lift) / high)]));
    }
    json!(points)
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

/// Frames, their width and height, and how many scene pixels one of theirs is.
type Frames = (Vec<Vec<u8>>, usize, usize, f64);

/// Frames of a layer's file around scene time `at`, their size, and the file's pixel in pixels of
/// the scene.
fn frames_of(
    svc: &crate::AgentService,
    media: &StageMedia,
    layer: &Layer,
    at: f64,
) -> Result<Frames, String> {
    let name = &layer.name;
    let record = cecil_store::parse_media_source(&layer.src)
        .filter(|parsed| svc.media().media_path(&parsed.id).is_file())
        .and_then(|parsed| svc.media().read_record(&parsed.id).ok().flatten())
        .ok_or_else(|| {
            format!("\"{name}\" is not in cecil's media library; import the file and use its src.")
        })?;
    let number = |key: &str| {
        record
            .extra
            .get(key)
            .and_then(Value::as_f64)
            .filter(|v| *v > 0.0)
    };
    let (w, h) = (
        number("width").unwrap_or(layer.width),
        number("height").unwrap_or(layer.height),
    );
    if w.max(h) > MAX_SIDE {
        return Err(format!(
            "\"{name}\" is {w}\u{d7}{h}; match_shot reads files up to {MAX_SIDE} px. Import a 1080p copy and use it."
        ));
    }
    let scale = (layer.width / w).max(layer.height / h);
    let (fw, fh) = (w as u32, h as u32);
    let frames: Vec<Vec<u8>> = if layer.layer_type == LayerType::Image {
        media
            .image_frame(&layer.id, &layer.src, 0.0, fw, fh)
            .map(|f| f.rgba.to_vec())
            .into_iter()
            .collect()
    } else {
        let source = media_frame_state(layer, at).source_time;
        let last = number("duration").unwrap_or(source + 1.0) - 0.15;
        (0..3)
            .filter_map(|i| {
                let t = (source.min(last) + f64::from(i) / 30.0).max(0.0);
                media.video_frame(&layer.id, &layer.src, t, fw, fh)
            })
            .map(|f| f.rgba.to_vec())
            .collect()
    };
    if frames.is_empty() {
        return Err(format!("\"{name}\": its file could not be read."));
    }
    Ok((frames, fw as usize, fh as usize, scale))
}

fn hundredth(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

pub fn apply(svc: &crate::AgentService, doc: &Document, op: &Value) -> Result<Reached, String> {
    let scene_id = op.get("sceneId").and_then(Value::as_str).unwrap_or("");
    let si = doc
        .scenes
        .iter()
        .position(|s| s.id == scene_id)
        .or((!doc.scenes.is_empty() && scene_id.is_empty()).then_some(0))
        .ok_or_else(|| format!("No scene \"{scene_id}\"."))?;
    let scene = &doc.scenes[si];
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
    let find = |id: &str| {
        scene
            .layers
            .iter()
            .find(|l| l.id == id)
            .ok_or_else(|| format!("No layer \"{id}\" in this scene."))
    };
    let mut next = doc.clone();
    let parts = |id: &str| [format!("{id}.match-light"), format!("{id}.match-grain")];
    if op.get("remove").and_then(Value::as_bool) == Some(true) {
        for id in &ids {
            find(id)?;
            let layer = next.scenes[si]
                .layers
                .iter_mut()
                .find(|l| l.id == *id)
                .expect("found");
            take_off(layer, &parts(id));
        }
        return Ok(Reached {
            document: next,
            notes: vec!["match: taken off".into()],
        });
    }
    let to = op
        .get("toId")
        .and_then(Value::as_str)
        .ok_or("match_shot needs to: the filmed layer to match.")?;
    let clip = find(to)?;
    if !matches!(clip.layer_type, LayerType::Video | LayerType::Image) {
        return Err(format!(
            "match_shot: to is a video or picture layer; \"{}\" is not.",
            clip.name
        ));
    }
    if ids.contains(&to) {
        return Err("match_shot: to is the filmed layer; leave it out of layers.".into());
    }
    let at = match op.get("at") {
        None | Some(Value::Null) => scene.duration / 2.0,
        Some(v) => v
            .as_f64()
            .filter(|t| *t >= 0.0)
            .ok_or("match_shot at is a scene time in seconds, from 0.")?,
    };
    let (light, blur, grain) = (
        strength(op, "light")?,
        strength(op, "blur")?,
        strength(op, "grain")?,
    );
    let media = StageMedia::new(svc.media());
    let (frames, w, h, scale) = frames_of(svc, &media, clip, at)?;
    let camera = measure(&frames, w, h).ok_or("match_shot: the clip is too small to measure.")?;
    drop(frames);
    let mut told = Vec::new();
    for id in &ids {
        let layer = find(id)?;
        if layer.layer_type == LayerType::Audio {
            return Err(format!("match_shot: \"{}\" is a sound.", layer.name));
        }
        // Footage has darkest and brightest parts and a blur of its own; a drawn layer uses it all.
        let own = match layer.layer_type {
            LayerType::Video | LayerType::Image => {
                let whole = whole_shot(scene, layer);
                let (frames, w, h, own_scale) = frames_of(svc, &media, whole, at)?;
                let light = !frames.iter().any(|frame| has_clear_part(frame));
                measure(&frames, w, h).map(|c| (c, own_scale, light))
            }
            _ => None,
        };
        let changed = next.scenes[si]
            .layers
            .iter_mut()
            .find(|l| l.id == *id)
            .expect("found");
        take_off(changed, &parts(id));
        let [light_id, grain_id] = parts(id);
        let mut add = |key: &str, id: String, params: Value| {
            let params = params
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            create_effect_animation(key, changed, 0.0, scene.duration, id, &params)
                .map(|mut made| {
                    made.name = NAME.into();
                    changed.animations.push(Animation::Effect(made));
                })
                .map_err(|e| format!("The {key} effect could not be made: {e}"))
        };
        if light > 0.0 {
            let of = |c: usize| {
                let own = own
                    .filter(|(_, _, light)| *light)
                    .map_or((0.0, 1.0), |(o, ..)| (o.dark[c], o.bright[c]));
                curve(own, (camera.dark[c], camera.bright[c]), light)
            };
            add(
                "curves",
                light_id,
                json!({ "red": of(0), "green": of(1), "blue": of(2) }),
            )?;
        }
        let amount = hundredth((grain_amount(&camera) * grain).clamp(0.0, 1.0));
        if amount >= 0.01 {
            let size = hundredth((camera.grain_size * scale).clamp(0.5, 8.0));
            add(
                "grain",
                grain_id,
                json!({ "amount": amount, "size": size, "monochrome": false }),
            )?;
        }
        let soft = camera.blur.map_or(0.0, |b| b * scale * blur);
        let has = own
            .and_then(|(o, s, _)| o.blur.map(|b| b * s))
            .unwrap_or(0.0);
        let soft = hundredth((soft * soft - has * has).max(0.0).sqrt());
        if soft >= 0.3 && soft > changed.blur {
            changed.blur = soft;
            if let Some(Animation::Effect(made)) = changed.animations.last_mut() {
                made.name = NAME_WITH_BLUR.into();
            }
        }
        told.push(json!({ "layer": layer.name, "blur": hundredth(changed.blur), "grain": amount }));
    }
    let shown = |c: [f64; 3]| c.map(|v| (v * 255.0).round() as i64);
    let clip_told = json!({
        "darkest": shown(camera.dark), "brightest": shown(camera.bright),
        "blur": camera.blur.map(|b| hundredth(b * scale)),
        "grain": hundredth(camera.grain * 255.0), "grainSize": hundredth(camera.grain_size * scale),
    });
    let mut notes = vec![format!(
        "match: {}",
        json!({ "to": clip.name, "at": hundredth(at), "clip": clip_told, "layers": told })
    )];
    if camera.blur.is_none() {
        notes.push("match: the clip has too few clear edges to measure its blur; set the layer's blur by eye.".into());
    }
    Ok(Reached {
        document: next,
        notes,
    })
}

/// Takes an earlier match off. Its blur goes too where it was the match that set it.
fn take_off(layer: &mut Layer, parts: &[String]) {
    let ours = |a: &Animation| parts.iter().any(|p| p == a.id());
    if layer
        .animations
        .iter()
        .any(|a| ours(a) && a.name() == NAME_WITH_BLUR)
    {
        layer.blur = 0.0;
    }
    layer.animations.retain(|a| !ours(a));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture with a soft edge in the middle, black and white that are not quite, and noise.
    fn picture(blur: f64, noise: f64) -> Vec<u8> {
        let mut seed = 7u64;
        let mut random = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as f64 / (1u64 << 31) as f64
        };
        let mut frame = Vec::new();
        for _y in 0..160 {
            for x in 0..160 {
                let far = (f64::from(x) - 79.5) / blur.max(0.01);
                let v = 0.2 + 0.5 / (1.0 + (-1.7 * far).exp());
                let v = v + (random() + random() - 1.0) / 0.408 * noise;
                let v = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                frame.extend([v, v, (f64::from(v) * 0.8) as u8, 255]);
            }
        }
        frame
    }

    #[test]
    fn a_clip_tells_its_blur_its_grain_and_its_darkest_and_brightest() {
        for (blur, noise) in [(0.0, 0.0), (1.5, 0.01), (3.0, 0.03)] {
            let seen = measure(&[picture(blur, noise)], 160, 160).expect("measured");
            assert!(
                (seen.blur.expect("edges") - blur).abs() < 0.5,
                "{blur}: {seen:?}"
            );
            assert!((seen.grain - noise).abs() < 0.004, "{noise}: {seen:?}");
            assert!(
                (seen.dark[0] - 0.2).abs() < 0.07 && (seen.bright[0] - 0.7).abs() < 0.07,
                "{seen:?}"
            );
            assert!(seen.bright[2] < seen.bright[0] - 0.08, "the cast: {seen:?}");
        }
        // The clear part around a cut-out is neither dark nor an edge.
        let mut cut = picture(3.0, 0.01);
        for (i, p) in cut.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            if i % 160 < 30 || i / 160 < 20 {
                p.fill(0);
            }
        }
        let seen = measure(&[cut], 160, 160).expect("measured");
        assert!((seen.dark[0] - 0.2).abs() < 0.07, "{seen:?}");
        assert!((seen.blur.expect("edges") - 3.0).abs() < 0.5, "{seen:?}");
        assert_eq!(
            curve((0.0, 1.0), (0.1, 0.8), 1.0),
            json!([[0.0, 0.1], [1.0, 0.8]])
        );
        // A clip with deeper blacks leaves the layer's own dark parts alone.
        assert_eq!(
            curve((0.1, 0.5), (0.0, 0.25), 1.0),
            json!([[0.0, 0.0], [0.5, 0.25], [1.0, 0.5]])
        );
        assert_eq!(
            curve((0.0, 1.0), (0.1, 0.8), 0.0),
            json!([[0.0, 0.0], [1.0, 1.0]])
        );
    }

    #[test]
    fn a_cut_out_is_measured_by_the_shot_it_came_from() {
        let mut doc = cecil_schema::create_document();
        let scene = &mut doc.scenes[0];
        for id in ["shot", "man"] {
            let mut layer = cecil_schema::create_layer(LayerType::Video);
            layer.id = id.into();
            scene.layers.push(layer);
        }
        let man = scene.layers.len() - 1;
        scene.layers[man]
            .extra
            .insert("cutoutOf".into(), json!("shot"));
        assert_eq!(whole_shot(scene, &scene.layers[man]).id, "shot");
        // Its shot is gone: only its own picture is left, and that has a clear part.
        scene.layers.remove(man - 1);
        assert_eq!(whole_shot(scene, &scene.layers[man - 1]).id, "man");
        let mut frame = picture(0.0, 0.0);
        assert!(!has_clear_part(&frame));
        frame[..4000].fill(0);
        assert!(has_clear_part(&frame));
    }
}
