//! The song on the big picture: when it has it, when the video gets it back, and what a press on
//! it does. How it is drawn is in `stage_song.rs`, what it shows in `state/song_stage.rs`.

use std::time::{Duration, Instant};

use cecil_agent::song_work::{SongNow, SongStep, SongWork};
use cecil_schema::{Layer, RemixPiece, Scene};
use gpui::{Context, Div, Task, Window, prelude::*, px};

use super::CecilWorkspaceView;
use crate::motion::{MotionSpec, SoftValue, now, since};
use crate::sound_waves::PeaksCache;
use crate::stage::{FILM_SIDE, FILM_TOP, StageEvent, StageEventHandler, TRANSPORT_BELOW_H};
use crate::stage_song::{SongParts, SongStageEvent};
use crate::state::song_stage::{Ribbon, SongStage, SplitSoFar, Wave, ribbons, starts};
use crate::theme::CecilTheme;
use crate::timeline::TimelineEvent;
use crate::timeline::song_rows::SongAbout;

/// A ribbon comes down this fast, and is bright this long.
const LANDS: f32 = 0.75;
const BRIGHT: f32 = 1.5;
/// Several come one after another, all of them within this time.
const ALL_LAND: f32 = 3.0;
/// After the last change the song keeps the big picture at least this long.
const STAYS: Duration = Duration::from_secs(8);
/// A fault is heard from this many seconds before it on.
const BEFORE_FAULT: f64 = 1.5;
/// That many new ribbons stay bright while the agent works; more would light up everything.
const FEW: usize = 3;

/// The remix when the person sent their last message.
struct Before {
    src: String,
    ribbons: Vec<Ribbon>,
}

struct Shown {
    ribbon: Ribbon,
    /// It comes down from this moment on. `None`: it is there.
    lands: Option<Instant>,
    lit: SoftValue,
}

/// What the window keeps about the song of the open video.
pub(super) struct SongStageView {
    project: String,
    open: bool,
    /// The person went back to the video: the song waits until they ask for it.
    left: bool,
    /// The person asked for it, so only they send it away.
    asked: bool,
    /// The version of the video when the song last changed, and when that was.
    version: u64,
    changed: Option<Instant>,
    work: Option<SongWork>,
    pieces: Option<Vec<RemixPiece>>,
    /// The file the remix plays from.
    src: Option<String>,
    before: Option<Before>,
    ribbons: Vec<Shown>,
    /// The recording whose sections are here or asked for.
    sections_of: Option<String>,
    sections: Vec<(f64, String)>,
    /// What the content was made from.
    made_from: Option<(u64, usize, u64)>,
    /// 1 while the song has the big picture.
    shown: SoftValue,
    had_stage: bool,
    /// The last view, for its way out.
    last: Option<SongParts>,
    tick: Option<Task<()>>,
}

impl SongStageView {
    pub fn new() -> Self {
        Self {
            project: String::new(),
            open: false,
            left: false,
            asked: false,
            version: 0,
            changed: None,
            work: None,
            pieces: None,
            src: None,
            before: None,
            ribbons: Vec::new(),
            sections_of: None,
            sections: Vec::new(),
            made_from: None,
            shown: SoftValue::fade(0.0, MotionSpec::REVEAL),
            had_stage: false,
            last: None,
            tick: None,
        }
    }

    /// The person sent a message: what changes from now on is the answer to it. After a message about the
    /// song they want to see that, so the song stays until they go back.
    pub fn message_is_sent(&mut self, about_song: bool) {
        self.asked |= self.open && about_song;
        let ribbons = self.ribbons.iter().map(|shown| shown.ribbon.clone());
        self.before = (self.src.clone()).map(|src| Before {
            src,
            ribbons: ribbons.collect(),
        });
        self.made_from = None;
    }

    /// The ribbons that were not there before the last message. When most are new it is another
    /// remix, and nothing stands out.
    fn changed_since_message(&self) -> Vec<usize> {
        let Some(before) = &self.before else {
            return Vec::new();
        };
        let was = |shown: &Shown| before.ribbons.iter().any(|old| old.is(&shown.ribbon));
        let new = (self.ribbons.iter().enumerate()).filter(|(_, shown)| !was(shown));
        let new: Vec<usize> = new.map(|(index, _)| index).collect();
        if new.len() * 2 > self.ribbons.len() {
            return Vec::new();
        }
        new
    }

    /// The song has something new to show.
    fn comes(&mut self, version: u64) {
        self.version = version;
        self.changed = Some(now());
        self.open |= !self.left;
    }

    /// Takes the ribbons of a changed remix. New ones come down one after another.
    fn lay(&mut self, new: Vec<Ribbon>, at_once: bool) {
        let mut order: Vec<usize> = (0..new.len())
            .filter(|&index| !self.ribbons.iter().any(|old| old.ribbon.is(&new[index])))
            .collect();
        order.sort_by(|a, b| new[*a].to.0.total_cmp(&new[*b].to.0));
        let step = (ALL_LAND / order.len().max(1) as f32).min(0.5);
        let began = now();
        let mut shown: Vec<Shown> = (new.into_iter())
            .map(|ribbon| Shown {
                ribbon,
                lands: None,
                lit: SoftValue::fade(0.0, MotionSpec::ITEM_ENTER),
            })
            .collect();
        for (place, index) in order.into_iter().enumerate().filter(|_| !at_once) {
            let after = Duration::from_secs_f32(place as f32 * step);
            shown[index].lands = Some(began + after);
        }
        self.ribbons = shown;
    }
}

/// The song the scene plays: a remix before any other.
fn song_layer<'a>(scene: &'a Scene, music: &[String]) -> Option<&'a Layer> {
    let mut songs = scene.layers.iter().filter(|layer| !layer.src.is_empty());
    let first = songs.clone().find(|layer| music.contains(&layer.id));
    songs.find(|layer| layer.remix.is_some()).or(first)
}

fn recording(layer: &Layer) -> &String {
    layer.remix.as_ref().map_or(&layer.src, |remix| &remix.song)
}

/// The loudness of the sound `src` over its whole length, in tenths of a second.
fn wave_of(cache: &PeaksCache, src: &str, seconds: f64) -> Wave {
    let Some(peaks) = cache.peaks(src) else {
        return Wave {
            levels: Vec::new(),
            seconds,
        };
    };
    let each = (0.1 / peaks.seconds_per_peak.max(1e-3)).round().max(1.0) as usize;
    // Not the loudest moment: in a loud song every tenth of a second has one.
    let mean = |some: &[f32]| some.iter().sum::<f32>() / some.len() as f32;
    Wave {
        levels: peaks.peaks.chunks(each).map(mean).collect(),
        seconds: if seconds > 0.0 {
            seconds
        } else {
            peaks.duration
        },
    }
}

impl CecilWorkspaceView {
    /// How much of the big picture the song has (0 to 1).
    pub(super) fn song_shown(&self) -> f32 {
        self.song_stage.shown.value_at(now())
    }

    /// The film's frame is not asked for: the song covers it.
    pub(super) fn song_covers(&self) -> bool {
        self.state.song_on_stage().is_some()
    }

    /// What cecil does with the song an agent asked for, and the names of a recording's sections.
    pub(super) fn take_song_work(&mut self, project: &str, work: SongNow) {
        if project != self.state.project.id {
            return;
        }
        let song = &mut self.song_stage;
        song.made_from = None;
        // The sections may be measured by now.
        song.sections_of = None;
        match work {
            SongNow::Working(work) => {
                song.work = Some(work);
                song.comes(self.document_count);
            }
            SongNow::Done => song.work = None,
            SongNow::Refused => {
                song.work = None;
                // There is nothing to see: the agent says why.
                song.open &= song.asked || song.pieces.is_some();
            }
        }
    }

    pub(super) fn take_song_sections(&mut self, src: &str, sections: Vec<(f64, String)>) {
        let song = &mut self.song_stage;
        if song.sections_of.as_deref() == Some(src) {
            song.sections = sections;
            song.made_from = None;
        }
    }

    /// Asks for the first sound the song on the stage needs and has no wave for.
    pub(super) fn ask_stage_song(&mut self) -> bool {
        let document = self.shown.document.as_ref();
        let scene = document.and_then(|doc| doc.scenes.get(self.state.active_scene_index));
        let (Some(scene), Some(bridge), Some(_)) =
            (scene, &self.live_bridge, self.state.song_on_stage())
        else {
            return false;
        };
        let layer = song_layer(scene, &self.state.lanes.music_ids);
        let work = self.song_stage.work.as_ref().map(|work| &work.src);
        let missing = (work.into_iter())
            .chain(layer.map(recording))
            .chain(layer.map(|layer| &layer.src))
            .find(|src| !self.sound_peaks.has(src));
        if let Some(src) = missing {
            bridge.request_sound_peaks(src.clone());
            self.sound_peaks_job = true;
        }
        missing.is_some()
    }

    /// Follows what the agent does with the song. Called on every draw of the window.
    pub(super) fn aim_song_stage(
        &mut self,
        window: &mut Window,
        reduce_motion: bool,
        cx: &mut Context<Self>,
    ) {
        self.open_or_leave_song(reduce_motion);
        let on = self.state.song_on_stage().is_some();
        let song = &mut self.song_stage;
        song.shown.set(if on { 1.0 } else { 0.0 }, now());
        song.shown.sample(window, reduce_motion);
        if std::mem::replace(&mut song.had_stage, on) && !on {
            // The film's own frame again.
            self.shown.last_ask = None;
            self.forget_song_about();
        }
        self.song_stage.tick = None;
        if !on {
            if self.song_stage.shown.value_at(now()) <= 0.004 {
                self.song_stage.last = None;
            }
            return;
        }
        self.ask_song_sections();
        self.song_stage.last = self.song_parts(window, reduce_motion);
        let song = &mut self.song_stage;
        let lands = |shown: &Shown| {
            shown
                .lands
                .is_some_and(|at| since(at).as_secs_f32() < BRIGHT)
        };
        if song.ribbons.iter().any(lands) {
            window.request_animation_frame();
        } else if let Some(at) = song.changed.filter(|_| !song.asked) {
            // One more look when it may go.
            let left = STAYS.saturating_sub(since(at));
            song.tick = (!left.is_zero() && window.is_visible()).then(|| {
                cx.spawn(async move |weak, cx| {
                    cx.background_executor()
                        .timer(left + Duration::from_millis(20))
                        .await;
                    let _ = weak.update(cx, |_, cx| cx.notify());
                })
            });
        }
    }

    /// Brings `state.song.stage` up to date.
    fn open_or_leave_song(&mut self, reduce_motion: bool) {
        let Some(document) = self.shown.document.clone() else {
            return;
        };
        let song = &mut self.song_stage;
        let opened = song.project != self.state.project.id;
        if opened {
            let shown = std::mem::replace(&mut song.shown, SoftValue::fade(0.0, Duration::ZERO));
            *song = SongStageView {
                project: self.state.project.id.clone(),
                shown,
                had_stage: song.had_stage,
                last: song.last.take(),
                version: self.document_count,
                ..SongStageView::new()
            };
        }
        let index = self.state.active_scene_index;
        let Some(scene) = document
            .scenes
            .get(index)
            .filter(|_| document.id == song.project)
        else {
            self.state.song.stage = None;
            return;
        };
        let layer = song_layer(scene, &self.state.lanes.music_ids);
        let remix = layer.and_then(|layer| layer.remix.as_deref());
        let key = (self.document_count, index, self.sound_peaks.answers());
        let changed = song.made_from != Some(key);
        if changed && remix.map(|remix| &remix.pieces) != song.pieces.as_ref() {
            song.lay(
                remix.map(ribbons).unwrap_or_default(),
                opened || reduce_motion,
            );
            song.pieces = remix.map(|remix| remix.pieces.clone());
            song.src = remix.and(layer).map(|layer| layer.src.clone());
            if remix.is_none() {
                song.open = false;
            } else if !opened {
                song.comes(self.document_count);
            }
        }
        let busy = self.state.playing || self.state.song.about.is_some();
        if song.open && !song.asked && !busy && song.work.is_none() {
            let rests = song.changed.is_none_or(|at| since(at) >= STAYS);
            // The agent is done, or went on to the video: that is what there is to see now.
            let moved_on = self.document_count != song.version;
            if rests && (moved_on || !self.state.any_agent_working()) {
                song.open = false;
            }
        }
        if !song.open {
            self.state.song.stage = None;
            return;
        }
        if !changed && self.state.song.stage.is_some() {
            return;
        }
        song.made_from = Some(key);
        let work = song.work.as_ref();
        let Some(src) = work.map(|work| &work.src).or(layer.map(recording)) else {
            self.state.song.stage = None;
            return;
        };
        let peaks = &self.sound_peaks;
        let (splits, fetches) = match work.map(|work| &work.step) {
            Some(SongStep::Splits(split)) => {
                let so_far = SplitSoFar {
                    until: split.until,
                    again: split.again,
                    levels: split.levels.clone(),
                };
                (Some(so_far), None)
            }
            Some(SongStep::Fetches(mb)) => (None, Some(*mb)),
            _ => (None, None),
        };
        self.state.song.stage = Some(SongStage {
            original: wave_of(peaks, src, remix.map_or(0.0, |remix| remix.song_seconds)),
            remix: (layer.zip(remix))
                .map(|(layer, remix)| wave_of(peaks, &layer.src, remix.seconds())),
            sections: song.sections.clone(),
            ribbons: song.ribbons.iter().map(|s| s.ribbon.clone()).collect(),
            faults: remix.map(|remix| remix.faults.clone()).unwrap_or_default(),
            changed: song.changed_since_message(),
            splits,
            fetches,
            doing: work
                .and_then(|work| match &work.step {
                    SongStep::Splits(_) => Some("Splitting the song"),
                    SongStep::Measures => Some("Listening to the song"),
                    SongStep::Lays => Some("Remixing"),
                    SongStep::Fetches(_) => None,
                })
                .map(str::to_string),
            bar: remix.map_or(0.0, |remix| remix.bar()),
            starts: layer.map_or((0.0, 0.0), starts),
        });
    }

    fn ask_song_sections(&mut self) {
        let document = self.shown.document.as_ref();
        let scene = document.and_then(|doc| doc.scenes.get(self.state.active_scene_index));
        let layer = scene.and_then(|scene| song_layer(scene, &self.state.lanes.music_ids));
        let song = &mut self.song_stage;
        let src = (song.work.as_ref().map(|work| &work.src)).or(layer.map(recording));
        if let (Some(src), Some(bridge)) = (src, &self.live_bridge)
            && song.sections_of.as_ref() != Some(src)
        {
            song.sections_of = Some(src.clone());
            bridge.request_song_sections(src.clone());
        }
    }

    /// The view as it is now.
    fn song_parts(&mut self, window: &mut Window, reduce_motion: bool) -> Option<SongParts> {
        let stage = self.state.song_on_stage()?.clone();
        let about = self.state.song.about.as_ref();
        let picked = about.and_then(|about| match about {
            SongAbout::Pieces { ids, .. } => {
                (stage.ribbons.iter()).position(|ribbon| ribbon.pieces == *ids)
            }
            SongAbout::Original => None,
        });
        let original = self
            .state
            .pointed_range
            .filter(|_| about == Some(&SongAbout::Original));
        let second = stage.in_remix(self.state.playhead_secs);
        let working = self.state.any_agent_working();
        let playing = self.state.playing;
        let song = &mut self.song_stage;
        // A state made by hand, without a document behind it.
        if song.ribbons.len() != stage.ribbons.len() {
            song.lay(stage.ribbons.clone(), true);
        }
        let changed = stage.changed.clone();
        let new = song.ribbons.iter().filter(|s| s.lands.is_some()).count();
        // The one laid last is what is heard over the others.
        let heard = (song.ribbons.iter()).rposition(|s| s.ribbon.plays_at(second));
        let (mut landed, mut lit) = (Vec::new(), Vec::new());
        for (index, shown) in song.ribbons.iter_mut().enumerate() {
            // Before its moment it is not there.
            let age = (shown.lands).map(|at| {
                let early = at.saturating_duration_since(now()).as_secs_f32();
                since(at).as_secs_f32() - early
            });
            landed.push(age.map_or(1.0, |age| (age / LANDS).clamp(0.0, 1.0)));
            let fresh = age.is_some_and(|age| {
                (0.0..BRIGHT).contains(&age) || (age >= BRIGHT && new <= FEW && working)
            });
            let light = match picked {
                Some(picked) if picked == index => 1.0,
                Some(_) => 0.0,
                None if playing && heard == Some(index) => 1.0,
                None if playing && shown.ribbon.plays_at(second) => 0.35,
                None if !playing && original.is_none() && (fresh || changed.contains(&index)) => {
                    1.0
                }
                None => 0.0,
            };
            shown.lit.set(light, now());
            lit.push(shown.lit.sample(window, reduce_motion));
        }
        Some(SongParts {
            stage,
            landed,
            lit,
            playhead: Some(second),
            picked,
            original,
        })
    }

    /// The song over the big picture, `w` by `h` with the room for the window's buttons and the
    /// row under it. `None` while it is not there.
    pub(super) fn song_over_stage(
        &self,
        theme: &CecilTheme,
        (w, h): (f32, f32),
        on_event: &StageEventHandler,
    ) -> Option<Div> {
        let shown = self.song_shown();
        let parts = self.song_stage.last.as_ref().filter(|_| shown > 0.004)?;
        let size = (
            (w - 2.0 * FILM_SIDE).max(120.0),
            (h - FILM_TOP - TRANSPORT_BELOW_H).max(60.0),
        );
        let view = crate::stage_song::song_view(parts, theme, size, on_event);
        Some(
            view.absolute()
                .left(px(FILM_SIDE))
                .top(px(FILM_TOP))
                .when(shown < 1.0, |el| el.opacity(shown)),
        )
    }

    /// The message is about something else now, or there is none.
    pub(super) fn forget_song_about(&mut self) {
        if self.state.song.about.take().is_some() {
            self.state.song.pointed = None;
            self.state.pointed_range = None;
            self.comment_on_frame = false;
        }
    }

    pub(super) fn handle_song_stage(&mut self, event: SongStageEvent, cx: &mut Context<Self>) {
        match event {
            SongStageEvent::Show => {
                let song = &mut self.song_stage;
                (song.left, song.open, song.asked) = (false, true, true);
                song.version = self.document_count;
            }
            SongStageEvent::BackToVideo => {
                let song = &mut self.song_stage;
                (song.left, song.open, song.asked) = (true, false, false);
                self.forget_song_about();
            }
            SongStageEvent::LetGo => self.forget_song_about(),
            SongStageEvent::Point(index) => {
                let Some(stage) = self.state.song_on_stage() else {
                    return;
                };
                let Some(ribbon) = stage.ribbons.get(index).cloned() else {
                    return;
                };
                let end = self.state.project.duration_secs;
                let at = |second| stage.in_scene(second).clamp(0.0, end);
                let range = (at(ribbon.to.0), at(ribbon.to.1));
                let about = SongAbout::Pieces {
                    ids: ribbon.pieces,
                    parts: ribbon.parts,
                };
                if self.state.song.about.as_ref() == Some(&about) {
                    self.forget_song_about();
                    return;
                }
                if !self.state.playing {
                    // Play begins with it, and the timeline shows it.
                    self.seek_to(range.0);
                }
                self.state.song.pointed = None;
                self.state.song.about = Some(about);
                self.state.pointed_range = Some(range);
                self.handle_timeline_event(TimelineEvent::WriteAboutRange, cx);
            }
            SongStageEvent::PointOriginal(from, to) => {
                self.state.song.pointed = None;
                self.state.song.about = Some(SongAbout::Original);
                self.state.pointed_range = Some((from, to));
            }
            SongStageEvent::Pointed => {
                self.handle_timeline_event(TimelineEvent::WriteAboutRange, cx)
            }
            SongStageEvent::HearOriginal => {
                self.handle_timeline_event(TimelineEvent::HearOriginal, cx);
                self.play_song(cx);
            }
            SongStageEvent::HearBefore => {
                self.handle_timeline_event(TimelineEvent::HearOriginal, cx);
                let before = self.song_stage.before.as_ref();
                self.state.song.before = before.map(|before| before.src.clone());
                self.play_song(cx);
            }
            SongStageEvent::HearFault(index) => {
                let Some(stage) = self.state.song_on_stage() else {
                    return;
                };
                let Some(fault) = stage.faults.get(index) else {
                    return;
                };
                let at = stage.in_scene(fault.at - BEFORE_FAULT);
                self.seek_to(at.clamp(0.0, self.state.project.duration_secs));
                self.play_song(cx);
            }
        }
    }

    fn play_song(&mut self, cx: &mut Context<Self>) {
        if !self.state.playing {
            self.handle_stage_event(StageEvent::TogglePlay, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use cecil_agent::song_work::Split;
    use cecil_audio_plan::remix_song::{SaidPiece, lay};
    use cecil_schema::{Document, LayerType, RemixFault, RemixFaultKind, SongRemix};

    use super::super::tests::TestEngine;
    use super::*;
    use crate::state::{AppScreen, AppState, StageMode};
    use crate::theme::BundledFonts;

    const SONG: &str = "/api/media/tide.wav";
    const REMIX: &str = "/api/media/tide-remix.flac";

    /// A video of 40 s whose song is cut into `pieces`, or plays as recorded.
    fn video(pieces: serde_json::Value) -> Document {
        let mut document = cecil_schema::create_document();
        let mut song = cecil_schema::create_layer_with_id(LayerType::Audio, "song");
        song.src = SONG.into();
        let said: Vec<SaidPiece> = serde_json::from_value(pieces).unwrap();
        if !said.is_empty() {
            let mut remix = SongRemix {
                song: SONG.into(),
                song_seconds: 80.0,
                beat: 0.5,
                ..Default::default()
            };
            lay(&mut remix, &said).unwrap();
            remix.faults = vec![RemixFault {
                kind: RemixFaultKind::Hole,
                at: 6.0,
                seconds: 0.4,
            }];
            song.src = REMIX.into();
            song.media_start = 2.0;
            song.remix = Some(Box::new(remix));
        }
        (document.scenes[0].duration, document.scenes[0].layers) = (40.0, vec![song]);
        document
    }

    /// The song comes up by itself while the agent works on it, and not again once the person went
    /// back to the video. A message about a piece or about the recording says which one, and the chat
    /// stays where it is.
    #[gpui::test]
    fn the_song_comes_and_goes_and_every_piece_can_be_talked_about(cx: &mut gpui::TestAppContext) {
        let (_engine, bridge, mut commands) = TestEngine::start("cecil-song-stage");
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut state = AppState::demo_populated();
            state.screen = AppScreen::YourVideo;
            state.stage_mode = StageMode::Live;
            (state.board, state.decision) = (None, None);
            state.settings.reduce_motion = true;
            state.lanes.music_ids = vec!["song".into()];
            state.voice.working = true;
            state.drawer_open = true;
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        cx.simulate_resize(gpui::size(px(1440.0), px(900.0)));
        macro_rules! with {
            ($change:expr) => {{
                view.update(cx, |view, cx| {
                    let change: &dyn Fn(&mut CecilWorkspaceView) = &$change;
                    change(view);
                    cx.notify();
                });
                cx.run_until_parked();
                view.read_with(cx, |view, _| view.state.song_on_stage().cloned())
            }};
        }
        macro_rules! press {
            ($id:expr) => {{
                let button = cx.debug_bounds($id).expect($id);
                cx.simulate_click(button.center(), gpui::Modifiers::default());
                cx.run_until_parked();
            }};
        }
        let show = |view: &mut CecilWorkspaceView, pieces: serde_json::Value| {
            let mut document = video(pieces);
            document.id.clone_from(&view.state.project.id);
            view.shown.document = Some(Arc::new(document));
            view.document_count += 1;
        };
        let work = |step| {
            SongNow::Working(SongWork {
                src: SONG.into(),
                step,
            })
        };
        let project = view.read_with(cx, |view, _| view.state.project.id.clone());
        view.update(cx, |view, _| view.live_bridge = Some(bridge));
        assert_eq!(with!(|view| show(view, serde_json::json!([]))), None);

        // It is split: what is done so far.
        let split = Split {
            until: 5.5,
            again: false,
            levels: [0.1, 0.2, 0.3, 0.4].map(|level| vec![level; 55]),
        };
        let stage = with!(|view| {
            view.take_song_work(&project, work(SongStep::Splits(split.clone())));
        });
        assert_eq!(stage.unwrap().splits.unwrap().until, 5.5);
        with!(|view| view.take_song_work(&project, SongNow::Refused));
        assert_eq!(with!(|_| ()), None, "the agent says why");

        // The pieces are laid.
        let one = serde_json::json!([{ "from": 9, "bars": 4, "why": "The loud part first" }]);
        let stage = with!(|view| show(view, one.clone())).expect("the song");
        assert_eq!(stage.ribbons.len(), 1);
        assert!(
            cx.debug_bounds("stage-lock-beat").is_none(),
            "no shot shows"
        );

        let mut said = |view: &gpui::Entity<CecilWorkspaceView>,
                        cx: &mut gpui::VisualTestContext| {
            view.update(cx, |view, cx| {
                assert!(!view.state.chat_about_frames_only, "the chat stays");
                view.chat_draft = "more of this".into();
                view.submit_chat(super::super::ChatSendIntent::Normal, cx);
            });
            std::iter::from_fn(|| commands.try_recv().ok()).find_map(|command| match command {
                crate::UiCommand::QueueChat { text, range, .. } => Some((text, range)),
                crate::UiCommand::SendRangeMessage { text, start, end } => {
                    Some((text, Some((start, end))))
                }
                crate::UiCommand::SendChat { text, .. } => Some((text, None)),
                _ => None,
            })
        };
        // It fades in, however short with reduced motion.
        std::thread::sleep(Duration::from_millis(150));
        with!(|_| ());
        press!("song-ribbon-0");
        let (text, range) = said(&view, cx).expect("a note");
        assert_eq!(text, "[Piece p1 of the remix]\nmore of this");
        assert_eq!(range, Some((2.0, 10.0)));

        // A drag along the recording is about the recording, not about the video.
        let wave = cx.debug_bounds("song-original").expect("the recording");
        let at = |share: f32| wave.origin + gpui::point(wave.size.width * share, px(20.0));
        cx.simulate_mouse_down(at(0.25), gpui::MouseButton::Left, Default::default());
        cx.run_until_parked();
        cx.simulate_mouse_move(at(0.5), gpui::MouseButton::Left, Default::default());
        cx.run_until_parked();
        cx.simulate_mouse_up(at(0.5), gpui::MouseButton::Left, Default::default());
        cx.run_until_parked();
        let (text, range) = said(&view, cx).expect("a note");
        assert_eq!(text, "[The original song, 20.0 to 40.0 s]\nmore of this");
        assert_eq!(range, None);

        // What the agent changes after a message stands out, and can be heard as it was before.
        let more = serde_json::json!([
            { "from": 9, "bars": 4, "why": "The loud part first" },
            { "from": 1, "bars": 2, "why": "Quiet" },
            { "from": 5, "bars": 2, "why": "New" }
        ]);
        let less = serde_json::json!([more[0], more[1]]);
        with!(|view| show(view, less.clone()));
        said(&view, cx);
        assert_eq!(with!(|_| ()).unwrap().changed, Vec::<usize>::new());
        let stage = with!(|view| show(view, more.clone())).expect("the song");
        assert_eq!(stage.changed, [2]);
        press!("song-ribbon-2");
        press!("song-hear-before");
        view.update(cx, |view, _| {
            assert!(view.state.playing);
            let document = view.shown.document.clone().unwrap();
            let heard = view.heard_document(document);
            assert_eq!(heard.scenes[0].layers[0].src, REMIX);
            view.end_original_song(60.0);
            assert_eq!(view.state.song.before, None);
            (view.state.playing, view.state.playhead_secs) = (false, 0.0);
        });
        // A fault is played from a little before it on.
        press!("song-fault-0");
        view.update(cx, |view, _| {
            assert!(view.state.playing && view.state.playhead_secs == 2.0 + 6.0 - BEFORE_FAULT);
            view.state.playing = false;
            view.forget_song_about();
        });

        // Back to the video, and there it stays while the agent goes on.
        press!("stage-song");
        let two = serde_json::json!([
            { "from": 9, "bars": 4, "why": "The loud part first" },
            { "from": 1, "bars": 2, "why": "Then it calms down" }
        ]);
        assert_eq!(with!(|view| show(view, two.clone())), None);
        assert!(cx.debug_bounds("stage-lock-beat").is_some());
        press!("stage-song");
        let stage = with!(|_| ()).expect("asked for");
        assert_eq!(stage.ribbons.len(), 2);

        // In the smallest window the row under it and the chat are there too.
        cx.simulate_resize(gpui::size(px(640.0), px(520.0)));
        std::thread::sleep(Duration::from_millis(150));
        with!(|_| ());
        assert!(cx.debug_bounds("stage-play").is_some());
        press!("song-ribbon-1");
        let (text, _) = said(&view, cx).expect("a note");
        assert_eq!(text, "[Piece p2 of the remix]\nmore of this");
        press!("stage-song");
        assert_eq!(with!(|_| ()), None);
    }

    #[test]
    fn hear_original_plays_what_a_piece_was_cut_from() {
        let document = video(serde_json::json!([
            { "from": 9, "bars": 4, "why": "One" },
            { "from": 1, "bars": 2, "why": "Two" }
        ]));
        let mut song = document.scenes[0].layers[0].clone();
        super::super::song::recorded(&mut song, 11.0);
        assert_eq!(song.src, SONG);
        // The second piece begins at 10 s and is cut from the song's first second.
        assert_eq!((song.media_start, song.media_offset), (11.0, 1.0));
        assert!(song.remix.is_none());
    }
}
