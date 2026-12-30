//! What the timeline shows of a storyboard while the person decides about it: shots that play when
//! they are pressed, and the versions of one shot in the place of the lanes.

use gpui::{AnyElement, App, MouseButton, SharedString, Window, div, prelude::*, px};

use super::{
    Place, Rows, SIDE, Shades, Sheet, TimelineEvent, TimelineFrame, Track, over,
    visible_time_window,
};
use crate::reach::Reach;
use crate::stage_board::{VersionCards, cards_width, version_cards};
use crate::state::StoryboardShot;

/// The same for a storyboard, whose only sound is the song: larger pictures over lower waves.
pub(super) const BOARD_DENSITY: [(f32, f32, f32, f32, f32); 5] = [
    (82.0, 24.0, 34.0, 6.0, 5.0),
    (68.0, 23.0, 26.0, 5.0, 4.0),
    (56.0, 22.0, 18.0, 4.0, 4.0),
    (46.0, 20.0, 16.0, 4.0, 3.0),
    (40.0, 20.0, 14.0, 3.0, 2.0),
];

impl Rows {
    /// Fades every row under the film to `shown`. `film` is what was painted with the film's row
    /// done, and how many places the pointer could meet by then.
    pub(super) fn fade_lanes(&mut self, (film, hits): (Sheet, usize), shown: f32) {
        let lanes = std::mem::replace(&mut self.sheet, film);
        self.sheet.join(lanes, shown);
        if shown < 0.5 {
            self.hits.truncate(hits);
        }
    }
}

/// A shot of a storyboard: a press picks it and plays it.
pub(super) fn shot_to_play<F>(
    shot: &StoryboardShot,
    index: usize,
    place: Place,
    on_event: F,
) -> AnyElement
where
    F: Fn(TimelineEvent, &mut Window, &mut App) + Clone + 'static,
{
    let pick = TimelineEvent::SelectShot {
        idx: index,
        toggle: false,
        range: false,
    };
    over(place)
        .id(SharedString::from(format!("film-play-{}", shot.id)))
        .cursor_pointer()
        .role(gpui::Role::Button)
        .aria_label(format!("Play shot {}, {}", index + 1, shot.title))
        .aria_selected(shot.selected)
        .also_by_key({
            let (pick, on_event) = (pick.clone(), on_event.clone());
            move |window, cx| on_event(pick.clone(), window, cx)
        })
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            on_event(pick.clone(), window, cx);
            cx.stop_propagation();
        })
        .into_any_element()
}

/// The versions of the storyboard's picked shot, from `top` down to the strip of the whole film.
/// They stand where the shot is as it begins, so they stay put while it plays.
pub(super) fn shot_versions<F>(
    frame: TimelineFrame<'_>,
    track: Track,
    (top, bottom): (f32, f32),
    on_event: F,
) -> impl IntoElement + use<F>
where
    F: Fn(TimelineEvent, &mut Window, &mut App) + Clone + 'static,
{
    let state = frame.state;
    let shades = Shades::of(frame.theme);
    let cards = state.board.as_ref().and_then(|board| {
        let open = board.open.as_ref()?;
        let versions = board.versions.get(open.shot)?.clone();
        let (starts, _) = *state.shot_spans().get(open.shot)?;
        let (from, _) = visible_time_window(state.project.duration_secs, starts, track.seconds);
        let room = track.width - 2.0 * SIDE;
        let (_, all) = cards_width(room, versions.len());
        let at_shot = (starts - from) as f32 * track.px_per_sec();
        let left = at_shot.min(track.width - SIDE - all).max(SIDE).round();
        let cards = VersionCards {
            versions,
            pictures: frame.versions.to_vec(),
            watched: open.watched,
            aspect: state.project.width.max(1) as f32 / state.project.height.max(1) as f32,
            fills: (shades.rest, shades.here),
        };
        Some((cards, left, room))
    });
    let height = (bottom - top).clamp(40.0, 110.0);
    let theme = *frame.theme;
    crate::motion::presence_keep("board-versions-in", cards, move |(cards, left, room), t| {
        let watch = move |index: usize, window: &mut Window, cx: &mut App| {
            on_event(TimelineEvent::WatchVersion(index), window, cx);
        };
        div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .opacity(t)
            .child(version_cards(cards, (room, height), &theme, watch))
    })
}
