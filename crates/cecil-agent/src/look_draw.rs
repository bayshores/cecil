//! The scene drawn small at the times somebody wants to see.

use cecil_render_gpu::ffmpeg_pipe::RgbaFrameBuffer;
use cecil_render_gpu::look::{render_single_frame, tile_size};
use cecil_render_gpu::{CompositorFrameRenderer, RenderError, RenderFrameOptions};
use cecil_schema::{Document, Scene};

use crate::stage_media::StageMedia;

/// Render a list of `(time_secs)` samples using `GpuCompositor`.
pub(crate) fn render_times(
    media: &StageMedia,
    doc: &Document,
    scene: &Scene,
    times: &[f64],
    long_edge: u32,
    transparent: bool,
) -> Result<(Vec<RgbaFrameBuffer>, u32, u32), RenderError> {
    let (w, h, _) = tile_size(scene.width, scene.height, long_edge);
    let mut frames = Vec::with_capacity(times.len());
    render_each(media, doc, scene, times, long_edge, transparent, |frame| {
        frames.push(frame);
        Ok::<_, RenderError>(())
    })?;
    Ok((frames, w, h))
}

/// Hands over the scene at each of `times` as soon as it is drawn, so many never lie in memory.
pub(crate) fn render_each<E: From<RenderError>>(
    media: &StageMedia,
    doc: &Document,
    scene: &Scene,
    times: &[f64],
    long_edge: u32,
    transparent: bool,
    mut each: impl FnMut(RgbaFrameBuffer) -> Result<(), E>,
) -> Result<(), E> {
    let opts = RenderFrameOptions {
        fps: doc.fps.map(|r| r.as_f64()).unwrap_or(30.0),
        transparent_background: transparent,
        ..RenderFrameOptions::default()
    };
    let mut comp = media.compositor(doc)?;
    let mut renderer =
        CompositorFrameRenderer::new(&mut comp, doc, scene.id.clone(), opts, Some(media));
    for &t in times {
        let frame = render_single_frame(&mut renderer, t, scene.width, scene.height, long_edge)?;
        each(frame)?;
    }
    Ok(())
}

/// The scene at `times`, small, without the layers in `hide`.
pub(crate) fn render_hidden(
    media: &StageMedia,
    doc: &Document,
    scene: &Scene,
    times: &[f64],
    long_edge: u32,
    hide: &[String],
) -> Result<Vec<RgbaFrameBuffer>, RenderError> {
    let opts = RenderFrameOptions {
        fps: doc.fps.map(|r| r.as_f64()).unwrap_or(30.0),
        hide: hide.to_vec(),
        ..RenderFrameOptions::default()
    };
    let mut comp = media.compositor(doc)?;
    let mut renderer =
        CompositorFrameRenderer::new(&mut comp, doc, scene.id.clone(), opts, Some(media));
    times
        .iter()
        .map(|&t| render_single_frame(&mut renderer, t, scene.width, scene.height, long_edge))
        .collect()
}

/// Each `(time, long edge)` drawn in order with one renderer (look versus draws its rows at the
/// tile size and again at 640 px for the softness and accent lines).
pub(crate) fn render_sized(
    media: &StageMedia,
    doc: &Document,
    scene: &Scene,
    wanted: &[(f64, u32)],
) -> Result<Vec<RgbaFrameBuffer>, RenderError> {
    let opts = RenderFrameOptions {
        fps: doc.fps.map(|r| r.as_f64()).unwrap_or(30.0),
        ..RenderFrameOptions::default()
    };
    let mut comp = media.compositor(doc)?;
    let mut renderer =
        CompositorFrameRenderer::new(&mut comp, doc, scene.id.clone(), opts, Some(media));
    wanted
        .iter()
        .map(|&(t, edge)| render_single_frame(&mut renderer, t, scene.width, scene.height, edge))
        .collect()
}
