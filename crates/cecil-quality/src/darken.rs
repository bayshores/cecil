//! Words over footage they cannot be read on: the footage gets darker while they are up.

use std::collections::{BTreeMap, HashMap};

use cecil_anim::effects_at;
use cecil_schema::{ColorSpace, LayerType};
use serde_json::{Value, json};

use crate::check_view::{CheckView, ViewItem, box_at, fill_colors_at, overlap_area, runs};
use crate::pixels::{
    CachedFrameProvider, Halo, RenderFrameRequest, RgbaFrame, STEP_LEVELS, STEP_SPAN, brightness,
    color_distance, contrast_over, pixels_behind, with_halo,
};
use crate::techniques::covered_at;
use crate::types::{DarkenedShot, Finding, FixSpec, Rect};

/// Stops are tried in steps this small, so a shot loses no more light than it has to.
const STEP: f64 = 0.1;
/// As many stops as the color-grade effect has.
const MOST_STEPS: u32 = 50;
/// Under this share of the brightness it had, a picture is ruined.
const LEAST_KEPT: f64 = 0.4;
/// The shortest ease into the dark and out of it, in seconds.
const LEAST_EASE: f64 = 0.4;
/// How much faster than its average an ease of stops changes the light at its fastest.
const EASE_PEAK: f64 = 1.65;
/// The words lie on a picture when this share of their box does.
const ON_PICTURE: f64 = 0.98;
/// Below this opacity a layer is as good as gone.
const GONE: f32 = 0.02;

/// Words that cannot be read, and what was measured of them.
pub(crate) struct Words<'a> {
    pub item: &'a ViewItem,
    /// The samples they were measured at, and the picture without any text at each.
    pub moments: Vec<usize>,
    pub frames: &'a HashMap<usize, RgbaFrame>,
    /// The layers left out of those pictures.
    pub hide: &'a [String],
    pub palette: &'a [String],
    pub halo: Option<Halo>,
    pub required: f64,
}

/// One moment of the words: the shots under them and the light that is not from those shots.
struct Moment<'a> {
    index: usize,
    shots: Vec<&'a ViewItem>,
    picture: Vec<[u8; 3]>,
    /// What is drawn over the shots, on black. Empty when nothing is.
    over: Vec<[u8; 3]>,
    /// The most steps that leave the picture its least brightness.
    most: u32,
}

impl Moment<'_> {
    /// The pixels behind the words with the shots `steps` darker.
    fn darker(&self, light: &Light, steps: u32) -> Vec<[u8; 3]> {
        let keep = kept(steps);
        let mut pixels = self.picture.clone();
        for (at, pixel) in pixels.iter_mut().enumerate() {
            let over = self.over.get(at).copied().unwrap_or_default();
            for (value, over) in pixel.iter_mut().zip(over) {
                let over = light.of[usize::from(over)];
                let own = (light.of[usize::from(*value)] - over).max(0.0);
                *value = light.shown(over + own * keep).round() as u8;
            }
        }
        pixels
    }
}

/// The share of its light a shot keeps that many steps darker.
fn kept(steps: u32) -> f64 {
    2.0_f64.powf(-STEP * f64::from(steps))
}

/// The light a scene's effects work in, for each value of the finished picture. A scene in linear
/// light goes through a film curve at the end (`agx_tonemap` in the renderer's shaders).
struct Light {
    space: ColorSpace,
    of: Vec<f64>,
}

impl Light {
    /// The curve reads light in stops, from this many under 1 and over a range this wide.
    const DARKEST: f64 = -12.47393;
    const RANGE: f64 = 16.5;

    fn new(space: ColorSpace) -> Self {
        let of = |value: u8| match space {
            ColorSpace::Srgb => f64::from(value),
            ColorSpace::LinearHdr => {
                let (mut low, mut high) = (0.0, 1.0);
                for _ in 0..24 {
                    let middle = f64::midpoint(low, high);
                    if Self::curve(middle) * 255.0 < f64::from(value) {
                        low = middle;
                    } else {
                        high = middle;
                    }
                }
                (low * Self::RANGE + Self::DARKEST).exp2()
            }
        };
        let of = (0..=u8::MAX).map(of).collect();
        Self { space, of }
    }

    fn curve(x: f64) -> f64 {
        let terms = [15.5, -40.14, 31.96, -6.868, 0.4298, 0.1191, -0.00232];
        terms.iter().fold(0.0, |sum, term| sum * x + term)
    }

    /// The value from 0 to 255 that much light has in the finished picture.
    fn shown(&self, light: f64) -> f64 {
        match self.space {
            ColorSpace::Srgb => light,
            ColorSpace::LinearHdr => {
                let stops = light.max(1e-10).log2();
                let place = (stops - Self::DARKEST) / Self::RANGE;
                (Self::curve(place.clamp(0.0, 1.0)) * 255.0).clamp(0.0, 255.0)
            }
        }
    }

    /// What a picture this bright on average becomes with `share` of its light.
    fn dimmed(&self, brightness: f64, share: f64) -> f64 {
        self.shown(self.of[brightness.round() as usize] * share)
    }
}

fn is_shot(item: &ViewItem) -> bool {
    matches!(item.kind, LayerType::Video | LayerType::Image)
        && !item.is_mask
        && item.role.as_deref() != Some("logo")
}

/// The fix for words that no color and no other place makes readable: the least darkening of the
/// footage under them that does, or what to do by hand.
pub(crate) fn fix(
    view: &CheckView,
    provider: &CachedFrameProvider<'_>,
    words: &Words<'_>,
) -> FixSpec {
    let shots = |index: usize| -> Vec<&ViewItem> {
        let place = box_at(words.item, index);
        let under = |shot: &&ViewItem| {
            is_shot(shot)
                && shot.z < words.item.z
                && shot.samples.opacity[index] > GONE
                && overlap_area(view.visible_box_at(shot, index), place) > 0.0
                && !covered_at(view, shot, index)
        };
        view.items.iter().filter(under).collect()
    };
    let shots: Vec<(usize, Vec<&ViewItem>)> = (words.moments.iter())
        .map(|&index| (index, shots(index)))
        .collect();
    if shots.iter().all(|(_, shots)| shots.is_empty()) {
        return FixSpec::hint(
            "No footage lies behind the words, so there is nothing to darken: change the color of what is drawn behind them, move them to a plainer place, or give them another color.",
        );
    }
    let clip = (shots.iter().flat_map(|(_, shots)| shots)).any(|s| s.kind == LayerType::Video);
    let calmer = if clip {
        "Pick a calmer moment of the clip (mediaOffset)"
    } else {
        "Pick a calmer picture"
    };
    let by_hand = |why: &str| {
        FixSpec::hint(format!(
            "{why} {calmer}, move the words to another place, or give them another color."
        ))
    };
    let light = Light::new(view.scene.color_space);
    let moments: Option<Vec<Moment<'_>>> = (shots.into_iter())
        .map(|(index, shots)| moment(view, provider, words, &light, (index, shots)))
        .collect();
    let Some(moments) = moments else {
        return by_hand("The picture behind the words cannot be darkened for them alone.");
    };
    let Some((steps, color)) = least(words, &light, &moments) else {
        return by_hand(
            "The shot would have to lose more than 60% of its brightness for these words to read.",
        );
    };
    let darken = FixSpec::Darken {
        shots: merged(
            windows(view, words, &light, &moments, &steps),
            view.duration,
        ),
        auto: true,
    };
    let Some(color) = color else {
        return darken;
    };
    let fill = FixSpec::Item {
        item_id: words.item.id.clone(),
        properties: BTreeMap::from([("fill".to_string(), json!(color))]),
        auto: true,
        why: None,
    };
    FixSpec::Group {
        changes: vec![darken, fill],
        auto: true,
        push: false,
        why: Some(format!("darker footage behind the words, in {color}")),
    }
}

/// What was measured at one sample, `None` when darkening the shots there cannot be worked out:
/// the words lie half off them, or a shot is not the scene's own layer or plays in a loop.
fn moment<'a>(
    view: &CheckView,
    provider: &CachedFrameProvider<'_>,
    words: &Words<'_>,
    light: &Light,
    (index, shots): (usize, Vec<&'a ViewItem>),
) -> Option<Moment<'a>> {
    let frame = words.frames.get(&index)?;
    let place = box_at(words.item, index);
    let picture = pixels_behind(frame, place, view.width);
    let mut found = Moment {
        index,
        shots,
        picture,
        over: Vec::new(),
        most: 0,
    };
    let Some(lowest) = found.shots.iter().map(|shot| shot.z).min() else {
        return Some(found);
    };
    let covers = |shot: &&ViewItem| {
        overlap_area(view.visible_box_at(shot, index), place) >= ON_PICTURE * place.area()
    };
    let own = |shot: &&ViewItem| {
        let source = &shot.source;
        !shot.loops && source.component_path.is_none() && !source.component_background
    };
    if !found.shots.iter().any(covers) || !found.shots.iter().all(own) {
        return None;
    }
    let is_under = |item: &ViewItem| found.shots.iter().any(|shot| shot.id == item.id);
    let draws = |item: &&ViewItem| !item.is_mask && item.kind != LayerType::Group;
    let on_top = view.items.iter().filter(draws).any(|item| {
        item.z > lowest
            && !is_under(item)
            && !words.hide.contains(&item.id)
            && item.samples.opacity[index] > GONE
            && overlap_area(view.visible_box_at(item, index), place) > 0.0
    });
    if on_top {
        let below = view.items.iter().filter(draws);
        let below = below.filter(|item| item.z < lowest || is_under(item));
        let request = RenderFrameRequest {
            width: frame.width,
            height: frame.height,
            hide: (words.hide.iter().cloned())
                .chain(below.map(|item| item.id.clone()))
                .collect(),
            background: Some("#000000".to_string()),
            ..RenderFrameRequest::default()
        };
        let over = provider.render_once(&view.scene_id, view.times[index], &request);
        found.over = pixels_behind(&over.ok()?, place, view.width);
        if found.over.len() != found.picture.len() {
            return None;
        }
    }
    // What an earlier fix took out counts too.
    let spent = found.shots.iter().map(|shot| spent(view, shot, index));
    let now = brightness(frame, None);
    let first = light.dimmed(now, spent.fold(0.0, f64::max).exp2());
    let enough = |steps: &u32| light.dimmed(now, kept(*steps)) >= LEAST_KEPT * first;
    found.most = (0..=MOST_STEPS).take_while(enough).last().unwrap_or(0);
    Some(found)
}

/// Stops an earlier fix of this kind took out of a shot at a sample.
fn spent(view: &CheckView, shot: &ViewItem, index: usize) -> f64 {
    let Some(layer) = view.layer_of(&shot.id) else {
        return 0.0;
    };
    let ours = name_of(&layer.id);
    let stops: f64 = (effects_at(layer, view.times[index])
        .unwrap_or_default()
        .iter())
    .filter(|effect| effect.operation_id.starts_with(&ours))
    .filter_map(|effect| effect.parameters.get("stops")?.as_f64())
    .sum();
    (-stops).max(0.0)
}

/// The fewest steps each shot has to lose, by its id, and the color the words need with it when
/// their own does not do.
fn least<'a>(
    words: &Words<'a>,
    light: &Light,
    moments: &[Moment<'_>],
) -> Option<(HashMap<String, u32>, Option<&'a String>)> {
    let reads = |moment: &Moment<'_>, steps: u32, color: Option<&String>| {
        let mut behind = moment.darker(light, steps);
        with_halo(&mut behind, words.halo);
        let opacity = f64::from(words.item.samples.opacity[moment.index]);
        let passes = |color: &String| {
            contrast_over(color, opacity, &behind).is_some_and(|ratio| ratio >= words.required)
        };
        match color {
            Some(color) => passes(color),
            None => fill_colors_at(words.item, moment.index).iter().all(passes),
        }
    };
    let steps_with = |color: Option<&String>| -> Option<HashMap<String, u32>> {
        let mut steps: HashMap<String, u32> = HashMap::new();
        for moment in moments {
            let need = (0..=moment.most).find(|&steps| reads(moment, steps, color))?;
            for shot in &moment.shots {
                let known = steps.entry(shot.id.clone()).or_default();
                *known = need.max(*known);
            }
        }
        // A shot gets one darkness, so every moment has to read at the one its shots ended with.
        let all = moments.iter().all(|moment| {
            let steps = moment.shots.iter().map(|shot| steps[&shot.id]).max();
            let steps = steps.unwrap_or(0);
            steps <= moment.most && reads(moment, steps, color)
        });
        all.then_some(steps)
    };
    if let Some(steps) = steps_with(None) {
        return Some((steps, None));
    }
    let own = fill_colors_at(words.item, moments.first()?.index);
    let far = |color: &String| own.first().map_or(0.0, |own| color_distance(own, color));
    let most = |steps: &HashMap<String, u32>| steps.values().copied().max().unwrap_or(0);
    (words.palette.iter())
        .filter_map(|color| Some((steps_with(Some(color))?, color)))
        .min_by(|(a, one), (b, other)| {
            (most(a).cmp(&most(b))).then(far(one).total_cmp(&far(other)))
        })
        .map(|(steps, color)| (steps, Some(color)))
}

/// When each shot is dark: while the words are up on it. An ease that has no room inside the shot
/// is left out, and the shot is dark from its first frame or to its last.
fn windows(
    view: &CheckView,
    words: &Words<'_>,
    light: &Light,
    moments: &[Moment<'_>],
    steps: &HashMap<String, u32>,
) -> Vec<DarkenedShot> {
    let bright = (moments.iter())
        .filter_map(|moment| words.frames.get(&moment.index))
        .map(|frame| brightness(frame, None::<Rect>))
        .fold(0.0, f64::max);
    let frame = 1.0 / view.fps;
    let mut found = Vec::new();
    for (id, &steps) in steps.iter().filter(|(_, steps)| **steps > 0) {
        let Some(shot) = view.item_by_id(id) else {
            continue;
        };
        // As slow as luma_jump asks for.
        let lost = bright - light.dimmed(bright, kept(steps));
        let ease = (EASE_PEAK * lost * STEP_SPAN / STEP_LEVELS).max(LEAST_EASE);
        let shown = |index: usize| shot.samples.opacity[index] > GONE;
        let read = |index: usize| shown(index) && words.item.samples.opacity[index] > GONE;
        let span = |run: &crate::types::SampleRun| {
            let from = (view.times[run.from] - frame).max(0.0);
            (from, (view.times[run.to] + frame).min(view.duration))
        };
        let seen = runs(view.times.len(), shown);
        for run in runs(view.times.len(), read) {
            let Some(whole) = seen.iter().find(|s| s.from <= run.from && run.to <= s.to) else {
                continue;
            };
            let ((from, to), (first, last)) = (span(&run), span(whole));
            let (early, late) = (from - ease < first, to + ease > last);
            found.push(DarkenedShot {
                item_id: id.clone(),
                stops: -STEP * f64::from(steps),
                from: if early { first } else { from },
                to: if late { last } else { to },
                ease_in: if early { 0.0 } else { ease },
                ease_out: if late { 0.0 } else { ease },
            });
        }
    }
    found
}

/// One stretch instead of two on the same shot that would meet, as two add up to twice the dark.
fn merged(mut shots: Vec<DarkenedShot>, duration: f64) -> Vec<DarkenedShot> {
    shots.sort_by(|a, b| (a.item_id.cmp(&b.item_id)).then(a.from.total_cmp(&b.from)));
    let mut kept: Vec<DarkenedShot> = Vec::new();
    for shot in shots {
        match kept.last_mut() {
            Some(last)
                if last.item_id == shot.item_id
                    && shot.from - shot.ease_in <= last.to + last.ease_out =>
            {
                if shot.to >= last.to {
                    (last.to, last.ease_out) = (shot.to, shot.ease_out);
                }
                last.stops = last.stops.min(shot.stops);
                // The slower ease of the two, as the stretch is as dark as the darker one.
                let ease = (last.ease_in).max(shot.ease_in).max(last.ease_out);
                for own in [&mut last.ease_in, &mut last.ease_out] {
                    if *own > 0.0 {
                        *own = ease;
                    }
                }
            }
            _ => kept.push(shot),
        }
    }
    // A slower ease can have no room left in the scene.
    for shot in &mut kept {
        if shot.from < shot.ease_in {
            (shot.from, shot.ease_in) = (0.0, 0.0);
        }
        if shot.to + shot.ease_out > duration {
            (shot.to, shot.ease_out) = (duration, 0.0);
        }
    }
    kept
}

fn shots_of(fix: &mut FixSpec) -> Option<&mut Vec<DarkenedShot>> {
    match fix {
        FixSpec::Darken { shots, .. } => Some(shots),
        FixSpec::Group { changes, .. } => changes.iter_mut().find_map(shots_of),
        _ => None,
    }
}

/// Gives texts that are up on one shot at about the same time the same darkening of it. Each fix
/// still works alone, and the ids of its effects tell that two of them are the same.
pub(crate) fn share(findings: &mut [Finding], duration: f64) {
    let mut lists: Vec<&mut Vec<DarkenedShot>> = (findings.iter_mut())
        .filter_map(|finding| shots_of(finding.fix.as_mut()?))
        .collect();
    if lists.len() < 2 {
        return;
    }
    let all = merged(
        lists.iter().flat_map(|list| list.iter().cloned()).collect(),
        duration,
    );
    for list in &mut lists {
        let inside = |own: &DarkenedShot, whole: &DarkenedShot| {
            own.item_id == whole.item_id && own.from >= whole.from && own.to <= whole.to
        };
        let shared = all
            .iter()
            .filter(|whole| list.iter().any(|own| inside(own, whole)));
        **list = shared.cloned().collect();
    }
}

/// How the ids of a layer's darkening effects begin.
fn name_of(layer_id: &str) -> String {
    format!("{layer_id}.darken-")
}

/// What the effects that darken a shot are called.
pub const DARKER: &str = "Darker behind the words";

/// The effects that darken one shot, for a layer that is not made yet.
pub fn darker_effects(shot: &DarkenedShot) -> Vec<Value> {
    let named = effects(&shot.item_id, shot);
    named.into_iter().map(|(_, effect)| effect).collect()
}

/// The effects that darken one shot: `(name in the id, effect)`, eased in, held and eased out.
pub(crate) fn effects(layer_id: &str, shot: &DarkenedShot) -> Vec<(String, Value)> {
    // An effect already draws a thousandth of a second before its start. This much later, it never
    // draws together with the one before it, which would be a frame of twice the dark.
    const JOIN: f64 = 0.001;
    let begin = name_of(layer_id);
    let start = (shot.from * 100.0).round();
    let parts = [
        (
            "in",
            shot.from - shot.ease_in,
            shot.ease_in,
            0.0,
            shot.stops,
        ),
        (
            "hold",
            shot.from,
            shot.to - shot.from,
            shot.stops,
            shot.stops,
        ),
        ("out", shot.to, shot.ease_out, shot.stops, 0.0),
    ];
    let mut made: Vec<(String, Value)> = Vec::new();
    for (part, from, seconds, before, after) in parts {
        if seconds <= 0.0 {
            continue;
        }
        let milli = |seconds: f64| (seconds * 1000.0).round() / 1000.0;
        let late = if made.is_empty() { 0.0 } else { JOIN };
        let effect = json!({
            "kind": "effect",
            "effect": "color-grade",
            "name": DARKER,
            "start": milli(milli(from) + late),
            "duration": milli(milli(from + seconds) - milli(from) - late),
            "easing": [0.33, 0.0, 0.67, 1.0],
            "from": { "stops": milli(before) },
            "to": { "stops": milli(after) },
            "keepStill": "off",
        });
        made.push((format!("{begin}{start}-{part}"), effect));
    }
    made
}

#[cfg(test)]
mod tests {
    use cecil_anim::effects_at;
    use cecil_schema::{
        Animation, Document, Layer, LayerType, Paint, Scene, create_document, create_layer_with_id,
        create_scene_with_id,
    };

    use crate::pixels::{FrameProvider, RenderFrameRequest, RgbaFrame, brightness};
    use crate::types::{AutoFixSuggestion, CheckReport, QualityError};
    use crate::{CheckContext, CheckOptions, check_scene};

    const SECONDS: f64 = 10.0;

    /// Draws the scene's clip as fine bright and dark detail, under the clip's own grades.
    struct Footage(Scene);

    impl FrameProvider for Footage {
        fn render_rgba(
            &self,
            scene_id: &str,
            time: f64,
            width: u32,
            height: u32,
        ) -> Result<RgbaFrame, QualityError> {
            let request = RenderFrameRequest {
                width,
                height,
                ..RenderFrameRequest::default()
            };
            self.render_rgba_with_options(scene_id, time, &request)
        }

        fn render_rgba_with_options(
            &self,
            _scene_id: &str,
            time: f64,
            request: &RenderFrameRequest,
        ) -> Result<RgbaFrame, QualityError> {
            let clip = self.0.layers.iter().find(|layer| layer.id == "clip");
            let stops: f64 = (effects_at(clip.expect("the clip"), time).expect("its effects"))
                .iter()
                .filter_map(|effect| effect.parameters.get("stops")?.as_f64())
                .sum();
            let mut frame = RgbaFrame::solid(request.width, request.height, [0, 0, 0, 255]);
            if request.hide.iter().any(|id| id == "clip") {
                return Ok(frame);
            }
            for (at, pixel) in frame.pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let light = if (at + at / request.width as usize).is_multiple_of(2) {
                    250.0
                } else {
                    60.0
                };
                pixel[..3].fill((light * 2.0_f64.powf(stops)).round() as u8);
            }
            Ok(frame)
        }
    }

    fn words(id: &str, from: f64, to: f64) -> Layer {
        let mut layer = create_layer_with_id(LayerType::Text, id);
        layer.name = id.to_string();
        layer.text = "Out in spring".to_string();
        layer.fill = Paint::solid("#f2f4f8");
        layer.font_size = 64.0;
        [layer.x, layer.y, layer.width, layer.height] = [500.0, 480.0, 900.0, 90.0];
        layer.animations = [("hide", 0.0), ("show", from), ("hide", to)]
            .map(|(kind, start)| {
                let id = format!("{id}-{kind}-{start}");
                let made =
                    serde_json::json!({ "id": id, "name": "", "kind": kind, "start": start });
                serde_json::from_value(made).expect("an animation")
            })
            .into();
        layer
    }

    fn film(texts: Vec<Layer>) -> Document {
        let mut clip = create_layer_with_id(LayerType::Video, "clip");
        clip.name = "clip".to_string();
        clip.src = "/api/media/harbor.mp4".to_string();
        [clip.width, clip.height, clip.media_duration] = [1920.0, 1080.0, SECONDS];
        let mut scene = create_scene_with_id("s");
        [scene.width, scene.height, scene.duration] = [1920.0, 1080.0, SECONDS];
        scene.layers = vec![clip];
        scene.layers.extend(texts);
        let mut doc = create_document();
        doc.scenes = vec![scene];
        doc
    }

    fn check(doc: &Document, code: &str) -> CheckReport {
        let footage = Footage(doc.scenes[0].clone());
        let context = CheckContext::new().with_frame_provider(&footage);
        let options = CheckOptions {
            codes: Some(vec![code.to_string()]),
            ..CheckOptions::full()
        };
        check_scene(doc, &doc.scenes[0], &options, &context).expect("a report")
    }

    fn applied(doc: &Document, fix: &AutoFixSuggestion) -> Document {
        let mut doc = doc.clone();
        for op in &fix.ops {
            assert_eq!(op["op"], "add_animation", "{op}");
            assert_eq!(op["layerId"], "clip", "{op}");
            let made: Animation = serde_json::from_value(op["animation"].clone()).expect("reads");
            doc.scenes[0].layers[0].animations.push(made);
        }
        doc
    }

    #[test]
    fn words_over_busy_footage_darken_it_instead_of_getting_a_box() {
        let doc = film(vec![words("title", 4.0, 6.0)]);
        let report = check(&doc, "contrast");
        let fix = report
            .auto_fixes
            .first()
            .unwrap_or_else(|| panic!("{report:?}"));
        assert!(fix.auto, "{fix:?}");
        assert!(fix.ops.iter().all(|op| op["op"] != "add_layer"), "{fix:?}");

        let fixed = applied(&doc, fix);
        assert!(check(&fixed, "contrast").findings.is_empty());
        assert!(check(&fixed, "luma_jump").findings.is_empty());

        // Dark only around the words, and never by a jump.
        let light = |doc: &Document, time: f64| {
            let frame = Footage(doc.scenes[0].clone()).render_rgba("s", time, 32, 18);
            brightness(&frame.expect("a frame"), None)
        };
        for time in [1.0, 9.0] {
            assert_eq!(light(&fixed, time), light(&doc, time), "at {time}");
        }
        let share = light(&fixed, 5.0) / light(&doc, 5.0);
        assert!((0.5..0.6).contains(&share), "the least that reads: {share}");
        let lights: Vec<f64> = (0..300)
            .map(|k| light(&fixed, f64::from(k) / 30.0))
            .collect();
        for (at, pair) in lights.windows(7).enumerate() {
            let step = (pair[6] - pair[0]).abs();
            assert!(step <= 12.0, "{step} levels in 0.2 s from frame {at}");
        }
    }
    #[test]
    fn words_up_one_after_another_share_one_darkening_of_their_shot() {
        let doc = film(vec![words("first", 3.0, 4.5), words("second", 5.0, 6.5)]);
        let report = check(&doc, "contrast");
        let [first, second] = report.auto_fixes.as_slice() else {
            panic!("{:?}", report.auto_fixes);
        };
        assert_eq!(first.ops, second.ops);
        assert!(check(&applied(&doc, first), "contrast").findings.is_empty());
    }

    #[test]
    fn a_shot_is_never_darkened_until_nothing_is_left_of_it() {
        // See-through words stay hard to read over any light.
        let mut faint = words("title", 4.0, 6.0);
        faint.opacity = 0.4;
        let report = check(&film(vec![faint]), "contrast");
        let fix = report.auto_fixes.first().expect("a fix");
        assert!(!fix.auto && fix.ops.is_empty(), "{fix:?}");
        let hint = fix.hint.as_deref().unwrap_or_default();
        for choice in ["calmer moment", "another place", "another color"] {
            assert!(hint.contains(choice), "{hint}");
        }
    }
}
