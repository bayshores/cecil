//! `film name` to `cut`: what a script's window shows, as a video of 60 even frames a second. The
//! offscreen window has no pointer, so one is drawn where the script has it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use cecil_render_gpu::FfmpegPipeConfig;
use cecil_render_gpu::ffmpeg_pipe::{FfmpegPipeEncoder, PipeEncodeSpec};
use image::RgbaImage;
use tiny_skia::{
    FillRule, LineJoin, Paint, Path as Outline, PathBuilder, PixmapMut, Stroke, Transform,
};

const FPS: f64 = 60.0;
pub(super) const FRAME: Duration = Duration::from_nanos(1_000_000_000 / 60);
/// Enough for flat panels and small text to stay clean when a video zooms in on them.
const BITS_PER_SECOND: u64 = 60_000_000;

pub(super) struct Film {
    path: PathBuf,
    size: (u32, u32),
    encoder: FfmpegPipeEncoder,
}

impl Film {
    pub fn begin(out_dir: &Path, name: &str, first: &RgbaImage) -> Result<Self, String> {
        let path = out_dir.join(format!("{name}.mp4"));
        let size = first.dimensions();
        let spec = PipeEncodeSpec {
            bitrate: Some(BITS_PER_SECOND),
            ..PipeEncodeSpec::mp4(size.0, size.1, FPS, &path)
        };
        let encoder = FfmpegPipeEncoder::spawn(&FfmpegPipeConfig::default(), &spec)
            .map_err(|err| format!("film: {err}"))?;
        Ok(Self {
            path,
            size,
            encoder,
        })
    }

    /// Adds one frame. `pointer` is in points, `scale` is how many pixels a point has.
    pub fn add(
        &mut self,
        mut frame: RgbaImage,
        pointer: (f32, f32),
        scale: f32,
    ) -> Result<(), String> {
        if frame.dimensions() != self.size {
            return Err("film: the window changed its size".to_string());
        }
        draw_pointer(&mut frame, pointer, scale);
        self.encoder
            .write_frame(frame.as_raw())
            .map_err(|err| format!("film: {err}"))
    }

    pub fn cut(self) -> Result<String, String> {
        self.encoder
            .finish()
            .map_err(|err| format!("film: {err}"))?;
        Ok(self.path.display().to_string())
    }
}

/// The arrow of a Mac, its tip at 0, 0, in points.
fn arrow() -> Option<Outline> {
    let mut path = PathBuilder::new();
    path.move_to(0.0, 0.0);
    for (x, y) in [
        (0.0, 16.2),
        (3.7, 12.8),
        (6.1, 18.4),
        (8.7, 17.3),
        (6.3, 11.8),
        (11.4, 11.8),
    ] {
        path.line_to(x, y);
    }
    path.close();
    path.finish()
}

fn draw_pointer(frame: &mut RgbaImage, at: (f32, f32), scale: f32) {
    let (width, height) = frame.dimensions();
    let Some(mut pixels) = PixmapMut::from_bytes(frame, width, height) else {
        return;
    };
    let Some(arrow) = arrow() else { return };
    let place = Transform::from_scale(scale, scale).post_translate(at.0 * scale, at.1 * scale);
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color_rgba8(255, 255, 255, 255);
    let rim = Stroke {
        width: 2.2,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    pixels.stroke_path(&arrow, &paint, &rim, place, None);
    paint.set_color_rgba8(0, 0, 0, 255);
    pixels.fill_path(&arrow, &paint, FillRule::Winding, place, None);
}
