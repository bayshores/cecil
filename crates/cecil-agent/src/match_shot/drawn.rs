//! A layer's picture as the video shows it, drawn alone: with its grade, a look and its groups'
//! effects, without its moves, the scene's camera and the finish that lies over every layer alike.

use cecil_anim::{OVER_FINISH, hidden_ranges, shown_range};
use cecil_render_gpu::{GpuCompositor, RenderFrameOptions};
use cecil_schema::{Animation, Document, Layer, LayerType, MediaFreeze, Scene};
use serde_json::json;

use crate::stage_media::StageMedia;

/// The largest side that is drawn, and of a video file that is read (cecil never decodes 4K here).
const MAX_SIDE: f64 = 2048.0;

/// Frames (RGBA, colors not multiplied by alpha), their width and height, and how many scene
/// pixels one of theirs is.
pub(super) struct Frames {
    pub all: Vec<Vec<u8>>,
    pub width: usize,
    pub height: usize,
    pub scale: f64,
}

pub(super) struct Drawer {
    media: StageMedia,
    compositor: GpuCompositor,
}

impl Drawer {
    pub fn new(svc: &crate::AgentService, doc: &Document) -> Result<Self, String> {
        let media = StageMedia::new(svc.media());
        let compositor = media.compositor(doc).map_err(|e| {
            format!("match_shot measures drawn frames, and cecil's renderer could not start here ({e}). Nothing was changed.")
        })?;
        Ok(Self { media, compositor })
    }

    /// The picture of `layer` around scene time `at`, with the effects of `worn_by` (itself, or
    /// the cut-out that was made from it). Colors are sRGB values in every color space.
    pub fn frames(
        &mut self,
        scene: &Scene,
        layer: &Layer,
        worn_by: &Layer,
        at: f64,
    ) -> Result<Frames, String> {
        self.small_enough(layer)?;
        let mut alone = layer.clone();
        let (w, h) = (
            (layer.width * worn_by.scale_x.abs()).max(1.0),
            (layer.height * worn_by.scale_y.abs()).max(1.0),
        );
        (alone.x, alone.y, alone.width, alone.height) = (0.0, 0.0, w, h);
        (alone.scale_x, alone.scale_y) = (1.0, 1.0);
        (alone.rotation, alone.skew_x, alone.z) = (0.0, 0.0, 0.0);
        (alone.skew_y, alone.rotate_x, alone.rotate_y) = (None, None, None);
        (alone.pin, alone.depth_cut, alone.stand) = (None, None, None);
        (alone.parent_id, alone.anchor) = (None, None);
        (alone.visible, alone.is_mask, alone.opacity) = (true, false, 1.0);
        alone.blend_mode = "normal".into();
        alone.media_freeze = MediaFreeze::Both;
        // Over the finish, a layer is not tone-mapped: what comes back is its own light.
        alone.extra.insert(OVER_FINISH.into(), json!(true));
        alone.animations = with_groups(scene, worn_by)
            .into_iter()
            .flat_map(|l| &l.animations)
            // A program that reads other layers has nothing to read here.
            .filter(|a| matches!(a, Animation::Effect(e) if e.inputs.is_empty()))
            .cloned()
            .collect();
        let mut own = scene.clone();
        (own.width, own.height) = (w, h);
        (own.finish, own.letterbox, own.time_bend) = (None, None, None);
        own.layers = vec![alone];
        let mut doc = cecil_schema::create_document();
        doc.scenes = vec![own];

        let smaller = (MAX_SIDE / w.max(h)).min(1.0);
        let size = |side: f64| (side * smaller).round().max(1.0) as u32;
        let (width, height) = (size(w), size(h));
        let options = RenderFrameOptions {
            width: Some(width),
            height: Some(height),
            transparent_background: true,
            ..RenderFrameOptions::default()
        };
        let moments = if layer.layer_type == LayerType::Video {
            3
        } else {
            1
        };
        self.media.forget_problems();
        let mut all = Vec::new();
        for i in 0..moments {
            let time = at + f64::from(i) / 30.0;
            let media = Some(&self.media as &dyn cecil_render_gpu::ExternalLayerSource);
            let drawn =
                self.compositor
                    .render_frame_rgba(&doc, &doc.scenes[0].id, time, &options, media);
            let mut frame =
                drawn.map_err(|e| format!("\"{}\" could not be drawn: {e}", layer.name))?;
            divide_by_alpha(&mut frame);
            all.push(frame);
        }
        if let Some(problem) = self.media.problems().first() {
            return Err(format!("\"{}\" could not be read: {problem}", layer.name));
        }
        Ok(Frames {
            all,
            width: width as usize,
            height: height as usize,
            scale: 1.0 / smaller,
        })
    }

    /// Pictures of any size are drawn smaller; a big video would have to be decoded whole.
    fn small_enough(&self, layer: &Layer) -> Result<(), String> {
        if layer.layer_type != LayerType::Video {
            return Ok(());
        }
        let record = cecil_store::parse_media_source(&layer.src)
            .and_then(|file| self.media.library().read_record(&file.id).ok().flatten());
        let side = |key: &str| {
            let value = record.as_ref().and_then(|r| r.extra.get(key));
            value.and_then(serde_json::Value::as_f64).unwrap_or(0.0)
        };
        let (w, h) = (side("width"), side("height"));
        if w.max(h) > MAX_SIDE {
            return Err(format!(
                "\"{}\" is {w}\u{d7}{h}; match_shot reads videos up to {MAX_SIDE} px. Import a 1080p copy and use it.",
                layer.name
            ));
        }
        Ok(())
    }
}

fn divide_by_alpha(frame: &mut [u8]) {
    for p in frame.as_chunks_mut::<4>().0 {
        if p[3] > 0 && p[3] < 255 {
            let alpha = f64::from(p[3]) / 255.0;
            for c in &mut p[..3] {
                *c = (f64::from(*c) / alpha).round().min(255.0) as u8;
            }
        }
    }
}

/// The layer, then the groups it is in, the nearest first.
fn with_groups<'a>(scene: &'a Scene, layer: &'a Layer) -> Vec<&'a Layer> {
    let mut chain = vec![layer];
    while let Some(id) = chain[chain.len() - 1].parent_id.as_deref()
        && let Some(group) = scene.layers.iter().find(|l| l.id == id)
        && !chain.iter().any(|l| l.id == group.id)
    {
        chain.push(group);
    }
    chain
}

/// Whether a layer and its groups show at a time. One switched off by hand counts as showing: the
/// clip a cut-out came from is kept that way.
pub(super) fn on_screen(scene: &Scene, layer: &Layer, time: f64) -> bool {
    let end = scene.duration;
    with_groups(scene, layer).into_iter().all(|l| {
        shown_range(l, end).is_some_and(|(from, to)| from <= time && time < to)
            && !hidden_ranges(&l.animations, end)
                .iter()
                .any(|(from, to)| *from <= time && time < *to)
    })
}
