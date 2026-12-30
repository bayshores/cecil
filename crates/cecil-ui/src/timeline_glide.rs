//! What moves in the timeline between two frames: the playhead, the part of the film in view, the
//! place of every shot, and what is fading. The shell keeps one of these for the open video.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::Window;

use crate::motion::{MotionSpec, SoftValue};
use crate::shot_pictures;
use crate::state::AppState;
use crate::timeline::{TimelineDragPreview, preview_shot_spans, view_length};

/// The playhead's way to a new place while nothing plays.
const SEEK: Duration = Duration::from_millis(350);
/// A new shot fades in over this, and its neighbors move aside in it.
const NEW_SHOT: Duration = Duration::from_millis(600);
const PICTURE: Duration = Duration::from_millis(450);

/// How long the bars take to open, and to change places with the agents at work.
const CREW: Duration = Duration::from_millis(420);

pub struct TimelineGlide {
    video: String,
    playhead: SoftValue,
    /// The time in the middle of the part in view.
    center: SoftValue,
    shots: HashMap<String, ShotGlide>,
    /// How far each clip is picked, 0 to 1, by its id.
    picked: HashMap<String, SoftValue>,
    /// 1 = the lanes gave their place to the versions of a storyboard's shot.
    versions: SoftValue,
    /// 1 = the bars are open under the shots and the song.
    bars: SoftValue,
    /// 1 = the bars gave their place to the agents at work.
    crew: SoftValue,
    /// When the last of them is out of the picture.
    crew_until: Option<Instant>,
    /// Width of the timeline when it was last drawn.
    pub track_w: f32,
    /// The cut the dragged playhead rests on.
    pub rests_on: Option<f64>,
}

pub struct ShotGlide {
    pub start: SoftValue,
    pub length: SoftValue,
    pub shown: SoftValue,
    pub picked: SoftValue,
    /// How far each of its pictures is in view (`shot_pictures::places`).
    pub pictures: Vec<SoftValue>,
}

/// What the person or the film is doing to the timeline now.
#[derive(Clone, Copy)]
pub struct TimelineHands<'a> {
    pub playing: bool,
    /// The mouse is down on the timeline: what is in view stays put.
    pub pressed: bool,
    /// Something on it is picked: its bars are needed.
    pub picks: bool,
    pub preview: Option<&'a TimelineDragPreview>,
}

impl Default for TimelineGlide {
    fn default() -> Self {
        Self {
            video: String::new(),
            playhead: SoftValue::new(0.0, SEEK),
            center: SoftValue::new(0.0, SEEK),
            shots: HashMap::new(),
            picked: HashMap::new(),
            versions: SoftValue::fade(0.0, MotionSpec::STATE_TONE),
            bars: SoftValue::fade(0.0, CREW),
            crew: SoftValue::fade(0.0, CREW),
            crew_until: None,
            track_w: 800.0,
            rests_on: None,
        }
    }
}

/// Keeps `soft` on a playhead that runs. After a jump to another moment it glides to where the
/// playhead will be when it gets there.
fn follow(soft: &mut SoftValue, playhead: f32, now: Instant) {
    let way = SEEK.as_secs_f32();
    if (soft.target() - playhead).abs() > 2.0 * way {
        soft.set(playhead + way, now);
    } else if !soft.is_moving() || soft.target() <= playhead {
        soft.snap(playhead);
    }
}

impl TimelineGlide {
    /// One frame: aims everything at `state` and asks for another frame while anything moves.
    pub fn step(
        &mut self,
        state: &AppState,
        zoom: f32,
        hands: TimelineHands<'_>,
        window: &mut Window,
        reduce_motion: bool,
    ) {
        let now = crate::motion::now();
        let playhead = state.playhead_secs as f32;
        let opened = self.video != state.project.id;
        if opened {
            self.video = state.project.id.clone();
            self.shots.clear();
            self.picked.clear();
            self.center.snap(playhead);
        }
        if opened || hands.pressed || (hands.playing && reduce_motion) {
            self.playhead.snap(playhead);
        } else if hands.playing {
            follow(&mut self.playhead, playhead, now);
        } else {
            self.playhead.set(playhead, now);
        }
        if hands.playing && !reduce_motion {
            follow(&mut self.center, playhead, now);
        } else if hands.playing {
            self.center.snap(playhead);
        } else if !hands.pressed {
            self.center.set(playhead, now);
        }
        self.playhead.sample(window, reduce_motion);
        self.center.sample(window, reduce_motion);

        let open = (state.board.as_ref()).is_some_and(|board| board.open.is_some());
        let versions = if open { 1.0 } else { 0.0 };
        if opened {
            self.versions.snap(versions);
        } else {
            self.versions.set(versions, now);
        }
        self.versions.sample(window, reduce_motion);

        // A storyboard is all words, and a video without shots all bars.
        let held = hands.preview.is_some();
        let needs_bars = state.board.is_some() || state.storyboard.is_empty();
        let bars = if hands.picks || held || needs_bars {
            1.0
        } else {
            0.0
        };
        if opened {
            self.bars.snap(bars);
        } else {
            self.bars.set(bars, now);
        }
        self.bars.sample(window, reduce_motion);

        let workers = crate::timeline::crew::workers(state);
        let works = !workers.is_empty();
        if opened || hands.picks {
            self.crew_until = None;
        }
        if works && !hands.picks {
            let (start, seconds) = self.view(state.project.duration_secs.max(0.1), zoom, now);
            let view = crate::crew_walk::View {
                start,
                seconds,
                width: self.track_w,
            };
            self.crew_until = Some(now + crate::crew_walk::way_out(&workers, view));
        }
        let leaves = !reduce_motion && self.crew_until.is_some_and(|until| now < until);
        let crew = if (works && !hands.picks) || leaves {
            1.0
        } else {
            0.0
        };
        if opened {
            self.crew.snap(crew);
        } else {
            self.crew.set(crew, now);
        }
        self.crew.sample(window, reduce_motion);

        let (view_start, view_len) = self.view(state.project.duration_secs, zoom, now);
        // The shots a video opens with are not new.
        let first = self.shots.is_empty();
        // Where the shot before ends right now: a new shot opens there from nothing, so it pushes
        // its neighbors aside and never lies over them.
        let mut edge = 0.0;
        for (index, start, end) in preview_shot_spans(state, hands.preview) {
            let shot = &state.storyboard[index];
            let (start, length) = (start as f32, (end - start) as f32);
            let seen = f64::from(start) < view_start + view_len && end > view_start;
            let glide = self.shots.entry(shot.id.clone()).or_insert_with(|| {
                let picked = if shot.selected { 1.0 } else { 0.0 };
                ShotGlide {
                    start: SoftValue::new(if first { start } else { edge }, NEW_SHOT),
                    length: SoftValue::new(if first { length } else { 0.0 }, NEW_SHOT),
                    shown: SoftValue::fade(if first { 1.0 } else { 0.0 }, NEW_SHOT),
                    picked: SoftValue::fade(picked, MotionSpec::HOVER),
                    pictures: Vec::new(),
                }
            });
            if held {
                glide.start.snap(start);
                glide.length.snap(length);
            } else {
                glide.start.set(start, now);
                glide.length.set(length, now);
            }
            edge = glide.start.value_at(now) + glide.length.value_at(now);
            glide.shown.set(1.0, now);
            glide.picked.set(if shot.selected { 1.0 } else { 0.0 }, now);
            for value in [
                &mut glide.start,
                &mut glide.length,
                &mut glide.shown,
                &mut glide.picked,
            ] {
                value.sample(window, reduce_motion);
            }
            let places = shot_pictures::places(&shot.id);
            glide.pictures.truncate(places);
            for slot in glide.pictures.len()..places {
                let there = shot_pictures::get(&shot.id, slot).is_some();
                let shown = if there { 1.0 } else { 0.0 };
                glide.pictures.push(SoftValue::fade(shown, PICTURE));
            }
            for (slot, shown) in glide.pictures.iter_mut().enumerate().filter(|_| seen) {
                let there = shot_pictures::get(&shot.id, slot).is_some();
                shown.set(if there { 1.0 } else { 0.0 }, now);
                shown.sample(window, reduce_motion);
            }
        }
        if self.shots.len() > state.storyboard.len() {
            let ids: HashSet<&str> = state.storyboard.iter().map(|s| s.id.as_str()).collect();
            self.shots.retain(|id, _| ids.contains(id.as_str()));
        }

        for layer in &state.layers {
            // The layer an agent works on is selected too: only what the person picked is lit.
            let selected = layer.selected && hands.picks;
            let aim = if selected { 1.0 } else { 0.0 };
            if !selected && !self.picked.contains_key(&layer.id) {
                continue;
            }
            let picked = self
                .picked
                .entry(layer.id.clone())
                .or_insert_with(|| SoftValue::fade(0.0, MotionSpec::HOVER));
            picked.set(aim, now);
            picked.sample(window, reduce_motion);
        }
        // Only clips that are picked or being let go are kept.
        self.picked
            .retain(|_, picked| picked.target() > 0.0 || picked.is_moving());
    }

    /// How much of the lanes is in view (0 to 1): versions of a shot take their place.
    pub fn lanes_shown(&self, now: Instant) -> f32 {
        1.0 - self.versions.value_at(now)
    }

    /// How far the bars under the shots are open (0 to 1).
    pub fn bars_open(&self, now: Instant) -> f32 {
        self.bars.value_at(now)
    }

    /// Agents are at work, or on their way out.
    pub fn crew_is_here(&self) -> bool {
        self.crew.target() > 0.5
    }

    /// How far the agents at work took the place of the bars (0 to 1).
    pub fn crew_shown(&self, now: Instant) -> f32 {
        self.crew.value_at(now)
    }

    /// The first second in view and how many are.
    pub fn view(&self, duration: f64, zoom: f32, now: Instant) -> (f64, f64) {
        crate::timeline::visible_time_window(
            duration,
            f64::from(self.center.value_at(now)),
            view_length(duration, zoom, self.track_w),
        )
    }

    pub fn playhead(&self, now: Instant) -> f64 {
        f64::from(self.playhead.value_at(now))
    }

    pub fn shot(&self, id: &str) -> Option<&ShotGlide> {
        self.shots.get(id)
    }

    pub fn picked(&self, id: &str, now: Instant) -> f32 {
        self.picked.get(id).map_or(0.0, |value| value.value_at(now))
    }
}
