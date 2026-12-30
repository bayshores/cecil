//! A song cut into pieces that play in a new order (`remix` on the song's layer).

use serde::{Deserialize, Serialize};

use crate::layer::{Layer, SongPart};

/// The remix of one song. The layer plays the finished remix from its first second; the recording
/// the pieces are cut from is never changed.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SongRemix {
    /// The recording, as a layer's `src` names it.
    pub song: String,
    /// How long the recording is, in seconds.
    pub song_seconds: f64,
    /// The second of the recording where its bar 1 begins.
    pub first_bar: f64,
    /// Seconds of one beat, the same in the recording and in the remix. A bar has four.
    pub beat: f64,
    /// In the order they were laid: a later piece takes the place of an earlier one.
    pub pieces: Vec<RemixPiece>,
    /// How many pieces were ever laid: the id of one that was taken out is not used again.
    #[serde(default)]
    pub laid: usize,
    /// What is wrong with its sound, measured when it was made.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub faults: Vec<RemixFault>,
    /// The layers that played the recording before, to go back to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub before: Vec<Layer>,
}

impl SongRemix {
    pub fn bar(&self) -> f64 {
        self.beat * 4.0
    }

    /// Where the last piece ends.
    pub fn seconds(&self) -> f64 {
        let ends = self.pieces.iter().map(|piece| piece.at + piece.seconds);
        ends.fold(0.0, f64::max)
    }
}

/// A stretch of the recording at a place in the remix. All times are seconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemixPiece {
    pub id: String,
    pub parts: Vec<SongPart>,
    /// Where in the recording it begins. `None`: these parts are silent here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<f64>,
    /// Where in the remix it begins.
    pub at: f64,
    /// How long it is in the remix.
    pub seconds: f64,
    /// Short cuts that play in place of the plain stretch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hits: Vec<RemixHit>,
    /// How loud it is at its start and at its end: 1 is as recorded.
    #[serde(default = "as_recorded", skip_serializing_if = "is_as_recorded")]
    pub gain: [f64; 2],
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reverse: bool,
    /// How fast it plays; its pitch goes along.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub speed: f64,
    /// How much of it goes into the echo, 0 to 1.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub echo: f64,
    /// What of its sound is kept, moving from its start to its end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<RemixFilter>,
    /// The singing without what leaked into it from the drums and the rest.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clean: bool,
    /// The reason the person reads.
    pub why: String,
}

/// The sweep of a filter: the frequency (Hz) at its start and at its end.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemixFilter {
    pub keeps: FilterKeeps,
    pub hz: [f64; 2],
}

impl RemixFilter {
    /// The frequency at a share (0 to 1) of the way, as the ear hears an even sweep.
    pub fn hz_at(&self, along: f64) -> f64 {
        self.hz[0] * (self.hz[1] / self.hz[0]).powf(along.clamp(0.0, 1.0))
    }

    /// The part of the sweep between two shares of the way.
    pub fn between(&self, from: f64, to: f64) -> Self {
        Self {
            hz: [self.hz_at(from), self.hz_at(to)],
            ..*self
        }
    }
}

/// The side of its frequency that a filter lets through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FilterKeeps {
    Above,
    Below,
}

/// One short cut inside a piece, in seconds from the piece's own start on both sides.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemixHit {
    pub at: f64,
    pub from: f64,
    pub seconds: f64,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub gain: f64,
}

/// Something wrong with the sound at a second of the remix.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemixFault {
    pub kind: RemixFaultKind,
    pub at: f64,
    pub seconds: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemixFaultKind {
    /// Nearly silent where the song is not.
    Hole,
    /// A piece begins or ends inside a sung word.
    CutWord,
    /// Louder than the song ever gets.
    TooLoud,
}

fn one() -> f64 {
    1.0
}

fn is_one(value: &f64) -> bool {
    *value == 1.0
}

fn is_zero(value: &f64) -> bool {
    *value == 0.0
}

fn as_recorded() -> [f64; 2] {
    [1.0; 2]
}

fn is_as_recorded(value: &[f64; 2]) -> bool {
    *value == [1.0; 2]
}
