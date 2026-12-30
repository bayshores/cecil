//! Plays the video's sound under the stage, or the sound of one clip the person picks from. One thread decodes and mixes it and owns the sound
//! output; while it plays, its clock is the one the picture follows.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use cecil_agent::song_parts::{not_split_yet, split_later};
use cecil_agent::stage_media::scene_sound_now;
use cecil_audio::{AudioMixer, DecodedClipCache, LiveAudioEngine, MixerTrack, TransportState};
use cecil_schema::{Document, LayerType};
use cecil_store::MediaLibrary;

/// Decoded sound kept between edits, oldest use dropped first.
const KEPT_SOUND_BYTES: usize = 256 * 1024 * 1024;

/// How often the thread looks whether a song is split. Only while one is being split.
const LOOK_AGAIN: Duration = Duration::from_millis(500);

const SILENT: u8 = 0;
const READY: u8 = 1;
const PLAYING: u8 = 2;

enum Order {
    Scene(Arc<Document>, usize),
    /// The sound of a file of its own, in place of the video's.
    Clip(PathBuf),
    Play(f64),
    Seek(f64),
    Pause,
}

struct Shared {
    state: AtomicU8,
    /// Play, seek and pause orders given and done: the clock is only true when they are equal.
    given: AtomicU64,
    done: AtomicU64,
    problems: Mutex<Vec<String>>,
}

/// Where the sound is, for the picture to follow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SoundClock {
    /// Nothing sounds: the picture keeps its own time.
    Silent,
    /// The sound is ready and waits for `play`.
    Ready,
    /// An order is on its way to the sound output: hold the picture for a moment.
    Busy,
    At(f64),
}

/// Handle to the sound thread. The thread ends when this is dropped.
pub struct StageSound {
    orders: mpsc::Sender<Order>,
    shared: Arc<Shared>,
    transport: Arc<TransportState>,
    /// The sound of the document last sent, so an edit that changes no sound mixes nothing.
    heard: String,
}

impl StageSound {
    /// `None` when the thread cannot start.
    pub fn start(library: MediaLibrary) -> Option<Self> {
        let (orders, inbox) = mpsc::channel();
        let shared = Arc::new(Shared {
            state: AtomicU8::new(SILENT),
            given: AtomicU64::new(0),
            done: AtomicU64::new(0),
            problems: Mutex::new(Vec::new()),
        });
        let (transport_tx, transport_rx) = mpsc::channel();
        let worker = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("cecil-sound".to_string())
            .spawn(move || {
                // Made here: the sound output cannot move between threads.
                let engine = LiveAudioEngine::new(AudioMixer::default_48k());
                if transport_tx.send(engine.transport()).is_ok() {
                    run(engine, &library, &inbox, &worker);
                }
            })
            .ok()?;
        Some(Self {
            orders,
            shared,
            transport: transport_rx.recv().ok()?,
            heard: String::new(),
        })
    }

    fn give(&self, order: Order) {
        self.shared.given.fetch_add(1, Ordering::AcqRel);
        let _ = self.orders.send(order);
    }

    /// The sound of scene `scene_index` of `document`, the scene the stage shows.
    pub fn set_document(&mut self, document: &Arc<Document>, scene_index: usize) {
        let heard = sound_of(document, scene_index);
        if heard != self.heard {
            self.heard = heard;
            let _ = self
                .orders
                .send(Order::Scene(Arc::clone(document), scene_index));
        }
    }

    /// The sound of the clip at `path`, in place of the video's until the next `set_document`.
    /// Whoever plays its pictures plays it with what this gives.
    pub fn set_clip(&mut self, path: &Path) -> ClipPlayer {
        self.heard = format!("clip {}", path.display());
        self.give(Order::Clip(path.to_path_buf()));
        ClipPlayer {
            orders: self.orders.clone(),
            shared: Arc::clone(&self.shared),
            transport: Arc::clone(&self.transport),
        }
    }

    pub fn play(&self, from_secs: f64) {
        self.give(Order::Play(from_secs));
    }

    pub fn seek(&self, secs: f64) {
        self.give(Order::Seek(secs));
    }

    pub fn pause(&self) {
        self.give(Order::Pause);
    }

    pub fn clock(&self) -> SoundClock {
        let state = self.shared.state.load(Ordering::Acquire);
        if state == SILENT {
            return SoundClock::Silent;
        }
        if self.shared.done.load(Ordering::Acquire) != self.shared.given.load(Ordering::Acquire) {
            return SoundClock::Busy;
        }
        match state {
            PLAYING => SoundClock::At(self.transport.current_time_seconds()),
            _ => SoundClock::Ready,
        }
    }

    /// What could not be heard since the last call, one plain sentence each.
    pub fn take_problems(&self) -> Vec<String> {
        std::mem::take(
            &mut *self
                .shared
                .problems
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }
}

/// The sound of one clip, for the thread that plays its pictures.
pub struct ClipPlayer {
    orders: mpsc::Sender<Order>,
    shared: Arc<Shared>,
    transport: Arc<TransportState>,
}

impl ClipPlayer {
    fn give(&self, order: Order) {
        self.shared.given.fetch_add(1, Ordering::AcqRel);
        let _ = self.orders.send(order);
    }
}

/// A sound that plays with the pictures of a clip.
pub trait ClipSound: Send {
    /// From this second on.
    fn play(&self, from: f64);
    fn pause(&self);
    /// Where it is. `Silent` only once it is known that there is none.
    fn clock(&self) -> SoundClock;
}

impl ClipSound for ClipPlayer {
    fn play(&self, from: f64) {
        self.give(Order::Play(from));
    }

    fn pause(&self) {
        self.give(Order::Pause);
    }

    fn clock(&self) -> SoundClock {
        if self.shared.done.load(Ordering::Acquire) != self.shared.given.load(Ordering::Acquire) {
            return SoundClock::Busy;
        }
        match self.shared.state.load(Ordering::Acquire) {
            SILENT => SoundClock::Silent,
            PLAYING if self.transport.is_playing() => {
                SoundClock::At(self.transport.current_time_seconds())
            }
            _ => SoundClock::Ready,
        }
    }
}

/// Everything in a document that changes how it sounds.
fn sound_of(document: &Document, scene_index: usize) -> String {
    let Some(scene) = document.scenes.get(scene_index) else {
        return String::new();
    };
    let layers: Vec<_> = scene
        .layers
        .iter()
        .filter(|l| matches!(l.layer_type, LayerType::Audio | LayerType::Video))
        .collect();
    if layers.is_empty() {
        return String::new();
    }
    let layers = serde_json::to_string(&layers).unwrap_or_default();
    format!("{} {} {} {layers}", document.id, scene.id, scene.duration)
}

fn run(
    mut engine: LiveAudioEngine,
    library: &MediaLibrary,
    inbox: &mpsc::Receiver<Order>,
    shared: &Shared,
) {
    let cache = DecodedClipCache::new(KEPT_SOUND_BYTES, cecil_audio::OUTPUT_SAMPLE_RATE);
    let problem = |text: String| {
        shared
            .problems
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(text);
    };
    let mut has_sound = false;
    let mut pending_non_seek: Option<Order> = None;
    // Songs that play in parts (stemMix) are split on a thread of their own. They play whole
    // until then, and the scene is mixed again when it is done.
    let mut splitting: Option<JoinHandle<Vec<String>>> = None;
    let mut playing: Option<(Arc<Document>, usize)> = None;
    loop {
        let mut may_split = true;
        let order = if let Some(next) = pending_non_seek.take() {
            next
        } else if splitting.is_none() {
            match inbox.recv() {
                Ok(next) => next,
                Err(_) => break,
            }
        } else {
            match inbox.recv_timeout(LOOK_AGAIN) {
                Ok(next) => next,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let Some(done) = splitting.take_if(|thread| thread.is_finished()) else {
                        continue;
                    };
                    let failed = done.join().unwrap_or_default();
                    // What just failed is only tried again after the next change of the sound.
                    may_split = failed.is_empty();
                    failed.into_iter().for_each(problem);
                    match playing.clone() {
                        Some((document, scene_index)) => Order::Scene(document, scene_index),
                        None => continue,
                    }
                }
            }
        };
        match order {
            Order::Scene(document, scene_index) => {
                playing = Some((Arc::clone(&document), scene_index));
                let Some(scene) = document.scenes.get(scene_index) else {
                    continue;
                };
                let songs = not_split_yet(library, scene);
                if may_split && splitting.is_none() && !songs.is_empty() {
                    match split_later(library, songs) {
                        Ok(thread) => splitting = Some(thread),
                        Err(error) => problem(format!("A song could not be split: {error}")),
                    }
                }
                let mix = scene_sound_now(library, scene, &cache);
                mix.problems.into_iter().for_each(problem);
                has_sound = !mix.mixer.tracks().is_empty();
                if !has_sound {
                    engine.pause();
                    engine.stop_hardware_output();
                    shared.state.store(SILENT, Ordering::Release);
                } else {
                    engine.replace_mixer(mix.mixer);
                    engine.set_duration_seconds(scene.duration);
                    let _ = shared.state.compare_exchange(
                        SILENT,
                        READY,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    );
                }
                continue;
            }
            Order::Clip(path) => {
                // The parts of the video's song are not waited for under a clip.
                playing = None;
                let sound = match cache.get_or_decode(&path) {
                    Ok(sound) => Some(sound).filter(|sound| !sound.left.is_empty()),
                    Err(error) => {
                        problem(format!("This version has no sound to play: {error}"));
                        None
                    }
                };
                has_sound = sound.is_some();
                engine.pause();
                if let Some(sound) = sound {
                    let mut mixer = AudioMixer::default_48k();
                    mixer.add_track(MixerTrack::new("clip", sound));
                    engine.replace_mixer(mixer);
                } else {
                    engine.stop_hardware_output();
                }
                let state = if has_sound { READY } else { SILENT };
                shared.state.store(state, Ordering::Release);
            }
            Order::Play(from) if shared.state.load(Ordering::Acquire) != SILENT => {
                engine.seek(from);
                match engine.start_hardware_output() {
                    Ok(()) => {
                        engine.play();
                        shared.state.store(PLAYING, Ordering::Release);
                    }
                    Err(error) => {
                        problem(format!("The sound cannot be played: {error}"));
                        shared.state.store(SILENT, Ordering::Release);
                    }
                }
            }
            Order::Play(_) => {}
            Order::Seek(mut to) => {
                while let Ok(next) = inbox.try_recv() {
                    match next {
                        Order::Seek(newer) => {
                            to = newer;
                            shared.done.fetch_add(1, Ordering::AcqRel);
                        }
                        other => {
                            pending_non_seek = Some(other);
                            break;
                        }
                    }
                }
                engine.seek(to);
                // The end of the video stops the engine; a step back plays on.
                if shared.state.load(Ordering::Acquire) == PLAYING {
                    engine.play();
                }
            }
            Order::Pause => {
                engine.pause();
                // An open output keeps the sound hardware awake, so it is closed while paused.
                engine.stop_hardware_output();
                let state = if has_sound { READY } else { SILENT };
                shared.state.store(state, Ordering::Release);
            }
        }
        shared.done.fetch_add(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_edit_that_changes_the_sound_mixes_it_again() {
        let mut scene = cecil_schema::create_scene();
        let mut document = cecil_schema::create_document();
        document.scenes.clear();
        assert_eq!(sound_of(&document, 0), "");
        scene.layers = vec![
            cecil_schema::create_layer(LayerType::Text),
            cecil_schema::create_layer(LayerType::Audio),
        ];
        document.scenes = vec![scene];
        let before = sound_of(&document, 0);
        document.scenes[0].layers[0].x += 10.0;
        assert_eq!(sound_of(&document, 0), before);
        document.scenes[0].layers[1].volume = 0.5;
        assert_ne!(sound_of(&document, 0), before);
        // The stage on another scene hears that scene's sound.
        let mut second = cecil_schema::create_scene();
        second.layers = vec![cecil_schema::create_layer(LayerType::Audio)];
        document.scenes.push(second);
        assert_ne!(sound_of(&document, 1), sound_of(&document, 0));
        assert_eq!(sound_of(&document, 2), "");
    }

    #[test]
    fn queued_seeks_coalesce_to_newest_and_preserve_following_order() {
        let root =
            std::env::temp_dir().join(format!("cecil-stage-sound-coalesce-{}", std::process::id()));
        let library = MediaLibrary::open(root.join("media")).unwrap();
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            state: AtomicU8::new(READY),
            given: AtomicU64::new(0),
            done: AtomicU64::new(0),
            problems: Mutex::new(Vec::new()),
        });
        let engine = LiveAudioEngine::new_headless(AudioMixer::default_48k());
        let transport = engine.transport();

        for secs in [0.5, 1.25, 2.5, 4.0] {
            shared.given.fetch_add(1, Ordering::AcqRel);
            tx.send(Order::Seek(secs)).unwrap();
        }
        shared.given.fetch_add(1, Ordering::AcqRel);
        tx.send(Order::Pause).unwrap();
        drop(tx);

        run(engine, &library, &rx, &shared);

        assert_eq!(
            shared.done.load(Ordering::Acquire),
            shared.given.load(Ordering::Acquire)
        );
        assert!((transport.current_time_seconds() - 4.0).abs() < 1e-6);
        assert_eq!(shared.state.load(Ordering::Acquire), SILENT);
        let _ = std::fs::remove_dir_all(root);
    }

    /// A clip takes the place of the video's sound; one without sound says so.
    #[test]
    fn a_clip_brings_its_own_sound() {
        let root = std::env::temp_dir().join(format!("cecil-clip-sound-{}", std::process::id()));
        let library = MediaLibrary::open(root.join("media")).unwrap();
        let wav = root.join("version.wav");
        let sound =
            cecil_audio::StereoAudio::new(vec![0.2; 9_600], vec![0.2; 9_600], 48_000, 48_000, 2);
        let format = cecil_audio::WavSampleFormat::Pcm16;
        cecil_audio::write_wav_file(&wav, &sound, format).unwrap();
        for (file, state, problems) in [(wav, READY, 0), (root.join("gone.mp4"), SILENT, 1)] {
            let shared = Shared {
                state: AtomicU8::new(SILENT),
                given: AtomicU64::new(1),
                done: AtomicU64::new(0),
                problems: Mutex::new(Vec::new()),
            };
            let engine = LiveAudioEngine::new_headless(AudioMixer::default_48k());
            let transport = engine.transport();
            let (tx, rx) = mpsc::channel();
            tx.send(Order::Clip(file)).unwrap();
            drop(tx);
            run(engine, &library, &rx, &shared);
            assert_eq!(shared.state.load(Ordering::Acquire), state);
            assert_eq!(shared.done.load(Ordering::Acquire), 1);
            assert_eq!(shared.problems.lock().unwrap().len(), problems);
            if state == READY {
                assert!((transport.duration_seconds() - 0.2).abs() < 1e-6);
            }
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_song_that_cannot_be_split_plays_whole_and_is_told_once() {
        let root = std::env::temp_dir().join(format!("cecil-stage-split-{}", std::process::id()));
        let library = MediaLibrary::open(root.join("media")).unwrap();
        let id = "0123abcd-0000-4000-8000-000000005917.wav";
        let song =
            cecil_audio::StereoAudio::new(vec![0.2; 9_600], vec![0.2; 9_600], 48_000, 48_000, 2);
        let format = cecil_audio::WavSampleFormat::Pcm16;
        cecil_audio::write_wav_file(&library.media_path(id), &song, format).unwrap();
        // A file where the folder of split songs goes.
        std::fs::create_dir_all(root.join("cache")).unwrap();
        std::fs::write(root.join("cache/stems"), "in the way").unwrap();
        let mut layer = cecil_schema::create_layer(LayerType::Audio);
        layer.src = format!("/api/media/{id}");
        layer.stem_mix = Some(cecil_schema::StemMixSpec::default());
        let mut document = cecil_schema::create_document();
        document.scenes[0].layers = vec![layer];

        let (tx, rx) = mpsc::channel();
        let shared = Shared {
            state: AtomicU8::new(SILENT),
            given: AtomicU64::new(0),
            done: AtomicU64::new(0),
            problems: Mutex::new(Vec::new()),
        };
        std::thread::scope(|threads| {
            let (library, shared) = (&library, &shared);
            threads.spawn(move || {
                let engine = LiveAudioEngine::new_headless(AudioMixer::default_48k());
                run(engine, library, &rx, shared);
            });
            tx.send(Order::Scene(Arc::new(document), 0)).unwrap();
            // The first try takes its time on a busy machine.
            for _ in 0..400 {
                if !shared.problems.lock().unwrap().is_empty() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            // Long enough for a second try, if there were one.
            std::thread::sleep(LOOK_AGAIN * 4);
            drop(tx);
        });
        assert_eq!(shared.state.load(Ordering::Acquire), READY);
        let problems = shared.problems.lock().unwrap();
        assert!(
            problems.len() == 1 && problems[0].contains("could not be split"),
            "{problems:?}"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// Opens the real sound output, with a silent file: `cargo test -p cecil-ui -- --ignored`.
    #[tokio::test]
    #[ignore = "needs a sound output"]
    async fn the_sound_leads_the_clock_while_it_plays() {
        let root = std::env::temp_dir().join(format!("cecil-sound-{}", std::process::id()));
        let library = MediaLibrary::open(root.join("media")).unwrap();
        let wav = root.join("silence.wav");
        let quiet = cecil_audio::StereoAudio {
            left: vec![0.0; 96_000],
            right: vec![0.0; 96_000],
            sample_rate: 48_000,
            source_sample_rate: 48_000,
            source_channels: 2,
        };
        cecil_audio::write_wav_file(&wav, &quiet, cecil_audio::WavSampleFormat::Pcm16).unwrap();
        let made = cecil_agent::media_import::import_media_file(&library, &wav, None, None)
            .await
            .unwrap();
        let mut layer = cecil_schema::create_layer(LayerType::Audio);
        layer.src = made.record.src.unwrap();
        let mut document = cecil_schema::create_document();
        document.scenes[0].layers = vec![layer];

        let pause = || std::thread::sleep(std::time::Duration::from_millis(400));
        let mut sound = StageSound::start(library).unwrap();
        assert_eq!(sound.clock(), SoundClock::Silent);
        sound.set_document(&Arc::new(document), 0);
        pause();
        assert_eq!(sound.take_problems(), Vec::<String>::new());
        assert_eq!(sound.clock(), SoundClock::Ready);
        sound.play(0.5);
        assert_eq!(sound.clock(), SoundClock::Busy);
        pause();
        let SoundClock::At(first) = sound.clock() else {
            panic!("{:?}", sound.clock());
        };
        pause();
        let SoundClock::At(second) = sound.clock() else {
            panic!("{:?}", sound.clock());
        };
        assert!(
            first > 0.5 && (0.3..0.5).contains(&(second - first)),
            "{first} {second}"
        );
        sound.pause();
        pause();
        assert_eq!(sound.clock(), SoundClock::Ready);
        std::fs::remove_dir_all(root).unwrap();
    }
}
