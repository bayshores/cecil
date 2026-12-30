//! How the timeline draws a sound: its loudness as bars, and the beats of a song over it.

use gpui::Hsla;

use super::{Track, plain};
use crate::cinema;
use crate::state::AppState;
use crate::theme::CecilTheme;
use crate::timeline_paint::{Mark, Place, Sheet};

/// The loudness of a sound as bars around its middle. Every bar belongs to a moment of the film,
/// so the bars slide with it. The played part is at full strength.
pub(super) fn wave_marks(
    sheet: &mut Sheet,
    wave: &[f32],
    place: Place,
    track: Track,
    playhead_x: f32,
    ink: Hsla,
    covered: impl Fn(f32) -> bool,
) {
    const STEP: f32 = 4.0;
    let count = (place.w / STEP).ceil().max(1.0) as usize;
    let first = ((-place.x / STEP).floor().max(0.0)) as usize;
    let last = (((track.width - place.x) / STEP).ceil().max(0.0) as usize).min(count);
    let middle = place.y + place.h * 0.55;
    for index in first..last {
        let level = crate::sound_waves::bar_level(wave, index, count);
        let h = (level * place.h * 0.86).max(2.0);
        let x = place.x + index as f32 * STEP;
        if covered(x) {
            continue;
        }
        let played = x < playhead_x;
        sheet.add(
            1.0,
            Mark::Box {
                place: Place::new(x, middle - h * 0.5, 2.0, h),
                radius: 1.0,
                fill: ink.opacity(if played { 1.0 } else { 0.3 }),
                line: None,
            },
        );
    }
}

/// The least points between two beat marks; a wide view shows every second or fourth beat.
const BEAT_GAP: f32 = 9.0;

/// The song's beats: a short mark each over its wave, the locked ones in color.
pub(super) fn beat_marks(
    sheet: &mut Sheet,
    state: &AppState,
    track: Track,
    y: f32,
    theme: &CecilTheme,
) {
    let beats = &state.lanes.beats;
    let gap = match beats.as_slice() {
        [first, .., last] => {
            ((last - first) / (beats.len() - 1) as f64) as f32 * track.px_per_sec()
        }
        _ => BEAT_GAP,
    };
    let every = ((BEAT_GAP / gap.max(0.01)).ceil().max(1.0) as usize).next_power_of_two();
    let ink = cinema::ink(theme).opacity(0.6);
    for &beat in beats.iter().step_by(every) {
        let x = track.x(beat);
        if x > 0.0 && x < track.width {
            sheet.add(1.0, plain(Place::new(x - 1.0, y - 1.0, 2.0, 5.0), 0.0, ink));
        }
    }
    for &beat in &state.locked_beats {
        let x = track.x(beat);
        if x > 0.0 && x < track.width {
            let place = Place::new(x - 1.0, y - 1.0, 2.0, 5.0);
            sheet.add(1.0, plain(place, 0.0, theme.ok));
        }
    }
}
