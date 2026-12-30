use super::*;
use crate::stage_media::StageMedia;
use crate::test_support::TempWorkspace;
use cecil_render_gpu::{GpuCompositor, RenderFrameOptions};
use cecil_schema::Paint;
use image::{Rgb, RgbImage};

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
        vec![[0.0, 0.1], [1.0, 0.8]]
    );
    // A clip with deeper blacks leaves the layer's own dark parts alone.
    assert_eq!(
        curve((0.1, 0.5), (0.0, 0.25), 1.0),
        vec![[0.0, 0.0], [0.5, 0.25], [1.0, 0.5]]
    );
    assert_eq!(
        curve((0.0, 1.0), (0.1, 0.8), 0.0),
        vec![[0.0, 0.0], [1.0, 1.0]]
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
    assert!(!has_clear_part(&frame, 160));
    frame[40_000..44_000].fill(0);
    assert!(has_clear_part(&frame, 160));
}

/// A scene of 320 x 180 for 4 s with the picture `clip` all over it, and a white card and the
/// picture `added` in front.
struct Set {
    _ws: TempWorkspace,
    svc: crate::AgentService,
    doc: Document,
}

const CARD: &str = "card";
const ADDED: &str = "added";

impl Set {
    /// None without a GPU: the shot is measured on rendered frames.
    async fn new(tag: &str, clip: RgbImage, added: RgbImage) -> Option<Self> {
        if GpuCompositor::new().is_err() {
            eprintln!("skipped: no GPU adapter here");
            return None;
        }
        let ws = TempWorkspace::new(tag);
        let svc = ws.service();
        let mut doc = cecil_schema::create_document();
        let scene = &mut doc.scenes[0];
        (scene.width, scene.height, scene.duration) = (320.0, 180.0, 4.0);
        scene.layers.clear();
        for (id, picture) in [("clip", &clip), (ADDED, &added)] {
            let file = ws.dir.join(format!("{id}.png"));
            picture.save(&file).expect("a picture");
            let made = crate::media_import::import_for_project(&svc, &file, None, None).await;
            let mut layer = cecil_schema::create_layer_with_id(LayerType::Image, id);
            layer.src = format!("/api/media/{}", made.expect("imported").record.id);
            (layer.x, layer.y, layer.width, layer.height) = (0.0, 0.0, 320.0, 180.0);
            scene.layers.push(layer);
        }
        scene.layers[1].visible = false;
        let mut card = cecil_schema::create_layer_with_id(LayerType::Rectangle, CARD);
        (card.x, card.y, card.width, card.height) = (20.0, 20.0, 60.0, 60.0);
        card.fill = Paint::Solid("#ffffff".into());
        scene.layers.push(card);
        Some(Self { _ws: ws, svc, doc })
    }

    fn layer(&mut self, id: &str) -> &mut Layer {
        let layers = &mut self.doc.scenes[0].layers;
        layers.iter_mut().find(|l| l.id == id).expect("a layer")
    }

    fn effect(&mut self, id: &str, key: &str, name: &str, params: Value) {
        let params = serde_json::from_value(params).expect("settings");
        let layer = self.layer(id);
        let made = create_effect_animation(key, layer, 0.0, 4.0, format!("{id}.{key}"), &params);
        let mut made = made.expect("an effect");
        made.name = name.into();
        layer.animations.push(Animation::Effect(made));
    }

    fn run(&mut self, op: Value) -> Result<String, String> {
        let done = apply(&self.svc, &self.doc, &op)?;
        self.doc = done.document;
        Ok(done.notes.join("\n"))
    }

    /// The green of the finished frame at two spots.
    fn seen(&self, spots: [(usize, usize); 2]) -> [i32; 2] {
        let media = StageMedia::new(self.svc.media());
        let mut compositor = media.compositor(&self.doc).expect("a GPU");
        let opts = RenderFrameOptions::default();
        let id = &self.doc.scenes[0].id;
        let frame = compositor.render_frame_rgba(&self.doc, id, 2.0, &opts, Some(&media));
        let frame = frame.expect("a frame");
        spots.map(|(x, y)| i32::from(frame[(y * 320 + x) * 4 + 1]))
    }
}

/// Left half and right half of one gray each, `wide` x 9/16 of it.
fn halves(wide: u32, left: u8, right: u8) -> RgbImage {
    RgbImage::from_fn(wide, wide * 9 / 16, |x, _| {
        Rgb([if x < wide / 2 { left } else { right }; 3])
    })
}

fn soft_picture() -> RgbImage {
    let frame = picture(5.0, 0.0);
    RgbImage::from_fn(320, 180, |x, y| {
        let at = ((y.min(159) * 160 + (x / 2).min(159)) * 4) as usize;
        Rgb([frame[at], frame[at + 1], frame[at + 2]])
    })
}

#[tokio::test]
async fn a_white_card_gets_the_white_of_the_shot_as_it_is_graded_in_any_color_space() {
    let Some(mut set) = Set::new("match-look", halves(320, 30, 200), halves(320, 0, 255)).await
    else {
        return;
    };
    let op = json!({ "layerId": CARD, "toId": "clip", "blur": false, "grain": false });
    let mut off = Vec::new();
    for space in [ColorSpace::Srgb, ColorSpace::LinearHdr] {
        set.doc.scenes[0].color_space = space;
        for graded in [false, true] {
            set.layer("clip").animations.clear();
            if graded {
                let half = json!({ "master": [[0.0, 0.0], [1.0, 0.45]] });
                set.effect("clip", "curves", "a grade", half);
            }
            set.run(op.clone()).expect("matched");
            let [card, white] = set.seen([(50, 50), (280, 90)]);
            if (card - white).abs() > 6 {
                off.push(format!(
                    "{space:?}, graded {graded}: card {card}, white {white}"
                ));
            }
        }
    }
    assert!(off.is_empty(), "{off:#?}");
}

#[tokio::test]
async fn taking_a_match_off_leaves_the_layer_as_it_was_on_a_copy_too() {
    let Some(mut set) = Set::new("match-off", soft_picture(), halves(320, 0, 255)).await else {
        return;
    };
    set.layer(CARD).blur = 2.0;
    set.effect(CARD, "glow", "my glow", json!({}));
    let before = set.layer(CARD).clone();
    let off = json!({ "layerId": CARD, "remove": true });
    for parts in [
        json!({ "light": false, "grain": false }),
        json!({ "grain": 2 }),
    ] {
        let mut op = parts;
        op["layerId"] = json!(CARD);
        op["toId"] = json!("clip");
        for _ in 0..2 {
            set.run(op.clone()).expect("matched");
            assert!(set.layer(CARD).blur > 4.0, "{}", set.layer(CARD).blur);
        }
        assert_eq!(set.layer(CARD).animations[0].name(), "my glow");
        set.run(off.clone()).expect("taken off");
        assert_eq!(*set.layer(CARD), before);
    }
    // A copy has its own ids. Its match is replaced and taken off all the same.
    let on = |id: &str| json!({ "layerId": id, "toId": "clip" });
    set.run(on(CARD)).expect("matched");
    let scene = set.doc.scenes[0].id.clone();
    let made = cecil_ops::duplicate_selection(
        &set.doc,
        &scene,
        &[CARD.into()],
        0.0,
        0.0,
        None,
        None,
        None,
    )
    .expect("a copy");
    set.doc = made.document;
    let copy = set.doc.scenes[0]
        .layers
        .last()
        .expect("the copy")
        .id
        .clone();
    assert_ne!(copy, CARD);
    let count = set.layer(CARD).animations.len();
    set.run(on(&copy)).expect("matched");
    assert_eq!(set.layer(&copy).animations.len(), count);
    set.run(json!({ "layerId": copy, "remove": true }))
        .expect("off");
    assert_eq!(
        (set.layer(&copy).animations.len(), set.layer(&copy).blur),
        (1, 2.0)
    );
    // A blur the person set after the match is theirs.
    set.layer(CARD).blur = 9.0;
    set.run(off).expect("taken off");
    assert_eq!(set.layer(CARD).blur, 9.0);
}

#[tokio::test]
async fn a_shot_is_measured_while_it_shows_and_never_when_it_is_black() {
    let Some(mut set) = Set::new("match-when", halves(320, 30, 200), halves(2400, 20, 240)).await
    else {
        return;
    };
    // The shot shows for the first second only, not in the middle of the scene.
    let hide = json!({ "id": "gone", "kind": "hide", "name": "Hide", "start": 1.0 });
    let hide = serde_json::from_value(hide).expect("a hide");
    set.layer("clip").animations.push(hide);
    let op = json!({ "layerId": CARD, "toId": "clip" });
    let told = set.run(op.clone()).expect("matched");
    let told: Value =
        serde_json::from_str(&told["match: ".len()..told.find('\n').unwrap_or(told.len())])
            .expect("a receipt");
    assert!(told["at"].as_f64().expect("a time") < 1.0, "{told}");
    let mut late = op.clone();
    late["at"] = json!(3);
    let refused = set.run(late).expect_err("it does not show then");
    assert!(refused.contains("not on screen at 3 s"), "{refused}");
    // An added picture over 2048 px is measured smaller.
    let big = json!({ "layerId": ADDED, "toId": "clip" });
    set.run(big).expect("matched");
    let black = json!({ "master": [[0.0, 0.0], [1.0, 0.02]] });
    set.effect("clip", "curves", "to black", black);
    let refused = set.run(op).expect_err("nothing to measure");
    assert!(refused.contains("too dark"), "{refused}");
}
