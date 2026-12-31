//! What a model that watches for the agent gets of a video: its stills as a small video file.
//!
//! A model takes one picture for each second of a file. A video sent as it is loses all that is
//! shorter, and its times are a second off. So the file holds one still a second, several for each
//! real second, with the real time written under each.

use std::path::Path;

use cecil_render_gpu::FfmpegPipeConfig;
use cecil_render_gpu::ffmpeg_pipe::{
    FfmpegPipeEncoder, Mp4CodecChoice, PipeEncodeSpec, RgbaFrameBuffer, write_still_image,
};
use cecil_render_gpu::look::LookCanvas;
use cecil_schema::{Document, Scene};
use sha2::{Digest, Sha256};

use crate::AgentService;
use crate::stage_media::StageMedia;
use crate::types::AgentError;

/// Stills of one question. Each costs the model about 80 tokens.
const MOST_STILLS: f64 = 180.0;
/// A thing that lasts a tenth of a second is on one of them.
const MOST_A_SECOND: f64 = 12.0;
const LONG_EDGE: u32 = 640;
const CLOCK_H: u32 = 30;
/// About 50 KB for each still.
const BITRATE: u64 = 400_000;
const BLACK: [u8; 4] = [0, 0, 0, 0xff];
const WHITE: [u8; 4] = [0xff, 0xff, 0xff, 0xff];

/// The stills on one sheet, in rows of four: each keeps enough of its size to be read.
const ON_A_SHEET: usize = 12;
const IN_A_ROW: u32 = 4;
const SHEET_EDGE: u32 = 320;
const SHEET_QUALITY: u8 = 85;

/// How an app takes the stills.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shape {
    Film,
    Sheets,
}

/// The stills of one stretch, as files a model can take.
pub(crate) struct Stills {
    pub film: Option<Vec<u8>>,
    pub sheets: Vec<Vec<u8>>,
    pub a_second: f64,
    /// The same for the same pictures.
    pub key: String,
}

/// How many stills a stretch of this many seconds gets for each of its seconds.
pub(crate) fn a_second(seconds: f64) -> f64 {
    (MOST_STILLS / seconds).floor().clamp(1.0, MOST_A_SECOND)
}

fn times((from, to): (f64, f64), a_second: f64) -> Vec<f64> {
    let count = ((to - from) * a_second).ceil().max(1.0) as usize;
    (0..count).map(|i| from + i as f64 / a_second).collect()
}

/// `frame` over a strip with the time `at`.
fn with_clock(frame: &RgbaFrameBuffer, at: f64) -> Result<RgbaFrameBuffer, AgentError> {
    let (w, h) = (frame.width, frame.height);
    let even = |side: u32| side + side % 2;
    let mut canvas = LookCanvas::new(even(w), even(h + CLOCK_H), BLACK)?;
    canvas.draw_rgba(frame, None, 0, 0, w, h)?;
    canvas.draw_text(&format!("{at:05.2} s"), 8, h as i32 + 5, 3, WHITE);
    Ok(canvas.into_rgba())
}

/// Draws the stills of `span` and writes them to `path`, one for each second of the file.
fn write(
    media: &StageMedia,
    doc: &Document,
    scene: &Scene,
    times: &[f64],
    (path, codec): (&Path, Mp4CodecChoice),
) -> Result<String, AgentError> {
    let mut key = Sha256::new();
    let mut film: Option<FfmpegPipeEncoder> = None;
    let mut at = times.iter();
    crate::look::render_each(media, doc, scene, times, LONG_EDGE, false, |frame| {
        let still = with_clock(&frame, *at.next().unwrap_or(&0.0))?;
        key.update(&still.data);
        let film = match &mut film {
            Some(film) => film,
            None => {
                let mut spec = PipeEncodeSpec::mp4(still.width, still.height, 1.0, path);
                spec.mp4_codec = codec;
                spec.bitrate = Some(BITRATE);
                spec.frame_count = Some(times.len());
                let config = FfmpegPipeConfig::default();
                film.insert(FfmpegPipeEncoder::spawn(&config, &spec)?)
            }
        };
        Ok::<_, AgentError>(film.write_frame(&still.data)?)
    })?;
    if let Some(film) = film {
        film.finish()?;
    }
    Ok(format!("{:x}", key.finalize()))
}

/// Draws the stills of `span` onto sheets in `folder`.
fn write_sheets(
    media: &StageMedia,
    doc: &Document,
    scene: &Scene,
    times: &[f64],
    folder: &Path,
) -> Result<(String, Vec<Vec<u8>>), AgentError> {
    let mut key = Sha256::new();
    let mut sheets = Vec::new();
    let mut open: Vec<RgbaFrameBuffer> = Vec::new();
    let mut at = times.iter().enumerate();
    crate::look::render_each(media, doc, scene, times, SHEET_EDGE, false, |frame| {
        let (index, time) = at.next().unwrap_or((0, &0.0));
        let still = with_clock(&frame, *time)?;
        key.update(&still.data);
        open.push(still);
        if open.len() == ON_A_SHEET || index + 1 == times.len() {
            let path = folder.join(format!("{}.jpg", sheets.len()));
            write_still_image(&sheet(&open)?, &path, Some(SHEET_QUALITY))?;
            sheets.push(std::fs::read(&path)?);
            open.clear();
        }
        Ok::<_, AgentError>(())
    })?;
    Ok((format!("{:x}", key.finalize()), sheets))
}

/// `stills` side by side, left to right and then down.
fn sheet(stills: &[RgbaFrameBuffer]) -> Result<RgbaFrameBuffer, AgentError> {
    const GAP: u32 = 6;
    let (w, h) = stills.first().map_or((2, 2), |one| (one.width, one.height));
    let count = stills.len() as u32;
    let (across, down) = (count.min(IN_A_ROW), count.div_ceil(IN_A_ROW));
    let mut canvas = LookCanvas::new(across * (w + GAP), down * (h + GAP), WHITE)?;
    for (index, still) in (0u32..).zip(stills) {
        let (x, y) = (index % IN_A_ROW * (w + GAP), index / IN_A_ROW * (h + GAP));
        canvas.draw_rgba(still, None, x as i32, y as i32, w, h)?;
    }
    Ok(canvas.into_rgba())
}

/// The stills of `span` of the scene.
pub(crate) async fn stills(
    svc: &AgentService,
    doc: &Document,
    scene: &Scene,
    span: (f64, f64),
    shape: Shape,
) -> Result<Stills, AgentError> {
    let media = StageMedia::new(svc.media());
    let (doc, scene) = (doc.clone(), scene.clone());
    let made = tokio::task::spawn_blocking(move || {
        let folder = crate::import_jobs::download_folder("watch");
        std::fs::create_dir_all(&folder)?;
        let path = folder.join("stills.mp4");
        let a_second = a_second(span.1 - span.0);
        let times = times(span, a_second);
        if shape == Shape::Sheets {
            let made = write_sheets(&media, &doc, &scene, &times, &folder);
            let _ = std::fs::remove_dir_all(&folder);
            let (key, sheets) = made?;
            let film = None;
            return Ok(Stills {
                film,
                sheets,
                a_second,
                key,
            });
        }
        // A Mac whose own encoder is not free uses the other one.
        let made = write(&media, &doc, &scene, &times, (&path, Mp4CodecChoice::Auto))
            .or_else(|_| {
                write(
                    &media,
                    &doc,
                    &scene,
                    &times,
                    (&path, Mp4CodecChoice::Libx264),
                )
            })
            .and_then(|key| Ok((key, std::fs::read(&path)?)));
        let _ = std::fs::remove_dir_all(&folder);
        let (key, file) = made?;
        Ok::<_, AgentError>(Stills {
            film: Some(file),
            sheets: Vec::new(),
            a_second,
            key,
        })
    });
    made.await
        .map_err(|e| AgentError::Internal(format!("the stills worker failed: {e}")))?
}

/// What the model is told with the stills of `span`, and with the sound when there is one.
pub(crate) fn question(
    ask: &str,
    span: (f64, f64),
    a_second: f64,
    // Where the sharp sounds start, in seconds of the video; `None` without a sound.
    starts: Option<&[f64]>,
    shape: Shape,
) -> String {
    let (from, to) = span;
    let given = match starts {
        Some(_) => "Attached are the picture and the sound of the same stretch of a video",
        None => "Attached is the picture of a stretch of a video, which has no sound",
    };
    let sound = match starts {
        Some(starts) => {
            // Models hear what a sound is better than when it is.
            let when: Vec<String> = starts.iter().map(|at| format!("{at:.2}")).collect();
            let measured = match when.is_empty() {
                true => "no sound in it starts sharply".to_string(),
                false => format!("its sharp sounds start at {} s", when.join(", ")),
            };
            format!(
                " The sound plays at its real speed; its start is {from:.2} s on the clock. A \
                 computer measured that {measured}: take the times of sounds from there."
            )
        }
        None => String::new(),
    };
    let laid = match shape {
        Shape::Film => format!(
            "The picture is slowed down: each second of the file is one still, {a_second:.0} \
             stills for each real second."
        ),
        Shape::Sheets => format!(
            "The picture is given as sheets of stills, read left to right and then down: \
             {a_second:.0} stills for each real second."
        ),
    };
    format!(
        "You are the eyes and ears of someone who cannot watch video. {given} ({from:.2} to \
         {to:.2} s). {laid} The strip under it is a clock with the real \
         time and no part of the video: read every time from it.{sound} Answer their question \
         about it.\n\nTheir question: {ask}\n\nUse no tool, and do not look for files. Your first \
         line, alone: the answer in at most 8 everyday words. Then the details. Say only what you \
         really see and hear, also what is on one still only, in short lines, each with its real \
         start and end. Give words as they are written or said. Write \"unsure\" where you are not \
         sure, and \"nothing\" when what they ask about is not there. Do not judge whether the \
         video is good."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_stretch_gets_a_still_for_every_twelfth_of_a_second_and_a_long_one_fewer() {
        assert_eq!(a_second(4.0), 12.0);
        assert_eq!(a_second(60.0), 3.0);
        let at = times((2.0, 4.0), 12.0);
        assert_eq!((at.len(), at[0], at[12]), (24, 2.0, 3.0));
    }

    #[test]
    fn a_still_has_its_real_time_under_the_picture() {
        let red = RgbaFrameBuffer::solid(641, 361, [200, 0, 0, 255]).unwrap();
        let still = with_clock(&red, 7.5).unwrap();
        assert_eq!((still.width, still.height), (642, 392), "an even size");
        let at = |x: usize, y: usize| still.data[(y * 642 + x) * 4];
        assert_eq!(at(10, 10), 200, "the picture is whole");
        let ink = |x: usize| (366..390).any(|y| at(x, y) == 255);
        assert!((8..130).any(ink) && !(200..640).any(ink));
        let asks = question("What moves?", (2.0, 4.0), 12.0, None, Shape::Film);
        assert!(asks.contains("What moves?") && asks.contains("no sound"));
        let heard = |starts: &[f64]| question("?", (2.0, 4.0), 12.0, Some(starts), Shape::Sheets);
        assert!(heard(&[2.5, 3.0]).contains("sharp sounds start at 2.50, 3.00 s"));
        assert!(heard(&[]).contains("no sound in it starts sharply"));
    }
}
