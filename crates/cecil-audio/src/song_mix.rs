//! A song that plays in its four parts: the parts, how loud each one is over time, the drums that
//! drop out, and the singing that gives way to a voice.

use std::f64::consts::PI;
use std::path::Path;
use std::sync::Arc;

use cecil_anim::Loudness;
use cecil_schema::{Layer, SongPart};

use crate::AudioError;
use crate::decode::{DecodedClipCache, StereoAudio};
use crate::dsp::{CUT_MICRO_FADE_SECONDS, db_to_linear, linear_to_db};

/// Micro-crossfade duration (15 ms) applied at the edges of stem drum dropout windows
/// so drum mutes and re-entries are click-free.
pub const DRUM_DROPOUT_FADE_SECONDS: f64 = CUT_MICRO_FADE_SECONDS;

/// Pre-separated 4-stem PCM buffers attached to a mixer track.
///
/// Populated externally (by Layer 4 from `cecil-ml` / disk cache) so `cecil-audio` remains pure
/// Layer-3 DSP with zero dependency on `cecil-ml`.
#[derive(Debug, Clone)]
pub struct ExternalStemBuffers {
    pub vocals: Arc<StereoAudio>,
    pub drums: Arc<StereoAudio>,
    pub bass: Arc<StereoAudio>,
    pub other: Arc<StereoAudio>,
}

impl ExternalStemBuffers {
    /// Creates stem buffers from four decoded stereo clips.
    pub fn new(
        vocals: Arc<StereoAudio>,
        drums: Arc<StereoAudio>,
        bass: Arc<StereoAudio>,
        other: Arc<StereoAudio>,
    ) -> Self {
        Self {
            vocals,
            drums,
            bass,
            other,
        }
    }

    /// Decodes four pre-separated WAV/audio stem files from disk via `cache`.
    pub fn from_paths(
        vocals: &Path,
        drums: &Path,
        bass: &Path,
        other: &Path,
        cache: &DecodedClipCache,
    ) -> Result<Self, AudioError> {
        Ok(Self {
            vocals: cache.get_or_decode(vocals)?,
            drums: cache.get_or_decode(drums)?,
            bass: cache.get_or_decode(bass)?,
            other: cache.get_or_decode(other)?,
        })
    }
}

/// Smooth 15 ms half-cosine micro-crossfaded drum dropout envelope in `[0.0, 1.0]`.
///
/// Returns `1.0` outside dropout windows, ramps smoothly down to `0.0` over the first 15 ms of
/// each window, holds `0.0` across the interior, and ramps smoothly back up to `1.0` over the
/// final 15 ms (zero clicks).
#[inline]
pub fn drum_dropout_envelope(scene_time: f64, windows: &[(f64, f64)]) -> f64 {
    let mut gain = 1.0_f64;
    for &(start, end) in windows {
        if !start.is_finite() || !end.is_finite() || end <= start {
            continue;
        }
        if scene_time < start || scene_time > end {
            continue;
        }
        let fade = DRUM_DROPOUT_FADE_SECONDS.min(0.5 * (end - start));
        if fade <= 1e-6 {
            return 0.0;
        }
        let w_gain = if scene_time < start + fade {
            let u = ((scene_time - start) / fade).clamp(0.0, 1.0);
            0.5 * (1.0 + (PI * u).cos())
        } else if scene_time > end - fade {
            let u = ((scene_time - (end - fade)) / fade).clamp(0.0, 1.0);
            0.5 * (1.0 - (PI * u).cos())
        } else {
            0.0
        };
        gain = gain.min(w_gain);
    }
    gain
}

/// Dynamic envelope follower that ducks only the song's `vocals` stem underneath a voiceover key
/// track while leaving `drums`, `bass`, and `other` stems at full level.
#[derive(Debug, Clone)]
pub(crate) struct StemVocalDucker {
    det_attack_coeff: f64,
    det_release_coeff: f64,
    gr_attack_coeff: f64,
    gr_release_coeff: f64,
    env_sq: f64,
    current_gr_db: f64,
}

impl StemVocalDucker {
    pub(crate) fn new(sample_rate: f64) -> Self {
        let sr = sample_rate.max(1.0);
        Self {
            det_attack_coeff: (-1.0 / (0.004 * sr)).exp(),
            det_release_coeff: (-1.0 / (0.020 * sr)).exp(),
            gr_attack_coeff: (-1.0 / (0.008 * sr)).exp(),
            gr_release_coeff: (-1.0 / (0.090 * sr)).exp(),
            env_sq: 0.0,
            current_gr_db: 0.0,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.env_sq = 0.0;
        self.current_gr_db = 0.0;
    }

    #[inline]
    pub(crate) fn next_gain(&mut self, key_sample: f32, max_duck_db: f64) -> f32 {
        let max_red = max_duck_db.abs();
        if max_red <= 1e-4 {
            return 1.0;
        }
        let energy = (key_sample as f64) * (key_sample as f64);
        let env_c = if energy > self.env_sq {
            self.det_attack_coeff
        } else {
            self.det_release_coeff
        };
        self.env_sq = env_c * self.env_sq + (1.0 - env_c) * energy;

        const THRESH_DB: f64 = -38.0;
        const SLOPE: f64 = 0.9; // 10:1 vocal ducking ratio above threshold
        let key_db = linear_to_db(self.env_sq.sqrt());
        let target_gr = if key_db > THRESH_DB {
            (-((key_db - THRESH_DB) * SLOPE)).max(-max_red)
        } else {
            0.0
        };

        let gr_c = if target_gr < self.current_gr_db {
            self.gr_attack_coeff
        } else {
            self.gr_release_coeff
        };
        self.current_gr_db = gr_c * self.current_gr_db + (1.0 - gr_c) * target_gr;
        db_to_linear(self.current_gr_db) as f32
    }
}

/// How loud each part of a song is over time, in the order of [`SongPart::ALL`].
pub(crate) struct PartLevels([Loudness; 4]);

impl PartLevels {
    /// `None` when no part of the song on `layer` ever moves.
    pub(crate) fn of(layer: &Layer) -> Option<Self> {
        let levels = SongPart::ALL.map(|part| Loudness::of_part(layer, part));
        levels.iter().any(Loudness::moves).then_some(Self(levels))
    }

    /// Each part's level at the start and the end of a stretch. `layer` is the one it was made from.
    pub(crate) fn between(&mut self, layer: &Layer, from: f64, to: f64) -> [(f32, f32); 4] {
        self.0.each_mut().map(|level| {
            let start = level.at(layer, from) as f32;
            (start, level.at(layer, to) as f32)
        })
    }
}
