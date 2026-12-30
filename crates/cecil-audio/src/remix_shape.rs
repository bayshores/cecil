//! The shape of a remix over time, in numbers: how loud each bar is, what leads into each jump, and
//! how it ends. Told to the agent, who cannot hear it. None of it is a fault: a flat build-up or
//! an ending that fades can be what a song asks for.

use crate::decode::StereoAudio;
use crate::dsp::{BiquadCoeffs, BiquadMode, StereoBiquad};

/// Over this the ear hears a sound as bright, in Hz.
const BRIGHT_HZ: f64 = 3_000.0;
/// A bar that is this much louder than the one before it is a drop, in dB.
const JUMP_DB: f32 = 5.0;
/// How many bars before a jump lead into it.
const LEAD_BARS: usize = 4;
/// Quieter than the bars before the end by this much, the ending is a fall, in dB.
const FALL_DB: f32 = 12.0;

/// How loud a bar is (dB), all of it and only what is bright.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BarLevel {
    pub all: f32,
    pub bright: f32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Shape {
    pub bars: Vec<BarLevel>,
    /// The bars (from 0) where it gets much louder at once.
    pub jumps: Vec<usize>,
    /// The bar (from 0) from which on it stays far under what came before, to the end.
    pub falls_from: Option<usize>,
}

impl Shape {
    /// The bars that lead into the jump at `bar`.
    pub fn lead(&self, bar: usize) -> &[BarLevel] {
        &self.bars[bar.saturating_sub(LEAD_BARS)..bar]
    }
}

/// The shape of what the four parts sound like together, in bars of `bar` seconds.
pub fn shape(parts: &[StereoAudio; 4], bar: f64) -> Shape {
    let rate = f64::from(parts[0].sample_rate);
    let long = (bar * rate) as usize;
    if long == 0 {
        return Shape::default();
    }
    let high = BiquadCoeffs::design(BiquadMode::Highpass, rate, BRIGHT_HZ, 0.707, 0.0);
    let mut bright = StereoBiquad::new(high);
    let frames = parts.iter().map(|part| part.left.len()).min().unwrap_or(0);
    let mut bars = Vec::new();
    // Half a bar or more at the end counts as one.
    for from in (0..frames)
        .step_by(long)
        .filter(|from| frames - from >= long / 2)
    {
        let (mut all, mut high) = (0.0_f64, 0.0_f64);
        let to = (from + long).min(frames);
        for at in from..to {
            let side = |of: fn(&StereoAudio) -> &Vec<f32>| {
                parts
                    .iter()
                    .map(|part| f64::from(of(part)[at]))
                    .sum::<f64>()
            };
            let (left, right) = (side(|part| &part.left), side(|part| &part.right));
            all += left * left + right * right;
            let (left, right) = bright.process_sample(left, right);
            high += left * left + right * right;
        }
        let db = |power: f64| (10.0 * (power / (2 * (to - from)) as f64 + 1e-9).log10()) as f32;
        bars.push(BarLevel {
            all: db(all),
            bright: db(high),
        });
    }
    let jump = |bar: usize| {
        let before = bars.get(bar - 1).zip(bars.get(bar));
        before.is_some_and(|(before, now)| now.all - before.all >= JUMP_DB)
    };
    // Two in a row are one climb, and the second is where it lands.
    let jumps = (1..bars.len())
        .filter(|bar| jump(*bar) && !jump(bar + 1))
        .collect();
    // One quiet bar at the end is the last sound that rings out.
    let falls_from = (1..bars.len().saturating_sub(1)).find(|from| {
        let before = &bars[from.saturating_sub(LEAD_BARS)..*from];
        let before = before.iter().map(|bar| bar.all).sum::<f32>() / before.len() as f32;
        bars[*from..].iter().all(|bar| bar.all < before - FALL_DB)
    });
    Shape {
        bars,
        jumps,
        falls_from,
    }
}

/// The steps of a bar (1 to 16) where the drums strike, by the kind of drum.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DrumSteps {
    pub kick: Vec<usize>,
    pub snare: Vec<usize>,
}

/// Where the drums strike in the bars that begin at `starts`.
pub fn drum_steps(drums: &StereoAudio, starts: &[f64], bar: f64) -> Vec<DrumSteps> {
    /// The kick is low. A snare or a clap is loudest here, under the hats.
    const KICK_HZ: f64 = 120.0;
    const SNARE_HZ: [f64; 2] = [900.0, 4_000.0];
    /// A strike is this near (dB) to the loudest one of its kind in the song.
    const NEAR_DB: f64 = 9.0;
    /// A strike is heard at once, and what rings on belongs to it.
    const STRIKE: f64 = 0.06;
    let rate = f64::from(drums.sample_rate);
    let design = |mode, hz| StereoBiquad::new(BiquadCoeffs::design(mode, rate, hz, 0.707, 0.0));
    let mut kick = [
        design(BiquadMode::Lowpass, KICK_HZ),
        design(BiquadMode::Lowpass, KICK_HZ),
    ];
    let mut snare = [
        design(BiquadMode::Highpass, SNARE_HZ[0]),
        design(BiquadMode::Lowpass, SNARE_HZ[1]),
    ];
    let band = |filters: &mut [StereoBiquad; 2]| -> Vec<f64> {
        let sides = drums.left.iter().zip(&drums.right);
        sides
            .map(|(left, right)| {
                let mut both = (f64::from(*left), f64::from(*right));
                for filter in filters.iter_mut() {
                    both = filter.process_sample(both.0, both.1);
                }
                both.0 * both.0 + both.1 * both.1
            })
            .collect()
    };
    let strikes = |power: &[f64]| -> Vec<Vec<usize>> {
        let at = |time: f64| {
            let from = ((time * rate).max(0.0) as usize).min(power.len());
            let to = (from + (STRIKE * rate) as usize).min(power.len());
            power[from..to].iter().sum::<f64>()
        };
        let steps: Vec<Vec<f64>> = (starts.iter())
            .map(|start| {
                (0..16)
                    .map(|step| at(start + f64::from(step) * bar / 16.0))
                    .collect()
            })
            .collect();
        let loudest = steps.iter().flatten().copied().fold(0.0, f64::max);
        let least = loudest * 10_f64.powf(-NEAR_DB / 10.0);
        // The step before is quieter: it is struck here and does not only ring on.
        let struck = |bar: &Vec<f64>, step: usize| {
            bar[step] > least && (step == 0 || bar[step] > bar[step - 1] * 1.5)
        };
        (steps.iter())
            .map(|bar| (0..16).filter(|s| struck(bar, *s)).map(|s| s + 1).collect())
            .collect()
    };
    let (kicks, snares) = (strikes(&band(&mut kick)), strikes(&band(&mut snare)));
    (kicks.into_iter().zip(snares))
        .map(|(kick, snare)| DrumSteps { kick, snare })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kick_and_a_snare_are_told_apart_by_their_steps() {
        const RATE: u32 = 16_000;
        let sound: Vec<f32> = (0..RATE * 2)
            .map(|at| {
                let time = f64::from(at) / f64::from(RATE);
                let since = time % 0.5;
                let hz = if ((time / 0.5) as usize).is_multiple_of(2) {
                    60.0
                } else {
                    2_000.0
                };
                ((since * hz * std::f64::consts::TAU).sin() * (-since * 40.0).exp()) as f32
            })
            .collect();
        let drums = StereoAudio::new(sound.clone(), sound, RATE, RATE, 2);
        let steps = drum_steps(&drums, &[0.0], 2.0);
        assert_eq!(
            (&steps[0].kick[..], &steps[0].snare[..]),
            (&[1, 9][..], &[5, 13][..])
        );
    }

    #[test]
    fn a_jump_its_lead_and_a_falling_end_are_found() {
        const RATE: u32 = 8_000;
        // Bars of one second: quiet and duller each bar, then loud, then nearly nothing.
        let levels = [0.05, 0.05, 0.05, 0.05, 0.5, 0.5, 0.5, 0.5, 0.02, 0.01];
        let sound: Vec<f32> = (0..RATE * 10)
            .map(|at| {
                let time = f64::from(at) / f64::from(RATE);
                let bar = time as usize;
                let bright = if bar < 2 { 1.0 } else { 0.1 };
                let wave = |hz: f64| (time * hz * std::f64::consts::TAU).sin();
                (levels[bar] * (wave(200.0) + bright * wave(3_800.0))) as f32
            })
            .collect();
        let silent = StereoAudio::new(
            vec![0.0; sound.len()],
            vec![0.0; sound.len()],
            RATE,
            RATE,
            2,
        );
        let loud = StereoAudio::new(sound.clone(), sound, RATE, RATE, 2);
        let sounds = [loud, silent.clone(), silent.clone(), silent];
        let found = shape(&sounds, 1.0);
        assert_eq!((found.bars.len(), &found.jumps[..]), (10, &[4][..]));
        let lead = found.lead(4);
        assert!(
            lead.len() == 4 && lead[3].bright < lead[0].bright - 10.0,
            "{lead:?}"
        );
        assert_eq!(found.falls_from, Some(8));
        let rings = |part: &StereoAudio| {
            let short = part.left[..RATE as usize * 9].to_vec();
            StereoAudio::new(short.clone(), short, RATE, RATE, 2)
        };
        assert_eq!(shape(&sounds.each_ref().map(rings), 1.0).falls_from, None);
    }
}
