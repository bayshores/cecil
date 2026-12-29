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
        piece: None,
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

/// Two mixes of the song wait for the person's pick.
pub(super) fn pick() -> AppState {
    let mut s = super::pick();
    let before = s.chat_messages.len().saturating_sub(2);
    s.chat_messages.truncate(before);
    super::say(&mut s, true, "make the song hit when the video hits");
    super::say(
        &mut s,
        false,
        "I made a remix of the song. Click a version to hear it.",
    );
    super::ask(
        &mut s,
        crate::state::DecisionKind::TrySketch,
        "Which one sounds better?",
        &[
            ("Original", "The song as it was recorded."),
            (
                "Remix",
                "The drums stop until you see the graph. The singing gets quiet while people talk.",
            ),
        ],
    );
    let decision = s.decision.as_mut().expect("the question");
    let mark = |at: f64, words: &str| crate::state::MixMark {
        at,
        words: words.into(),
    };
    decision.mixes = vec![
        Vec::new(),
        vec![mark(5.0, "Drums off"), mark(9.0, "Singing quieter")],
    ];
    decision.watched_index = 1;
    for option in &mut decision.options {
        option.pick_label = format!("Pick {}", option.title.to_lowercase());
        option.recommended = option.letter == 'B';
    }
    decision.reject_label = Some("Neither".into());
    s
}

/// The waves of [`pick`]: the second one has the remix in it.
pub(crate) fn heard() -> crate::mix_choices::Heard {
    let original = song_wave(24.0);
    let mut remix = original.clone();
    let count = remix.len() as f64;
    for (i, level) in remix.iter_mut().enumerate() {
        match i as f64 / count * 24.0 {
            at if (5.0..9.0).contains(&at) => *level *= 0.3,
            at if (9.0..13.0).contains(&at) => *level *= 0.6,
            _ => {}
        }
    }
    crate::mix_choices::Heard {
        seconds: 24.0,
        waves: vec![original, remix],
        film: Vec::new(),
    }
}
