//! The pictures of the choices the agent asks about ("Pick an opening"), and one of them playing
//! on the big picture. Each choice of a sketch round is a short clip the engine already made
//! (`cecil_agent::try_clips`); a thread of its own reads them, one at a time.
//!
//! A clip plays over and over, at its own pace and without its sound. While it has nothing in the
//! picture (an idea that ends before its clip does) the picture before stays. The thread waits while
//! nothing is asked and ends with the round.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::time::Duration;

use cecil_render_gpu::FfmpegPipeConfig;
use cecil_render_gpu::ffmpeg_pipe::{FfmpegPipeDecoder, PipeDecodeOptions, probe_media};
use gpui::RenderImage;
use tokio::sync::mpsc;

use crate::shell::rgba_to_render_image;

/// Width of a choice's small picture.
const SMALL_W: u32 = 480;
/// The clips are drafts: no more than this is in them.
const LARGE_W: u32 = 1280;
const FPS: f64 = 24.0;

/// What the window asks of the thread.
enum Ask {
    /// Play this choice on the big picture, or only show it while motion is reduced.
    Play {
        index: usize,
        still: bool,
    },
    Stop,
}

/// What the thread sends back.
pub enum ChoiceFrame {
    /// The small picture of a choice.
    Small(usize, Arc<RenderImage>),
    /// The next picture of the playing choice.
    Large {
        index: usize,
        first: bool,
        image: Arc<RenderImage>,
    },
}

/// The clips of one round. Dropping it ends the thread.
pub struct ChoiceClips {
    asks: Sender<Ask>,
}

impl ChoiceClips {
    /// Starts reading `clips`, one file per choice in order; a file that is not there is a choice
    /// without a picture.
    pub fn start(clips: Vec<PathBuf>) -> (Self, mpsc::UnboundedReceiver<ChoiceFrame>) {
        Self::spawn(clips, true)
    }

    /// Plays one clip over and over until this is dropped, or only shows a picture of it.
    pub fn watch(clip: PathBuf, still: bool) -> (Self, mpsc::UnboundedReceiver<ChoiceFrame>) {
        let (clips, frames) = Self::spawn(vec![clip], false);
        clips.play(0, still);
        (clips, frames)
    }

    /// `small`: a small picture of each clip comes first.
    fn spawn(clips: Vec<PathBuf>, small: bool) -> (Self, mpsc::UnboundedReceiver<ChoiceFrame>) {
        let (asks, inbox) = channel();
        let (tx, rx) = mpsc::unbounded_channel();
        let started = std::thread::Builder::new()
            .name("cecil-choices".to_string())
            .spawn(move || read(&clips, small, &inbox, &tx));
        if let Err(error) = started {
            eprintln!("cecil: the choices cannot be read: {error}");
        }
        (Self { asks }, rx)
    }

    pub fn play(&self, index: usize, still: bool) {
        let _ = self.asks.send(Ask::Play { index, still });
    }

    pub fn stop(&self) {
        let _ = self.asks.send(Ask::Stop);
    }
}

fn read(
    clips: &[PathBuf],
    small: bool,
    inbox: &Receiver<Ask>,
    tx: &mpsc::UnboundedSender<ChoiceFrame>,
) {
    let config = FfmpegPipeConfig::default();
    let with_small = if small { clips } else { &[] };
    for (index, clip) in with_small.iter().enumerate() {
        if let Some(small) = middle(&config, clip, SMALL_W)
            && let Some(image) = rgba_to_render_image(small.0, small.1, &small.2)
            && tx.send(ChoiceFrame::Small(index, image)).is_err()
        {
            return;
        }
    }
    let mut next = inbox.recv().ok();
    while let Some(ask) = next.take() {
        let Ask::Play { index, still } = ask else {
            next = inbox.recv().ok();
            continue;
        };
        let send = |first: bool, (width, height, rgba): Pixels| {
            let Some(image) = rgba_to_render_image(width, height, &rgba) else {
                return true;
            };
            let large = ChoiceFrame::Large {
                index,
                first,
                image,
            };
            tx.send(large).is_ok()
        };
        let Some(clip) = clips.get(index) else {
            next = inbox.recv().ok();
            continue;
        };
        if still {
            if let Some(picture) = middle(&config, clip, LARGE_W)
                && !send(true, picture)
            {
                return;
            }
            next = inbox.recv().ok();
            continue;
        }
        let mut first = true;
        loop {
            let shown = match play_once(&config, clip, inbox, |pixels| {
                (small && is_blank(&pixels.2)) || send(std::mem::take(&mut first), pixels)
            }) {
                Played::Asked(ask) => {
                    next = Some(ask);
                    break;
                }
                Played::Gone => return,
                Played::Out(shown) => shown,
            };
            // A clip that cannot be read is not tried again.
            if shown == 0 {
                break;
            }
        }
        if next.is_none() {
            next = inbox.recv().ok();
        }
    }
}

/// How one play of a clip ended.
enum Played {
    /// To its end, after this many frames.
    Out(usize),
    Asked(Ask),
    Gone,
}

/// Plays a clip at its own pace, unless something newer is asked for.
fn play_once(
    config: &FfmpegPipeConfig,
    clip: &Path,
    inbox: &Receiver<Ask>,
    mut show: impl FnMut(Pixels) -> bool,
) -> Played {
    let options = PipeDecodeOptions {
        width: Some(LARGE_W),
        fps: Some(FPS),
        ..PipeDecodeOptions::default()
    };
    let Ok(mut frames) = FfmpegPipeDecoder::open(config, clip, &options) else {
        return Played::Out(0);
    };
    let mut shown = 0;
    while let Ok(Some(frame)) = frames.read_next_frame() {
        // A newer ask takes over at once.
        match inbox.try_recv() {
            Ok(ask) => return Played::Asked(ask),
            Err(TryRecvError::Disconnected) => return Played::Gone,
            Err(TryRecvError::Empty) => {}
        }
        if !show((frame.width, frame.height, frame.data)) {
            return Played::Gone;
        }
        shown += 1;
        match inbox.recv_timeout(Duration::from_secs_f64(1.0 / FPS)) {
            Ok(ask) => return Played::Asked(ask),
            Err(RecvTimeoutError::Disconnected) => return Played::Gone,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    Played::Out(shown)
}

type Pixels = (u32, u32, Vec<u8>);

/// Pictures of a clip, `width` wide: one from the middle of each of `count` equal parts. Waits for
/// ffmpeg: never on the window's thread.
pub(crate) fn pictures(clip: &Path, width: u32, count: usize) -> Vec<Arc<RenderImage>> {
    let config = FfmpegPipeConfig::default();
    let place = |part: usize| (part as f64 + 0.5) / count as f64;
    (0..count)
        .filter_map(|part| {
            let (w, h, pixels) = picture(&config, clip, width, place(part))?;
            crate::shell::rgba_to_render_image(w, h, &pixels)
        })
        .collect()
}

/// Every pixel has the same color, as after the last layer of a video ends. Reads one pixel in 31:
/// a real picture answers after the first few.
fn is_blank(rgba: &[u8]) -> bool {
    let mut pixels = rgba.as_chunks::<4>().0.iter().step_by(31);
    let Some(first) = pixels.next() else {
        return true;
    };
    pixels.all(|pixel| (0..3).all(|part| pixel[part].abs_diff(first[part]) <= 3))
}

/// The frame in the middle of a clip, where most openings have arrived.
fn middle(config: &FfmpegPipeConfig, clip: &Path, width: u32) -> Option<Pixels> {
    picture(config, clip, width, 0.5)
}

/// The frame `share` (0 to 1) into a clip.
fn picture(config: &FfmpegPipeConfig, clip: &Path, width: u32, share: f64) -> Option<Pixels> {
    if !clip.is_file() {
        return None;
    }
    let length = probe_media(config, clip).ok()?.duration_secs.unwrap_or(0.0);
    let options = PipeDecodeOptions {
        width: Some(width),
        start_secs: Some(length * share),
        max_frames: Some(1),
        ..PipeDecodeOptions::default()
    };
    let mut frames = FfmpegPipeDecoder::open(config, clip, &options).ok()?;
    let frame = frames.read_next_frame().ok()??;
    Some((frame.width, frame.height, frame.data))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The big picture never stops on a clip's last frame, and never shows a clip's empty end.
    #[test]
    fn a_choice_plays_over_and_over_without_its_empty_end() {
        let folder = std::env::temp_dir().join(format!("cecil-choice-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder");
        let clip = folder.join("T1-A.mp4");
        let made = std::process::Command::new(FfmpegPipeConfig::default().ffmpeg_path)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .args([
                "testsrc=size=64x36:rate=24:duration=0.125,tpad=stop=4:color=white",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&clip)
            .status();
        assert!(made.expect("ffmpeg").success());
        let (clips, mut frames) = ChoiceClips::start(vec![clip]);
        clips.play(0, false);
        let mut large = 0;
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while large < 7 && std::time::Instant::now() < until {
            match frames.try_recv() {
                Ok(ChoiceFrame::Large { image, .. }) => {
                    let pixels = image.as_bytes(0).expect("its pixels");
                    assert!(!is_blank(pixels), "a blank picture");
                    large += 1;
                }
                Ok(ChoiceFrame::Small(..)) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        drop(clips);
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(large, 7, "three frames, played more than twice");
    }
}
