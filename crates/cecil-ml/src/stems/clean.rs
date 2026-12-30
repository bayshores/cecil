//! Takes out of a voice what leaked into it from the drums and the rest.

use super::rough::stft;
use super::{SONG_RATE, Stereo};

/// How much of the drums and of the rest counts against the voice at each pitch.
const AGAINST: [f32; 2] = [0.8, 0.2];
/// A pitch that is nearly all voice stays whole.
const LIFT: f32 = 1.15;
/// A voice has nothing below this, a kick drum has.
const LOWEST_HZ: f32 = 170.0;

/// `voice` without the drums and the rest that can still be heard in it. All as long as the voice.
pub fn clean_voice(voice: &Stereo, drums: &Stereo, rest: &Stereo) -> Stereo {
    let stft = stft();
    let bins = stft.bins();
    let bin_hz = SONG_RATE as f32 / (2 * (bins - 1)) as f32;
    std::array::from_fn(|side| {
        let mut own = stft.forward(&voice[side]);
        let others = [drums, rest].map(|part| stft.forward(&part[side]));
        for (i, value) in own.iter_mut().enumerate() {
            let voice = value.norm_sqr();
            let leaked: f32 = (others.iter().zip(AGAINST))
                .map(|(part, against)| part[i].norm_sqr() * against)
                .sum();
            let share = voice / (voice + leaked + f32::MIN_POSITIVE);
            let low = ((i % bins) as f32 * bin_hz / LOWEST_HZ).powi(3).min(1.0);
            *value *= (share * LIFT).min(1.0) * low;
        }
        stft.inverse(own, voice[side].len())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drum_that_leaked_into_a_voice_is_quieter_and_the_voice_stays() {
        let count = SONG_RATE as usize;
        let wave = |hz: f32, gain: f32, from: usize| -> Vec<f32> {
            let step = hz * std::f32::consts::TAU / SONG_RATE as f32;
            let on = |i: usize| if i >= from { gain } else { 0.0 };
            (0..count)
                .map(|i| (i as f32 * step).sin() * on(i))
                .collect()
        };
        let both = |side: Vec<f32>| [side.clone(), side];
        // The voice sings the first half; a drum hits in the second, and a bit of it leaked.
        let half = count / 2;
        let mut voice = wave(900.0, 0.3, 0);
        voice[half..].fill(0.0);
        for (voice, leaked) in voice.iter_mut().zip(wave(2_000.0, 0.05, half)) {
            *voice += leaked;
        }
        let drums = both(wave(2_000.0, 0.5, half));
        let made = clean_voice(&both(voice), &drums, &both(vec![0.0; count]));
        let loud = |from: usize| {
            let some = &made[0][from..from + 8_000];
            (some.iter().map(|s| s * s).sum::<f32>() / 8_000.0).sqrt()
        };
        assert!((loud(6_000) - 0.212).abs() < 0.01, "{}", loud(6_000));
        assert!(loud(half + 6_000) < 0.002, "{}", loud(half + 6_000));
    }
}
