//! How loud a layer's sound is at a moment, and each part of its song. The mixer and the drawn
//! waves both ask here, so a picture of a sound shows what is heard.

use cecil_schema::{Animation, Layer, SongPart};

use crate::evaluate::{animates_sound_key, enabled_animations, loudness_at};
use crate::playback::resolve_sound;

const VOLUME: &str = "volume";

/// Does the volume of `layer` change over time?
pub fn animates_volume(layer: &Layer) -> bool {
    animates_sound_key(layer, VOLUME)
}

/// Layer volume in `0.0..=MAX_VOLUME` at scene `time` (with equal-power fades to/from 0).
pub fn volume_at(layer: &Layer, time: f64) -> f64 {
    loudness_at(layer, VOLUME, volume_at_rest(layer), time)
}

fn volume_at_rest(layer: &Layer) -> f64 {
    if layer.volume.is_finite() {
        layer.volume
    } else {
        1.0
    }
}

/// Does the song on `layer` play in its four parts?
pub fn plays_in_parts(layer: &Layer) -> bool {
    layer.stem_mix.is_some()
        || layer.remix.is_some()
        || (SongPart::ALL.iter()).any(|part| animates_sound_key(layer, part.name()))
}

/// A loudness that is read many times in a row, for a wave or a block of sound. Working it out
/// reads every move of the layer, so that is only done where one is going on.
#[derive(Debug, Clone)]
pub struct Loudness {
    key: &'static str,
    rest: f64,
    moves: Vec<(f64, f64)>,
    last: Option<(f64, f64)>,
}

impl Loudness {
    pub fn of_volume(layer: &Layer) -> Self {
        Self::new(layer, VOLUME, volume_at_rest(layer))
    }

    /// How loud `part` of the song is: 1 is as recorded, 0 is off.
    pub fn of_part(layer: &Layer, part: SongPart) -> Self {
        Self::new(layer, part.name(), 1.0)
    }

    fn new(layer: &Layer, key: &'static str, rest: f64) -> Self {
        let mut moves = Vec::new();
        if animates_sound_key(layer, key)
            && let Ok(enabled) = enabled_animations(&layer.animations)
        {
            moves.extend(enabled.iter().filter_map(|animation| match animation {
                Animation::In(t) | Animation::Out(t) | Animation::Custom(t) => {
                    Some((t.start, t.start + t.duration))
                }
                _ => None,
            }));
        }
        Self {
            key,
            rest,
            moves,
            last: None,
        }
    }

    /// Does it change at all?
    pub fn moves(&self) -> bool {
        !self.moves.is_empty()
    }

    /// The loudness at scene `time`. `layer` is the one it was made from.
    pub fn at(&mut self, layer: &Layer, time: f64) -> f64 {
        let now = resolve_sound(layer, time);
        let kept = self.last.filter(|&(then, _)| {
            let (from, to) = (then.min(now), then.max(now));
            self.moves.iter().all(|m| to < m.0 || from > m.1)
        });
        let value = kept.map_or_else(
            || loudness_at(layer, self.key, self.rest, time),
            |(_, value)| value,
        );
        self.last = Some((now, value));
        value
    }
}
