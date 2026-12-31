//! A message about one spot of the picture: a click on the paused video picks it, and the message box
//! shows that part of the picture beside the words.

use std::sync::Arc;

use gpui::{Div, ObjectFit, RenderImage, div, img, prelude::*, px, rgba};

use crate::state::{AppState, StageMode};

/// The picture beside the words.
const W: f32 = 128.0;
const H: f32 = 96.0;
/// How wide the whole frame would be at the size it is shown.
const FRAME_W: f32 = 420.0;

/// The frame on the stage and the spot in it (0 to 1 each way).
#[derive(Clone, Debug)]
pub struct Spot {
    pub picture: Arc<RenderImage>,
    pub at: (f32, f32),
    /// Width over height of the video.
    pub aspect: f32,
}

/// Whether a click on the picture picks a spot: the video stands still and nothing else has the
/// stage. A film that plays large keeps its clicks.
pub(crate) fn can_pick(state: &AppState) -> bool {
    if let Some(shows) = state.drawings_on_stage() {
        // A press moves the line while two are compared.
        return shows.beside.is_none() && !state.stage_maximized;
    }
    !state.playing
        && state.stage_mode == StageMode::Live
        && state.video_on_screen()
        && !state.stage_maximized
        && !state.shows_storyboard_film()
        && !state.films_on_stage()
        && !state.scenes.iter().any(|scene| scene.empty)
}

/// Where the frame stands behind the small window onto it, so the spot is in the middle and no
/// edge of the frame shows.
fn frame_place(at: (f32, f32), aspect: f32) -> (f32, f32, f32, f32) {
    let (mut w, mut h) = (FRAME_W, FRAME_W / aspect.max(0.1));
    if h < H {
        (w, h) = (w * H / h, H);
    }
    let left = (W / 2.0 - at.0 * w).clamp(W - w, 0.0);
    let top = (H / 2.0 - at.1 * h).clamp(H - h, 0.0);
    (left, top, w, h)
}

/// The ring that marks a spot, `d` wide, around (`x`, `y`). Its thin dark edge keeps it in sight on
/// a bright picture.
pub(crate) fn ring(x: f32, y: f32, d: f32) -> Div {
    div()
        .absolute()
        .left(px(x - d / 2.0 - 1.0))
        .top(px(y - d / 2.0 - 1.0))
        .size(px(d + 2.0))
        .rounded(px(d / 2.0 + 1.0))
        .border_1()
        .border_color(rgba(0x0000_00b3))
        .child(
            div()
                .size_full()
                .rounded(px(d / 2.0))
                .border_3()
                .border_color(rgba(0xffff_ffff)),
        )
}

/// The part of the picture around the spot, with the ring on it.
pub(crate) fn render_spot(spot: Spot) -> Div {
    let (left, top, w, h) = frame_place(spot.at, spot.aspect);
    div()
        .relative()
        .flex_shrink_0()
        .w(px(W))
        .h(px(H))
        .rounded(px(8.0))
        .overflow_hidden()
        .child(
            img(spot.picture)
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(w))
                .h(px(h))
                .object_fit(ObjectFit::Fill),
        )
        .child(ring(left + spot.at.0 * w, top + spot.at.1 * h, 26.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spot_stays_in_the_small_picture_and_no_edge_shows() {
        for aspect in [16.0 / 9.0, 1.0, 9.0 / 16.0, 6.0] {
            for at in [(0.0, 0.0), (0.5, 0.5), (1.0, 0.2), (1.0, 1.0)] {
                let (left, top, w, h) = frame_place(at, aspect);
                assert!(left <= 0.0 && top <= 0.0, "{aspect} {at:?}");
                assert!(
                    left + w >= W - 0.01 && top + h >= H - 0.01,
                    "{aspect} {at:?}"
                );
                let (x, y) = (left + at.0 * w, top + at.1 * h);
                assert!((0.0..=W + 0.01).contains(&x) && (0.0..=H + 0.01).contains(&y));
            }
        }
    }

    #[test]
    fn a_spot_is_picked_on_a_video_that_stands_still() {
        let mut state = crate::fixtures::fixture("finished").expect("the fixture");
        (state.playing, state.stage_maximized) = (false, false);
        assert!(can_pick(&state));
        state.playing = true;
        assert!(
            !can_pick(&state),
            "a click must not stop what the person watches"
        );
        let board = crate::fixtures::fixture("storyboard").expect("the fixture");
        assert!(!can_pick(&board));
    }
}
