//! The song while it has the big picture: the recording, the pieces the agent cut from it and where
//! they went. How it is drawn is in `stage_song.rs`, when it comes and goes in `shell_song_stage.rs`.

use cecil_audio_plan::remix_song::cuts_of;
use cecil_schema::{Layer, RemixFault, RemixFaultKind, RemixPiece, SongPart, SongRemix};
use serde::{Deserialize, Serialize};

use super::AppState;

/// Two stretches that far apart or closer go on in one another.
const JOINS: f64 = 0.05;

/// What the big picture shows of a song.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SongStage {
    pub original: Wave,
    /// `None`: nothing is laid yet.
    pub remix: Option<Wave>,
    /// Where the parts of the recording begin, and what they are.
    pub sections: Vec<(f64, String)>,
    pub ribbons: Vec<Ribbon>,
    /// What cecil measured to be wrong with the sound of the remix.
    pub faults: Vec<RemixFault>,
    /// The person's last note changed these ribbons. The remix as it was before can be heard.
    pub changed: Vec<usize>,
    /// How far the recording is split into its parts, while it is.
    pub splits: Option<SplitSoFar>,
    /// The tool that splits songs is on its way: its size in MB.
    pub fetches: Option<u64>,
    /// What cecil does with it right now, as the chat says it.
    pub doing: Option<String>,
    /// Seconds of one bar.
    pub bar: f64,
    /// The second of the scene where the remix begins, and the second of the remix it begins with.
    pub starts: (f64, f64),
}

/// The loudness of a sound over its whole length.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Wave {
    pub levels: Vec<f32>,
    pub seconds: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SplitSoFar {
    pub until: f64,
    /// All four parts are there; the singing is gone through once more.
    pub again: bool,
    /// In the order of `SongPart::ALL`, ten a second.
    pub levels: [Vec<f32>; 4],
}

/// A stretch of the recording and where it went.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ribbon {
    /// Seconds of the recording.
    pub from: (f64, f64),
    /// Seconds of the remix.
    pub to: (f64, f64),
    /// The pieces in it, by id.
    pub pieces: Vec<String>,
    pub parts: Vec<SongPart>,
    /// The reason of its longest piece.
    pub why: String,
}

impl Ribbon {
    fn of(piece: &RemixPiece) -> Option<Self> {
        let from = piece.from?;
        Some(Self {
            from: (from, from + piece.seconds * piece.speed),
            to: (piece.at, piece.at + piece.seconds),
            pieces: vec![piece.id.clone()],
            parts: piece.parts.clone(),
            why: piece.why.clone(),
        })
    }

    /// `next` goes on where this one is, in the recording and in the remix.
    fn takes(&self, next: &Ribbon) -> bool {
        let moved = |ribbon: &Ribbon| ribbon.to.0 - ribbon.from.0;
        let as_fast = |r: &Ribbon| ((r.to.1 - r.to.0) - (r.from.1 - r.from.0)).abs() < 1e-6;
        as_fast(self)
            && as_fast(next)
            && (moved(self) - moved(next)).abs() < JOINS
            && next.to.0 < self.to.1 + JOINS
            && next.to.1 > self.to.0 - JOINS
    }

    /// The same stretch at the same place.
    pub fn is(&self, other: &Ribbon) -> bool {
        let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() + (a.1 - b.1).abs() < 0.01;
        near(self.from, other.from) && near(self.to, other.to) && self.parts == other.parts
    }

    pub fn plays_at(&self, second: f64) -> bool {
        second >= self.to.0 && second < self.to.1
    }
}

/// The pieces of `remix` that are heard, those that go on in one another as one. The order is the
/// order they were laid in.
pub fn ribbons(remix: &SongRemix) -> Vec<Ribbon> {
    let mut heard = vec![false; remix.pieces.len()];
    for part in SongPart::ALL {
        for cut in cuts_of(remix, part) {
            heard[cut.piece] = true;
        }
    }
    let mut ribbons: Vec<(Ribbon, f64)> = Vec::new();
    for (piece, _) in (remix.pieces.iter().zip(heard)).filter(|(_, heard)| *heard) {
        let Some(next) = Ribbon::of(piece) else {
            continue;
        };
        let Some((ribbon, longest)) = ribbons.iter_mut().find(|(r, _)| r.takes(&next)) else {
            ribbons.push((next, piece.seconds));
            continue;
        };
        let both = |a: (f64, f64), b: (f64, f64)| (a.0.min(b.0), a.1.max(b.1));
        ribbon.from = both(ribbon.from, next.from);
        ribbon.to = both(ribbon.to, next.to);
        ribbon.pieces.extend(next.pieces);
        ribbon.parts.extend(next.parts);
        ribbon.parts.sort_by_key(|part| *part as u8);
        ribbon.parts.dedup();
        if piece.seconds > *longest {
            (*longest, ribbon.why) = (piece.seconds, next.why);
        }
    }
    ribbons.into_iter().map(|(ribbon, _)| ribbon).collect()
}

/// The remix `layer` plays, from the second of the scene where it begins.
pub fn starts(layer: &Layer) -> (f64, f64) {
    (layer.media_start.max(0.0), layer.media_offset.max(0.0))
}

/// The name of a kind of section, as it stands over the recording.
pub fn section_name(kind: &str) -> String {
    match kind {
        "break" => "Calm".to_string(),
        "build" => "Build-up".to_string(),
        other => super::tries::capital(other),
    }
}

/// A fault as it stands at its place.
pub fn fault_words(fault: &RemixFault) -> &'static str {
    match fault.kind {
        RemixFaultKind::Hole => "The music drops out here",
        RemixFaultKind::CutWord => "A word is cut off here",
        RemixFaultKind::TooLoud => "Too loud here",
    }
}

impl SongStage {
    /// The second of the scene when `second` of the remix is heard.
    pub fn in_scene(&self, second: f64) -> f64 {
        self.starts.0 + second - self.starts.1
    }

    /// The second of the remix that is heard at `playhead`.
    pub fn in_remix(&self, playhead: f64) -> f64 {
        playhead - self.starts.0 + self.starts.1
    }

    /// The longer of the two waves has the whole width.
    pub fn seconds(&self) -> f64 {
        let remix = self.remix.as_ref().map_or(0.0, |remix| remix.seconds);
        self.original.seconds.max(remix).max(1.0)
    }
}

impl AppState {
    /// Nothing that comes first has the big picture.
    pub fn song_may_show(&self) -> bool {
        self.video_on_screen()
            && self.stage_shows_video()
            && !self.plays_choices()
            && !self.films_on_stage()
            && !self.stage_maximized
            && self.render_done.is_none()
            && self.board.is_none()
            && self.drawings_on_stage().is_none()
    }

    /// The song, while it has the big picture.
    pub fn song_on_stage(&self) -> Option<&SongStage> {
        self.song.stage.as_ref().filter(|_| self.song_may_show())
    }

    /// The video has the big picture and its song is a remix.
    pub fn offers_song(&self) -> bool {
        self.song.stage.is_none() && self.song.marks.iter().any(|mark| mark.piece.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cecil_audio_plan::remix_song::{SaidPiece, lay};

    #[test]
    fn pieces_that_go_on_in_one_another_are_one_ribbon() {
        let mut remix = SongRemix {
            song_seconds: 80.0,
            beat: 0.5,
            ..Default::default()
        };
        let said: Vec<SaidPiece> = serde_json::from_value(serde_json::json!([
            { "from": 1, "bars": 1, "why": "Covered" },
            { "from": 9, "at": 1, "bars": 4, "parts": ["drums", "bass"], "why": "The beat first" },
            { "from": 11, "at": 3, "bars": 2, "parts": "vocals", "why": "A line" },
            { "at": 1, "bars": 1, "parts": ["vocals", "other"], "off": true,
              "why": "Just the beat" },
            { "from": 20, "at": 5, "bars": 1, "speed": 2, "why": "Falls in" }
        ]))
        .unwrap();
        lay(&mut remix, &said).unwrap();
        let told: Vec<_> = (ribbons(&remix).into_iter())
            .map(|r| (r.from, r.to, r.pieces.len(), r.why))
            .collect();
        assert_eq!(
            told,
            [
                ((16.0, 24.0), (0.0, 8.0), 2, "The beat first".to_string()),
                ((38.0, 42.0), (8.0, 10.0), 1, "Falls in".to_string()),
            ]
        );
    }
}
