//! `look {mode:"reference", ref, from, to?, crop?}`: a stretch of a reference seen large, frame by
//! frame, read from its video. The strips say how an edit is cut; an effect needs its edges, its
//! layers and the order things happen in.

use std::path::{Path, PathBuf};

use cecil_render_gpu::ffmpeg_pipe::RgbaFrameBuffer;
use cecil_render_gpu::look::LookCanvas;
use serde_json::{Value, json};

use crate::references::RefRecord;
use crate::types::{AgentError, ToolResponse};

/// At most this many pictures in one look, and this long a stretch.
const MOST_FRAMES: usize = 12;
const MOST_SECONDS: f64 = 8.0;
/// The long edge of one picture: alone, and among others.
const ALONE: f64 = 1280.0;
const TILE: f64 = 480.0;
const LABEL: u32 = 22;
const GROUND: [u8; 4] = [0x11, 0x12, 0x14, 255];

/// What to read: where it starts, how many pictures, how many a second.
#[derive(Debug, PartialEq)]
struct Plan {
    from: f64,
    count: usize,
    rate: f64,
}

/// Every frame of a short stretch, else [`MOST_FRAMES`] spread evenly over it.
fn plan(from: f64, to: Option<f64>, fps: f64, seconds: f64) -> Plan {
    let from = from.clamp(0.0, (seconds - 1.0 / fps).max(0.0));
    let long = (to.unwrap_or(from + 1.0) - from)
        .min(MOST_SECONDS)
        .min(seconds - from)
        .max(0.0);
    let every = (long * fps).round() as usize;
    let count = every.clamp(1, MOST_FRAMES);
    let rate = if every <= MOST_FRAMES {
        fps
    } else {
        count as f64 / long
    };
    Plan { from, count, rate }
}

/// `crop:[x, y, w, h]` in % of the picture, as shares of it.
fn part(input: &Value) -> Result<[f64; 4], AgentError> {
    if input["crop"].is_null() {
        return Ok([0.0, 0.0, 1.0, 1.0]);
    }
    let given: Vec<f64> = (input["crop"].as_array().into_iter().flatten())
        .filter_map(Value::as_f64)
        .map(|v| v / 100.0)
        .collect();
    match given[..] {
        [x, y, w, h]
            if x >= 0.0 && y >= 0.0 && w >= 0.02 && h >= 0.02 && x + w <= 1.0 && y + h <= 1.0 =>
        {
            Ok([x, y, w, h])
        }
        _ => Err(AgentError::InvalidInput(
            "crop is [x, y, w, h] in % of the reference's picture, inside it: crop:[30, 20, 40, 60]."
                .to_string(),
        )),
    }
}

/// The size of one picture: its long edge at most `edge`, never made larger than twice the file's.
fn tile((width, height): (f64, f64), edge: f64) -> (u32, u32) {
    let scale = (edge / width.max(height)).min(2.0);
    let even = |v: f64| ((v * scale / 2.0).round() as u32 * 2).max(2);
    (even(width), even(height))
}

fn columns(count: usize, (w, h): (u32, u32)) -> usize {
    let most = if h > w { 6 } else { 3 };
    count.min(most).max(1)
}

fn sheet(frames: &[RgbaFrameBuffer], plan: &Plan) -> Result<RgbaFrameBuffer, AgentError> {
    let (w, h) = (frames[0].width, frames[0].height);
    let across = columns(frames.len(), (w, h));
    let rows = frames.len().div_ceil(across);
    let mut canvas = LookCanvas::new(w * across as u32, (h + LABEL) * rows as u32, GROUND)?;
    for (index, frame) in frames.iter().enumerate() {
        let x = ((index % across) as u32 * w) as i32;
        let y = ((index / across) as u32 * (h + LABEL)) as i32;
        let at = plan.from + index as f64 / plan.rate;
        canvas.draw_text(&format!("{at:.2} s"), x + 6, y + 4, 2, [230, 230, 230, 255]);
        canvas.draw_rgba(frame, None, x, y + LABEL as i32, w, h)?;
    }
    Ok(canvas.into_rgba())
}

/// Whether this look asks for a stretch of the reference and not its strips.
pub(crate) fn asked(input: &Value) -> bool {
    input["from"].is_number()
}

/// `save` keeps the strips it finds and downloads nothing: only `measure` gets a video again.
fn gone_line(id: &str) -> String {
    let again = if crate::ref_fetch::from_web(id) {
        format!(
            "library {{topic:\"inspire\", name:\"measure {id}\"}} gets it again, then send this look again."
        )
    } else {
        "save the file again by its full path, then send this look again.".to_string()
    };
    format!("cecil no longer has the video of {id}, only its strips: {again}")
}

/// The picture of the stretch and the words under it.
pub(crate) async fn look_close(
    (data_dir, project_id, rev): (&Path, &str, u64),
    record: &RefRecord,
    input: &Value,
) -> Result<ToolResponse, AgentError> {
    let id = record.id.clone();
    let gone = || AgentError::InvalidInput(gone_line(&id));
    let file = (record.file.clone())
        .filter(|file| Path::new(file).is_file())
        .ok_or_else(gone)?;
    let [x, y, w, h] = part(input)?;
    let (from, to) = (input["from"].as_f64().unwrap_or(0.0), input["to"].as_f64());
    let (dir, pid) = (data_dir.to_path_buf(), project_id.to_string());
    let made = tokio::task::spawn_blocking(move || -> Result<(PathBuf, Plan), AgentError> {
        let unread =
            |why: String| AgentError::InvalidInput(format!("the reference's video: {why}"));
        let cfg = cecil_render_gpu::FfmpegPipeConfig::default();
        let probe = cecil_render_gpu::ffmpeg_pipe::probe_media(&cfg, Path::new(&file))
            .map_err(|e| unread(format!("it could not be read: {e}")))?;
        let size = (probe.width.zip(probe.height))
            .ok_or_else(|| unread("it has no picture".to_string()))?;
        let fps = probe.fps.filter(|fps| *fps > 1.0).unwrap_or(30.0);
        let plan = plan(from, to, fps, probe.duration_secs.unwrap_or(0.0));
        let edge = if plan.count == 1 { ALONE } else { TILE };
        let (tw, th) = tile((f64::from(size.0) * w, f64::from(size.1) * h), edge);
        // round=up: each picture is the last frame at or before its time, never a later one.
        let filter = format!(
            "fps={}:round=up,crop=iw*{w}:ih*{h}:iw*{x}:ih*{y},scale={tw}:{th}:flags=bicubic,format=rgba",
            plan.rate
        );
        let mut frames = Vec::new();
        crate::picture_pace::read_frames(
            &file,
            (plan.from, (plan.count as f64 + 1.0) / plan.rate),
            &filter,
            "rgba",
            (tw * th * 4) as usize,
            |frame| {
                if frames.len() < plan.count {
                    frames.push(RgbaFrameBuffer {
                        width: tw,
                        height: th,
                        data: frame.to_vec(),
                    });
                }
            },
        );
        if frames.is_empty() {
            return Err(unread(format!("no picture at {} s", plan.from)));
        }
        let image = sheet(&frames, &plan)?;
        let path = crate::look::cache_picture(&dir, &pid, "reference", rev, &image)?;
        let count = frames.len();
        Ok((path, Plan { count, ..plan }))
    })
    .await
    .map_err(|e| AgentError::Internal(format!("reference look failed: {e}")))??;
    let (path, plan) = made;
    let last = plan.from + (plan.count - 1) as f64 / plan.rate;
    let text = format!(
        "reference {id} close: {} pictures, {:.2} to {last:.2} s, {:.3} s apart.\nSay three things before you build: where it happens (a person, everyone, the ground, the whole frame), what that area looks like, and when it starts, peaks and ends. crop:[x, y, w, h] in % shows a part larger; a shorter stretch shows every frame.\nTake the effect, never their pictures, words or logo. Then build it on the person's clip and put both side by side: look {{mode:\"versus\", from:<s>, to:<s>, ref:\"{id}@{:.2}\"}}.",
        plan.count,
        plan.from,
        1.0 / plan.rate,
        plan.from,
    );
    let data = json!({
        "mode": "reference", "rev": rev, "ref": id, "path": path,
        "from": plan.from, "to": last, "frames": plan.count,
    });
    Ok(ToolResponse::ok(data, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_stretch_shows_every_frame_and_a_long_one_is_spread_evenly() {
        let short = plan(2.0, Some(2.2), 30.0, 10.0);
        assert_eq!((short.count, short.rate), (6, 30.0));
        let long = plan(2.0, Some(6.0), 30.0, 10.0);
        assert_eq!((long.count, long.rate), (12, 3.0));
        // One moment, past the end, and longer than one look holds.
        assert_eq!(plan(3.0, Some(3.0), 30.0, 10.0).count, 1);
        let late = plan(50.0, None, 25.0, 10.0);
        assert!((late.from - 9.96).abs() < 1e-9 && late.count == 1);
        assert_eq!(plan(0.0, Some(60.0), 30.0, 90.0).rate, 12.0 / MOST_SECONDS);
    }

    #[test]
    fn a_video_that_is_gone_is_measured_again_and_not_saved_again() {
        assert!(gone_line("tt:7715553333339000103").contains("measure tt:7715553333339000103"));
        assert!(gone_line("file:0123abcd").contains("full path"));
    }

    #[test]
    fn an_upright_reference_stays_upright_and_a_part_of_it_is_seen_larger() {
        assert_eq!(tile((360.0, 640.0), TILE), (270, 480));
        assert_eq!(columns(12, (270, 480)), 6);
        assert_eq!(columns(12, (480, 270)), 3);
        // A small part grows, though not past twice what the file holds.
        assert_eq!(tile((90.0, 160.0), TILE), (180, 320));
        assert_eq!(part(&json!({})).ok(), Some([0.0, 0.0, 1.0, 1.0]));
        let some = part(&json!({ "crop": [30, 20, 40, 60] })).ok();
        assert_eq!(some, Some([0.3, 0.2, 0.4, 0.6]));
        assert!(part(&json!({ "crop": [80, 0, 40, 100] })).is_err());
    }
}
