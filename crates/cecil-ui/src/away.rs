//! Coming back to a video that changed while the person was gone: the big picture shows what is
//! different, before and after, until they play the video, pick a part or press Escape.
//!
//! cecil keeps the last version of each video that the person had in front of them
//! (`SeenVersion`). It stands still while the window is behind others or another page is open.

use std::collections::BTreeMap;

use cecil_agent::change_pictures::ChangedMoment;
use gpui::{Div, FontWeight, ObjectFit, SharedString, div, img, prelude::*, px};
use serde::{Deserialize, Serialize};

use crate::change_view::{ChangeAsk, ChangePair};
use crate::cinema::ink;
use crate::stage::{FILM_SIDE, StageEvent, StageEventHandler, StageOptions};
use crate::state::{AppState, format_moment};
use crate::theme::CecilTheme;

/// Shorter than this is a look at another window.
const GONE_FOR_MS: i64 = 60_000;
/// How many videos are kept; the one that was seen longest ago goes first.
const MAX_KEPT: usize = 100;

/// The last version of a video the person had in front of them, and until when.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeenVersion {
    pub rev: u64,
    pub at_ms: i64,
}

pub type SeenVersions = BTreeMap<String, SeenVersion>;

/// Keeps `seen` of `video`, within the limit.
pub fn keep_seen(kept: &mut SeenVersions, video: String, seen: SeenVersion) {
    kept.insert(video, seen);
    while kept.len() > MAX_KEPT {
        let oldest = kept.iter().min_by_key(|(_, seen)| seen.at_ms);
        let Some(oldest) = oldest.map(|(id, _)| id.clone()) else {
            return;
        };
        kept.remove(&oldest);
    }
}

/// What the window does after a look at who is here.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Step {
    /// The versions whose pictures are to be made.
    pub ask: Option<ChangeAsk>,
    /// To be kept on disk.
    pub keep: Option<(String, SeenVersion)>,
}

/// Whether the person is here, and what they missed.
#[derive(Default)]
pub struct Away {
    /// The video in front of them.
    here: Option<String>,
    ask: Option<ChangeAsk>,
    pairs: Vec<ChangePair>,
    /// Where the video stood when they came back: once it moves, they watch it.
    stood_at: (usize, f64),
}

impl Away {
    /// Called on every draw. `video` is the one in front of the person, if any.
    pub fn look(&mut self, state: &mut AppState, video: Option<&str>, now_ms: i64) -> Step {
        let mut step = Step::default();
        if self.here.as_deref() != video {
            if let Some(left) = self.here.take()
                && let Some(seen) = state.seen_versions.get_mut(&left)
            {
                seen.at_ms = now_ms;
                step.keep = Some((left, *seen));
            }
            self.close();
            self.here = video.map(str::to_string);
            self.ask = video.and_then(|id| missed(state, id, now_ms));
            if let Some(ask) = &self.ask {
                state.video.seen_rev = ask.before_rev;
                self.stood_at = (state.active_scene_index, state.playhead_secs);
            }
            step.ask.clone_from(&self.ask);
        }
        let Some(id) = video else {
            return step;
        };
        if self.ask.is_some() && self.is_over(state) {
            self.close();
        }
        let rev = state.project.rev;
        let new = state.seen_versions.get(id).is_none_or(|s| s.rev != rev);
        // While agents work each save would write the file again.
        if new && !state.any_agent_working() {
            let seen = SeenVersion { rev, at_ms: now_ms };
            keep_seen(&mut state.seen_versions, id.to_string(), seen);
            step.keep = Some((id.to_string(), seen));
        }
        step
    }

    /// The video goes on, or something else needs the big picture.
    fn is_over(&self, state: &AppState) -> bool {
        let changed = (self.ask.as_ref()).is_none_or(|ask| ask.after_rev != state.project.rev);
        let moved = (state.active_scene_index, state.playhead_secs) != self.stood_at;
        let busy = state.any_agent_working() || state.question_waits();
        changed || busy || (moved && !self.pairs.is_empty()) || state.playing
    }

    /// The pictures are there. Those that nobody waits for come back, to be freed.
    pub fn keep(
        &mut self,
        ask: &ChangeAsk,
        pairs: Vec<ChangePair>,
        at: (usize, f64),
    ) -> Vec<ChangePair> {
        if self.ask.as_ref() != Some(ask) {
            return pairs;
        }
        self.stood_at = at;
        std::mem::replace(&mut self.pairs, pairs)
    }

    pub fn pairs(&self) -> &[ChangePair] {
        &self.pairs
    }

    /// Gives the video back. True when something was shown.
    pub fn close(&mut self) -> bool {
        self.ask = None;
        !std::mem::take(&mut self.pairs).is_empty()
    }
}

/// What the person missed of the video `id` they came back to.
fn missed(state: &AppState, id: &str, now_ms: i64) -> Option<ChangeAsk> {
    let seen = state.seen_versions.get(id)?;
    let gone = now_ms.saturating_sub(seen.at_ms) >= GONE_FOR_MS;
    let busy = state.any_agent_working() || state.question_waits() || state.playing;
    (gone && !busy && seen.rev > 0 && seen.rev < state.project.rev).then(|| ChangeAsk {
        project_id: id.to_string(),
        before_rev: seen.rev,
        after_rev: state.project.rev,
    })
}

const GAP: f32 = 14.0;
const HEAD_H: f32 = 44.0;
const NAME_H: f32 = 32.0;
/// Between the old and the new picture.
const PAIR_GAP: f32 = 7.0;

/// A smaller picture says nothing.
const LEAST_W: f32 = 110.0;

/// How the pairs stand in the room they have.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    /// How many pairs are shown.
    count: usize,
    /// The new picture stands beside the old one, not under it.
    beside: bool,
    picture: (f32, f32),
}

impl Layout {
    /// As many of `most` pairs as can be read in `w` x `h`, for a video of this shape.
    fn of(most: usize, (w, h): (f32, f32), shape: f32) -> Self {
        let high = h - HEAD_H - NAME_H;
        let place = |count: usize, beside: bool| {
            let (across, down) = if beside { (2.0, 1.0) } else { (1.0, 2.0) };
            let gaps = GAP * (count as f32 - 1.0) + PAIR_GAP * (across - 1.0) * count as f32;
            let widest = (w - gaps) / (count as f32 * across);
            let tallest = (high - PAIR_GAP * (down - 1.0)) / down;
            let width = widest.min(tallest * shape).max(1.0);
            Self {
                count,
                beside,
                picture: (width, width / shape),
            }
        };
        let larger = |count: usize| {
            let (under, beside) = (place(count, false), place(count, true));
            if beside.picture.0 > under.picture.0 {
                beside
            } else {
                under
            }
        };
        (1..=most.max(1))
            .rev()
            .map(larger)
            .find(|layout| layout.picture.0 >= LEAST_W)
            .unwrap_or_else(|| larger(1))
    }

    fn column_w(self) -> f32 {
        let (width, _) = self.picture;
        if self.beside {
            2.0 * width + PAIR_GAP
        } else {
            width
        }
    }
}

/// The name of the part at `moment`, else its time in the video.
fn named_part(state: &AppState, moment: ChangedMoment) -> String {
    let shot = (state.scenes.get(moment.scene_index))
        .and_then(|scene| state.storyboard.iter().find(|shot| shot.id == scene.id))
        .and_then(|shot| shot.own_name());
    match shot {
        Some(name) => name.to_string(),
        None => {
            let before = state.scenes.iter().take(moment.scene_index);
            let start: f64 = before.map(|scene| scene.duration_secs).sum();
            format!("At {}", format_moment(start + moment.time_secs))
        }
    }
}

/// The pairs over the stage, from `top` down. Not in the picture's own shape: a tall video would
/// leave no room.
pub(crate) fn over_stage(
    state: &AppState,
    options: &StageOptions,
    top: f32,
    (w, h): (f32, f32),
    theme: &CecilTheme,
) -> Option<Div> {
    if options.away.is_empty() {
        return None;
    }
    let w = w - 2.0 * FILM_SIDE;
    let on_event = options.on_event.as_ref();
    let shown = render_away(state, &options.away, (w, h), theme, on_event);
    Some(
        div()
            .absolute()
            .left(px(FILM_SIDE))
            .top(px(top))
            .w(px(w))
            .h(px(h))
            // The picture under it hears no click.
            .occlude()
            .child(crate::motion::entrance("stage-away", shown).rise(0.0)),
    )
}

/// The pairs in a room of `w` x `h`.
fn render_away(
    state: &AppState,
    pairs: &[ChangePair],
    (w, h): (f32, f32),
    theme: &CecilTheme,
    on_event: Option<&StageEventHandler>,
) -> Div {
    let ink = ink(theme);
    let shape = state.project.width.max(1) as f32 / state.project.height.max(1) as f32;
    let layout = Layout::of(pairs.len(), (w, h), shape);
    let (picture_w, picture_h) = layout.picture;
    let picture = |word: &'static str, image: &std::sync::Arc<gpui::RenderImage>| {
        div()
            .relative()
            .w(px(picture_w))
            .h(px(picture_h))
            .child(
                img(image.clone())
                    .size_full()
                    .rounded(px(8.0))
                    .object_fit(ObjectFit::Cover),
            )
            .child(
                div()
                    .absolute()
                    .left(px(8.0))
                    .bottom(px(8.0))
                    .px(px(9.0))
                    .py(px(2.0))
                    .rounded(px(11.0))
                    .bg(gpui::white())
                    .text_color(gpui::black())
                    .text_size(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(word),
            )
    };
    let columns = pairs
        .iter()
        .take(layout.count)
        .enumerate()
        .map(|(place, pair)| {
            let (moment, on_event) = (pair.moment, on_event.cloned());
            let name = named_part(state, moment);
            div()
                .id(SharedString::from(format!("away-{place}")))
                .debug_selector(move || format!("away-{place}"))
                .role(gpui::Role::Button)
                .aria_label(format!("{name}, before and after. Watch this part"))
                .tab_index(0)
                .cursor_pointer()
                .w(px(layout.column_w()))
                .flex()
                .flex_col()
                .gap(px(PAIR_GAP))
                .hover(|s| s.underline())
                .focus_visible(|s| s.underline())
                .on_click(move |_, _, _| {
                    if let Some(handler) = &on_event {
                        handler(StageEvent::WatchChange(moment));
                    }
                })
                .child(
                    div()
                        .flex()
                        .when(!layout.beside, |pair| pair.flex_col())
                        .gap(px(PAIR_GAP))
                        .child(picture("Before", &pair.before))
                        .child(picture("After", &pair.after)),
                )
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .text_size(px(16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
        });
    div()
        .size_full()
        .flex()
        .flex_col()
        .text_color(ink)
        .child(
            div()
                .h(px(HEAD_H))
                .flex_shrink_0()
                .text_size(px(20.0))
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child("This changed while you were gone"),
        )
        .child(div().flex().flex_row().gap(px(GAP)).children(columns))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quiet() -> AppState {
        let mut state = AppState::demo_populated();
        (state.crew, state.decision, state.board) = (Vec::new(), None, None);
        state.voice = Default::default();
        state.playing = false;
        state.project.id = "p".into();
        state.project.rev = 4;
        state
    }

    #[test]
    fn coming_back_asks_for_what_changed_while_nobody_looked() {
        let (mut away, mut state) = (Away::default(), quiet());
        // A video seen for the first time has nothing to show.
        let first = away.look(&mut state, Some("p"), 0);
        assert_eq!(first.ask, None);
        assert_eq!(
            first.keep,
            Some(("p".into(), SeenVersion { rev: 4, at_ms: 0 }))
        );
        // It is only written again when there is news.
        assert_eq!(away.look(&mut state, Some("p"), 5), Step::default());

        // A short look at another window is no absence.
        let left = away.look(&mut state, None, 10).keep.expect("it left");
        assert_eq!(left.1, SeenVersion { rev: 4, at_ms: 10 });
        state.project.rev = 7;
        assert_eq!(away.look(&mut state, Some("p"), 20).ask, None);
        away.look(&mut state, None, 30);
        state.project.rev = 9;
        let ask = away.look(&mut state, Some("p"), 30 + GONE_FOR_MS).ask;
        let ask = ask.expect("two versions");
        assert_eq!((ask.before_rev, ask.after_rev), (7, 9));
        assert_eq!(state.seen_rev, 7, "the timeline marks the same changes");

        // An agent that works again has the picture.
        state.voice.working = true;
        away.look(&mut state, Some("p"), 40 + GONE_FOR_MS);
        assert!(away.ask.is_none());
        // Whoever comes back in the middle of the work sees the work.
        away.look(&mut state, None, 50 + GONE_FOR_MS);
        state.project.rev = 12;
        assert_eq!(away.look(&mut state, Some("p"), 9 * GONE_FOR_MS).ask, None);
    }

    #[test]
    fn the_oldest_video_is_forgotten_first() {
        let mut kept = SeenVersions::new();
        for at in 0..=MAX_KEPT {
            let seen = SeenVersion {
                rev: 1,
                at_ms: at as i64,
            };
            keep_seen(&mut kept, format!("v{at}"), seen);
        }
        assert_eq!(kept.len(), MAX_KEPT);
        assert!(!kept.contains_key("v0") && kept.contains_key("v1"));
    }

    #[test]
    fn the_pictures_fit_every_shape() {
        for (room, shape, count, beside) in [
            ((672.0, 378.0), 16.0 / 9.0, 3, false),
            // A tall video has its two pictures side by side.
            ((520.0, 300.0), 9.0 / 16.0, 2, true),
            // Little room: one part that can be seen, not three that cannot.
            ((330.0, 190.0), 16.0 / 9.0, 1, true),
        ] {
            let layout = Layout::of(3, room, shape);
            assert_eq!((layout.count, layout.beside), (count, beside), "{room:?}");
            let wide = layout.column_w() * count as f32 + GAP * (count - 1) as f32;
            assert!(wide <= room.0 + 0.1, "{room:?}: {wide}");
            let down = if beside { 1.0 } else { 2.0 };
            let high = HEAD_H + NAME_H + layout.picture.1 * down;
            assert!(high <= room.1 + 0.1, "{room:?}: {high}");
        }
    }
}
