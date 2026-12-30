//! The pictures of the choices the agent asks about ("Pick an opening"), and one of them playing
//! on the big picture. Each choice of a sketch round is a short clip the engine already made
//! (`cecil_agent::try_clips`); a thread of its own reads them, one at a time.
//!
//! A clip plays over and over. It is heard once, the first time after the person pressed it, and the
//! picture then follows the sound; after that it goes on silent, at its own pace. While it has nothing in the
//! picture (an idea that ends before its clip does) the picture before stays. The thread waits while
//! nothing is asked and ends with the round.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

use cecil_render_gpu::FfmpegPipeConfig;
use cecil_render_gpu::ffmpeg_pipe::{FfmpegPipeDecoder, PipeDecodeOptions, probe_media};
use gpui::RenderImage;
use tokio::sync::mpsc;

use crate::shell::rgba_to_render_image;
use crate::stage_sound::{ClipSound, SoundClock};

/// Width of a choice's small picture.
const SMALL_W: u32 = 480;
/// The clips are drafts: no more than this is in them.
const LARGE_W: u32 = 1280;
const FPS: f64 = 24.0;

/// What the window asks of the thread.
enum Ask {
    /// Play this choice on the big picture, or only show it while motion is reduced. With `sound`
    /// it is heard once.
    Play {
        index: usize,
        still: bool,
        sound: Option<Box<dyn ClipSound>>,
        /// Only once, from this second on: the person compares by ear.
        once_from: Option<f64>,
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
        /// Its second in the clip.
        at: f64,
        image: Arc<RenderImage>,
    },
    /// The choice that played once is over.
    Over(usize),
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
        clips.play(0, still, None, None);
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

    pub fn play(
        &self,
        index: usize,
        still: bool,
        sound: Option<Box<dyn ClipSound>>,
        once_from: Option<f64>,
    ) {
        let _ = self.asks.send(Ask::Play {
            index,
            still,
            sound,
            once_from,
        });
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
    let mut taken: Vec<Pixels> = Vec::new();
    for (index, clip) in with_small.iter().enumerate() {
        let small = telling(|share| picture(&config, clip, SMALL_W, share), &taken);
        taken.extend(small.clone());
        if let Some(small) = small
            && let Some(image) = rgba_to_render_image(small.0, small.1, &small.2)
            && tx.send(ChoiceFrame::Small(index, image)).is_err()
        {
            return;
        }
    }
    let mut next = inbox.recv().ok();
    while let Some(ask) = next.take() {
        let Ask::Play {
            index,
            still,
            sound,
            once_from,
        } = ask
        else {
            next = inbox.recv().ok();
            continue;
        };
        let send = |first: bool, at: f64, (width, height, rgba): Pixels| {
            let Some(image) = rgba_to_render_image(width, height, &rgba) else {
                return true;
            };
            let large = ChoiceFrame::Large {
                index,
                first,
                at,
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
                && !send(true, 0.0, picture)
            {
                return;
            }
            next = match sound.map(|sound| hear_out(&*sound, inbox)) {
                Some(Played::Asked(ask)) => Some(ask),
                Some(Played::Gone) => return,
                _ => inbox.recv().ok(),
            };
            continue;
        }
        if let Some(from) = once_from {
            let mut first = true;
            let played = frames_of(&config, clip, from).map(|frames| {
                play_once(frames, inbox, sound.as_deref(), from, |at, pixels| {
                    send(std::mem::take(&mut first), at, pixels)
                })
            });
            next = match played {
                Some(Played::Asked(ask)) => Some(ask),
                Some(Played::Gone) => return,
                _ if tx.send(ChoiceFrame::Over(index)).is_err() => return,
                _ => inbox.recv().ok(),
            };
            continue;
        }
        match play_over(
            || frames_of(&config, clip, 0.0),
            small,
            inbox,
            sound,
            |f, p| send(f, 0.0, p),
        ) {
            Played::Asked(ask) => next = Some(ask),
            Played::Gone => return,
            Played::Out(_) => {}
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

/// The frames of a clip, one at a time; `None` when it cannot be read.
fn frames_of(
    config: &FfmpegPipeConfig,
    clip: &Path,
    from: f64,
) -> Option<impl FnMut() -> Option<Pixels> + use<>> {
    let options = PipeDecodeOptions {
        width: Some(LARGE_W),
        fps: Some(FPS),
        start_secs: (from > 0.0).then_some(from),
        ..PipeDecodeOptions::default()
    };
    let mut frames = FfmpegPipeDecoder::open(config, clip, &options).ok()?;
    Some(move || {
        let frame = frames.read_next_frame().ok()??;
        Some((frame.width, frame.height, frame.data))
    })
}

/// Plays a clip over and over, opened again each time, until something newer is asked for. One
/// that has no frames is not tried again. `send` gets each picture, and whether it is the first.
fn play_over<F: FnMut() -> Option<Pixels>>(
    mut open: impl FnMut() -> Option<F>,
    skip_blank: bool,
    inbox: &Receiver<Ask>,
    mut sound: Option<Box<dyn ClipSound>>,
    send: impl Fn(bool, Pixels) -> bool,
) -> Played {
    let mut first = true;
    while let Some(frames) = open() {
        let heard = sound.take();
        let played = play_once(frames, inbox, heard.as_deref(), 0.0, |_, pixels| {
            (skip_blank && is_blank(&pixels.2)) || send(std::mem::take(&mut first), pixels)
        });
        if !matches!(played, Played::Out(1..)) {
            return played;
        }
    }
    Played::Out(0)
}

/// Longer than this for a sound to start, and the clip goes on without it.
const SOUND_WAIT: Duration = Duration::from_secs(3);

/// How long the picture is on its way: from the sound while there is one, else from a clock of its
/// own. The sound's last moments run out while the picture stands on its last frame.
struct Pace<'a> {
    sound: Option<&'a dyn ClipSound>,
    began: Instant,
    /// The seconds played before `began`.
    before: f64,
}

impl<'a> Pace<'a> {
    fn start(sound: Option<&'a dyn ClipSound>, from: f64) -> Self {
        if let Some(sound) = sound {
            sound.play(from);
        }
        Self {
            sound,
            began: Instant::now(),
            before: from,
        }
    }

    /// The seconds played, or `None` while the sound is on its way.
    fn at(&mut self) -> Option<f64> {
        if let Some(sound) = self.sound {
            match sound.clock() {
                SoundClock::At(at) => {
                    self.before = at;
                    return Some(at);
                }
                SoundClock::Busy if self.began.elapsed() < SOUND_WAIT => return None,
                _ => {
                    // No sound, or it is over: the picture goes on from here by itself.
                    self.sound = None;
                    self.began = Instant::now();
                }
            }
        }
        Some(self.before + self.began.elapsed().as_secs_f64())
    }
}

/// Plays a clip once at its own pace, its first frame at the second `from`, unless something newer is asked for. With `sound` it is
/// heard, and the picture keeps to it: a frame that is late is left out.
fn play_once(
    mut frames: impl FnMut() -> Option<Pixels>,
    inbox: &Receiver<Ask>,
    sound: Option<&dyn ClipSound>,
    from: f64,
    mut show: impl FnMut(f64, Pixels) -> bool,
) -> Played {
    let mut count = 0;
    let mut pace = None;
    while let Some(pixels) = frames() {
        // The sound starts with the first picture, not while the clip is still being opened.
        let pace = pace.get_or_insert_with(|| Pace::start(sound, from));
        let due = from + count as f64 / FPS;
        let late = loop {
            let wait = match pace.at() {
                Some(at) if at >= due => break at - due > 2.0 / FPS,
                Some(at) => (due - at).min(1.0 / FPS),
                None => 0.005,
            };
            match inbox.recv_timeout(Duration::from_secs_f64(wait)) {
                Ok(ask) => return Played::Asked(ask),
                Err(RecvTimeoutError::Disconnected) => return Played::Gone,
                Err(RecvTimeoutError::Timeout) => {}
            }
        };
        // A newer ask takes over at once.
        match inbox.try_recv() {
            Ok(ask) => return Played::Asked(ask),
            Err(TryRecvError::Disconnected) => return Played::Gone,
            Err(TryRecvError::Empty) => {}
        }
        if !(late && pace.sound.is_some()) && !show(due, pixels) {
            return Played::Gone;
        }
        count += 1;
    }
    match sound.map(|sound| rest_of(sound, inbox)) {
        Some(Some(ended)) => ended,
        _ => Played::Out(count),
    }
}

/// Plays the sound alone, over a picture that stands still.
fn hear_out(sound: &dyn ClipSound, inbox: &Receiver<Ask>) -> Played {
    sound.play(0.0);
    rest_of(sound, inbox).unwrap_or(Played::Out(0))
}

/// Waits until the sound is over and lets the sound output go. `Some` when something newer came.
fn rest_of(sound: &dyn ClipSound, inbox: &Receiver<Ask>) -> Option<Played> {
    while matches!(sound.clock(), SoundClock::At(_) | SoundClock::Busy) {
        match inbox.recv_timeout(Duration::from_millis(20)) {
            Ok(ask) => return Some(Played::Asked(ask)),
            Err(RecvTimeoutError::Disconnected) => return Some(Played::Gone),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    sound.pause();
    None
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

/// The small picture of a clip: its middle, or another moment when a choice before it has that
/// same picture (two ideas may use one clip).
fn telling(at: impl Fn(f64) -> Option<Pixels>, taken: &[Pixels]) -> Option<Pixels> {
    let new = |one: &Pixels| !is_blank(&one.2) && !taken.iter().any(|other| alike(one, other));
    let moments = [0.5, 0.2, 0.8, 0.35, 0.65];
    (moments.iter().find_map(|share| at(*share).filter(new))).or_else(|| at(0.5))
}

/// Two pictures a person takes for the same one. Reads one pixel in 31.
fn alike(one: &Pixels, other: &Pixels) -> bool {
    if (one.0, one.1) != (other.0, other.1) {
        return false;
    }
    let sampled = |rgba: &[u8]| -> Vec<[u8; 4]> {
        (rgba.as_chunks::<4>().0.iter().step_by(31).copied()).collect()
    };
    let (one, other) = (sampled(&one.2), sampled(&other.2));
    let apart: u64 = (one.iter().zip(&other))
        .map(|(a, b)| {
            (0..3)
                .map(|part| u64::from(a[part].abs_diff(b[part])))
                .sum::<u64>()
        })
        .sum();
    apart < one.len() as u64 * 3 * ALIKE
}

/// The mean difference of a color (0 to 255) under which two pictures are one: the same clip a
/// moment later, or in another light, stays under it.
const ALIKE: u64 = 14;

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
    /// Two ideas may use one clip: the second shows another moment of it, if it has one.
    #[test]
    fn choices_that_share_a_clip_show_different_pictures() {
        let flat = |red: u8| {
            let row = [[red, 40, 40, 255], [40, red, 90, 255]].concat();
            (64, 64, row.repeat(64 * 32))
        };
        let clip = |share: f64| Some(flat(if share < 0.3 { 200 } else { 100 }));
        let first = telling(clip, &[]).expect("a picture");
        assert_eq!(first, flat(100));
        let second = telling(clip, std::slice::from_ref(&first)).expect("a picture");
        assert_eq!(second, flat(200));
        let same = telling(|_| Some(flat(100)), &[first]).expect("still a picture");
        assert_eq!(same, flat(100));
    }

    /// A sound that starts late, runs fast and ends before the picture does.
    struct Fast(std::sync::Mutex<(u32, Vec<&'static str>)>);

    impl ClipSound for std::sync::Arc<Fast> {
        fn play(&self, _: f64) {
            self.0.lock().unwrap().1.push("play");
        }
        fn pause(&self) {
            self.0.lock().unwrap().1.push("pause");
        }
        fn clock(&self) -> SoundClock {
            let asked = &mut self.0.lock().unwrap().0;
            *asked += 1;
            match *asked {
                1..=3 => SoundClock::Busy,
                4 => SoundClock::At(0.0),
                5..=8 => SoundClock::At(5.5 / FPS),
                _ => SoundClock::Ready,
            }
        }
    }

    /// The picture waits for the sound, leaves out what it is late for, and goes on after the
    /// sound is over. The next time round nothing is heard.
    #[test]
    fn a_pressed_choice_is_heard_once_and_the_picture_keeps_to_it() {
        let sound = Arc::new(Fast(std::sync::Mutex::new((0, Vec::new()))));
        let open = || {
            let mut left = 0..10_u8;
            Some(move || left.next().map(|at| (1, 1, vec![at, 0, 0, 255])))
        };
        let (_asks, inbox) = channel();
        let seen = std::cell::RefCell::new(Vec::new());
        let send = |_: bool, (_, _, pixels): Pixels| {
            seen.borrow_mut().push(pixels[0]);
            seen.borrow().len() < 9
        };
        play_over(open, false, &inbox, Some(Box::new(sound.clone())), send);
        assert_eq!(*seen.borrow(), [0, 4, 5, 6, 7, 8, 9, 0, 1]);
        assert_eq!(sound.0.lock().unwrap().1, ["play", "pause"]);
    }

    /// A mix goes on where the other one was, for the ear and for the eye.
    #[test]
    fn a_mix_starts_at_the_second_it_is_given() {
        struct From(std::sync::Mutex<Option<f64>>);
        impl ClipSound for &'static From {
            fn play(&self, from: f64) {
                *self.0.lock().unwrap() = Some(from);
            }
            fn pause(&self) {}
            fn clock(&self) -> SoundClock {
                SoundClock::Ready
            }
        }
        static SOUND: From = From(std::sync::Mutex::new(None));
        let mut left = 0..3_u8;
        let (_asks, inbox) = channel();
        let mut seen = Vec::new();
        let frames = || left.next().map(|at| (1, 1, vec![at, 0, 0, 255]));
        play_once(frames, &inbox, Some(&&SOUND), 5.0, |at, _| {
            seen.push((at * FPS).round() as i32);
            true
        });
        assert_eq!(*SOUND.0.lock().unwrap(), Some(5.0));
        assert_eq!(seen, [120, 121, 122]);
    }

    #[test]
    fn a_choice_plays_over_and_over_without_its_empty_end() {
        let drawn = |shade: u8| (0..=255).flat_map(|at| [at, shade, at, 255]).collect();
        let white = vec![255; 16 * 16 * 4];
        let clip: Vec<Vec<u8>> = vec![drawn(1), drawn(2), white.clone(), white];
        let open = || {
            let mut frames = clip.clone().into_iter();
            Some(move || Some((16, 16, frames.next()?)))
        };
        let (_asks, inbox) = channel();
        let seen = std::cell::RefCell::new(Vec::new());
        let send = |first: bool, (_, _, pixels): Pixels| {
            let mut seen = seen.borrow_mut();
            seen.push((first, pixels[1]));
            seen.len() < 5
        };
        play_over(open, true, &inbox, None, send);
        let twice_and_more = [(true, 1), (false, 2), (false, 1), (false, 2), (false, 1)];
        assert_eq!(*seen.borrow(), twice_and_more);
    }
}
