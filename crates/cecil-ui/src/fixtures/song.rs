//! The song opened into its parts.

use cecil_schema::SongPart;

use super::{cutting, song_wave};
use crate::state::AppState;
use crate::timeline::song_rows::SongMark;

/// The song opened into its parts, with three changes of the agent; `pointed` is a stretch
/// of the singing the person picked.
pub(super) fn parts(pointed: Option<(f64, f64)>) -> AppState {
    let mut s = cutting();
    let secs = s.project.duration_secs.max(60.0);
    let mark = |part, start, end, why: &str, off| SongMark {
        part,
        start,
        end,
        why: why.into(),
        off,
    };
    s.song.marks = vec![
        mark(SongPart::Drums, 17.0, 20.0, "Off until the coast", true),
        mark(SongPart::Bass, 21.0, 26.0, "Quieter for the wind", false),
        mark(SongPart::Vocals, 24.0, 28.0, "Off while they talk", true),
    ];
    for (index, part) in SongPart::ALL.into_iter().enumerate() {
        let mut wave = song_wave(secs + index as f64 * 3.0);
        wave.drain(..index * 36);
        for (i, level) in wave.iter_mut().enumerate() {
            let at = i as f64 / 12.0;
            *level *= match part {
                SongPart::Drums => 1.0 - (at * 2.0).fract() as f32 * 0.8,
                SongPart::Bass if (21.0..26.0).contains(&at) => 0.35,
                SongPart::Vocals if (at * 0.11).fract() < 0.3 => 0.05,
                _ => 0.8,
            };
        }
        s.lanes.waves.insert(format!("song#{}", part.name()), wave);
    }
    if pointed.is_some() {
        s.song.pointed = Some(SongPart::Vocals);
        s.pointed_range = pointed;
    }
    s
}
