//! The song opened into its parts.

use cecil_schema::{RemixFault, SongPart};

use super::{cutting, song_wave};
use crate::state::AppState;
use crate::state::song_stage::{SongStage, SplitSoFar, Wave, ribbons};
use crate::timeline::song_rows::{SongAbout, SongMark};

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

const SECONDS: f64 = 160.0;

/// A song with a calm start, a loud middle and a calm end, ten levels a second.
fn recording() -> Wave {
    let mut levels = song_wave(SECONDS * 10.0 / 12.0);
    let count = levels.len() as f64;
    for (index, level) in levels.iter_mut().enumerate() {
        *level *= match index as f64 / count {
            at if !(0.16..0.94).contains(&at) => 0.3,
            at if (0.55..0.62).contains(&at) => 0.35,
            _ => 1.0,
        };
    }
    Wave {
        levels,
        seconds: SECONDS,
    }
}

fn stage() -> SongStage {
    let section = |at: f64, kind: &str| (at, kind.to_string());
    SongStage {
        original: recording(),
        sections: vec![
            section(0.0, "intro"),
            section(26.0, "drop"),
            section(88.0, "break"),
            section(100.0, "drop"),
            section(150.0, "outro"),
        ],
        ..SongStage::default()
    }
}

/// The song is being split: a good half is done.
pub(super) fn split() -> AppState {
    let mut s = cutting();
    let until = 92.0;
    let levels = SongPart::ALL.map(|part| {
        let mut wave = recording().levels;
        wave.truncate((until * 10.0) as usize);
        for (index, level) in wave.iter_mut().enumerate() {
            let at = index as f64 / 10.0;
            *level *= match part {
                SongPart::Drums => 1.0 - (at * 2.0).fract() as f32 * 0.8,
                SongPart::Bass if at < 26.0 => 0.0,
                SongPart::Vocals if (at * 0.03).fract() < 0.4 => 0.05,
                _ => 0.7,
            };
        }
        wave
    });
    s.song.stage = Some(SongStage {
        splits: Some(SplitSoFar {
            until,
            again: false,
            levels,
        }),
        doing: Some("Splitting the song".into()),
        sections: Vec::new(),
        ..stage()
    });
    s
}

/// The song was cut and laid in a new order; `picked`: the person points at one piece.
pub(super) fn pieces(picked: bool, faults: &[RemixFault]) -> AppState {
    let mut s = parts(None);
    let mut remix = cecil_schema::SongRemix {
        song_seconds: SECONDS,
        beat: 0.5,
        ..Default::default()
    };
    let said = serde_json::json!([
        { "from": 14, "bars": 8, "parts": ["drums", "bass"], "why": "The beat first" },
        { "from": 51, "bars": 8, "why": "The big part comes early" },
        { "from": 30, "at": 13, "bars": 4, "parts": "vocals", "why": "One line, just once" },
        { "from": 36, "bars": 6, "why": "Room to breathe" },
        { "from": 51, "bars": 8, "why": "The big part comes back" }
    ]);
    let said: Vec<cecil_audio_plan::remix_song::SaidPiece> =
        serde_json::from_value(said).expect("pieces");
    cecil_audio_plan::remix_song::lay(&mut remix, &said).expect("a remix");
    let mut levels = recording().levels;
    levels.drain(..260);
    levels.truncate((remix.seconds() * 10.0) as usize);
    let ribbons = ribbons(&remix);
    for mark in &mut s.song.marks {
        mark.piece = Some((mark.start, mark.end));
    }
    if picked {
        let ribbon = &ribbons[2];
        s.pointed_range = Some(ribbon.to);
        s.song.about = Some(SongAbout::Pieces {
            ids: ribbon.pieces.clone(),
            parts: ribbon.parts.clone(),
        });
    }
    s.song.stage = Some(SongStage {
        remix: Some(Wave {
            levels,
            seconds: remix.seconds(),
        }),
        ribbons,
        faults: faults.to_vec(),
        changed: if picked { vec![2] } else { Vec::new() },
        doing: (!picked && faults.is_empty()).then(|| "Remixing".into()),
        bar: remix.bar(),
        ..stage()
    });
    s
}

/// cecil found three places where the remix sounds wrong.
pub(super) fn wrong() -> AppState {
    use cecil_schema::RemixFaultKind::{CutWord, Hole, TooLoud};
    let faults = [(Hole, 9.4, 0.5), (CutWord, 24.0, 0.4), (TooLoud, 44.0, 3.0)];
    pieces(
        false,
        &faults.map(|(kind, at, seconds)| RemixFault { kind, at, seconds }),
    )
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
