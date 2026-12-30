//! Splits a song with SCNet (<https://github.com/starrytong/SCNet>), whoever runs the model: this
//! turns the song into what the model reads and its answers into sound.
//!
//! The model hears 11 seconds at a time, so a song goes through it in pieces that overlap by
//! half, and each piece fades into the next.

use std::ops::Range;

use realfft::num_complex::Complex32;

use super::stft::Stft;
use super::{SONG_RATE, SongParts, Stereo, in_it};

/// One piece: 11 seconds.
const PIECE: usize = 11 * SONG_RATE as usize;
const STEP: usize = PIECE / 2;
const FADE: usize = PIECE / 10;
/// The spectra the model reads: how long, how far apart, how many of one piece.
const SIZE: usize = 4_096;
const HOP: usize = 1_024;
const FRAMES: usize = 476;
const BINS: usize = SIZE / 2 + 1;
/// One number for each pitch and moment.
const PLANE: usize = BINS * FRAMES;
/// Left and right, each as a real and an imaginary plane.
const PLANES: usize = 4;
/// The model's parts in its order. The third ("other") is not read: it is the rest of the song.
const PARTS: usize = 4;
const DRUMS: usize = 0;
const BASS: usize = 1;
const VOCALS: usize = 3;

/// A stretch of the song that is split.
pub struct SplitStep {
    /// Up to this second of the song.
    pub until: f64,
    /// The voice goes through its second time.
    pub again: bool,
    /// How loud the drums, the bass, the voice and the rest are in the stretch that is new
    /// ([`LEVELS_A_SECOND`]); empty the second time.
    pub levels: [Vec<f32>; 4],
}

/// How many levels a [`SplitStep`] has for a second of the song.
pub const LEVELS_A_SECOND: usize = 10;

/// The loudest moment of each part (left side) in every tenth of a second of `done`.
fn levels_of(
    done: Range<usize>,
    song: &Stereo,
    parts: &[Stereo; 3],
    weight: &[f32],
) -> [Vec<f32>; 4] {
    let each = SONG_RATE as usize / LEVELS_A_SECOND;
    let mut levels: [Vec<f32>; 4] = Default::default();
    for from in done.clone().step_by(each) {
        let mut loudest = [0.0_f32; 4];
        for i in from..(from + each).min(done.end) {
            let [drums, bass, vocals] = parts.each_ref().map(|part| part[0][i] / weight[i]);
            let now = [drums, bass, vocals, song[0][i] - drums - bass - vocals];
            for (loudest, now) in loudest.iter_mut().zip(now) {
                *loudest = loudest.max(now.abs());
            }
        }
        for (levels, loudest) in levels.iter_mut().zip(loudest) {
            levels.push(loudest);
        }
    }
    levels
}

/// Splits a song. `run` shows the model one piece (its spectra, `PLANES * PLANE` numbers) and gives
/// its answer (`PARTS` times as many).
///
/// The voice goes through a second time by itself: the first time it keeps a little of the band,
/// which is heard between the sung lines. What the second time takes out is in the rest.
///
/// `told` hears of every stretch of the song that is done.
pub fn split(
    song: &Stereo,
    mut run: impl FnMut(&[f32]) -> Result<Vec<f32>, String>,
    mut told: impl FnMut(SplitStep),
) -> Result<SongParts, String> {
    let mut first = |done: Range<usize>, parts: &[Stereo; 3], weight: &[f32]| {
        told(SplitStep {
            until: done.end as f64 / f64::from(SONG_RATE),
            again: false,
            levels: levels_of(done, song, parts, weight),
        });
    };
    let [drums, bass, mut vocals] = in_pieces(song, [DRUMS, BASS, VOCALS], &mut run, &mut first)?;
    if in_it(&vocals, song) {
        let mut second = |done: Range<usize>, _: &[Stereo; 1], _: &[f32]| {
            told(SplitStep {
                until: done.end as f64 / f64::from(SONG_RATE),
                again: true,
                levels: Default::default(),
            });
        };
        [vocals] = in_pieces(&vocals, [VOCALS], &mut run, &mut second)?;
    }
    Ok(SongParts::new(song, drums, bass, vocals))
}

/// Sends a sound through `run` piece by piece and joins the parts `read` of the answers.
fn in_pieces<const N: usize>(
    song: &Stereo,
    read: [usize; N],
    run: &mut impl FnMut(&[f32]) -> Result<Vec<f32>, String>,
    told: &mut impl FnMut(Range<usize>, &[Stereo; N], &[f32]),
) -> Result<[Stereo; N], String> {
    let length = song[0].len();
    // No window: the model was trained without one. Its spectra are scaled by the root of their
    // length.
    let stft = Stft::new(HOP, vec![1.0; SIZE]);
    let scale = (SIZE as f32).sqrt();
    let mut joined = read.map(|_| [vec![0.0_f32; length], vec![0.0_f32; length]]);
    let mut input = vec![0.0; PLANES * PLANE];
    let mut weight = vec![0.0_f32; length];
    let mut from = 0;
    loop {
        let to = (from + PIECE).min(length);
        for (channel, planes) in song.iter().zip(input.as_chunks_mut::<{ 2 * PLANE }>().0) {
            let mut piece = channel[from..to].to_vec();
            piece.resize((FRAMES - 1) * HOP, 0.0);
            let (re, im) = planes.split_at_mut(PLANE);
            for (i, value) in stft.forward(&piece).iter().enumerate() {
                let at = i % BINS * FRAMES + i / BINS;
                re[at] = value.re / scale;
                im[at] = value.im / scale;
            }
        }
        let parts = run(&input)?;
        if parts.len() != PARTS * PLANES * PLANE {
            return Err("the song model gave another size".into());
        }
        let fade = |i: usize| ((i + 1).min(PIECE - i) as f32 / FADE as f32).min(1.0);
        for (part, sides) in read.iter().zip(&mut joined) {
            for (side, out) in sides.iter_mut().enumerate() {
                let (re, im) =
                    parts[(part * PLANES + side * 2) * PLANE..][..2 * PLANE].split_at(PLANE);
                let spectra = (0..PLANE)
                    .map(|i| i % BINS * FRAMES + i / BINS)
                    .map(|at| Complex32::new(re[at], im[at]) * scale)
                    .collect();
                let sound = stft.inverse(spectra, to - from);
                for (i, (out, s)) in out[from..to].iter_mut().zip(sound).enumerate() {
                    *out += s * fade(i);
                }
            }
        }
        for (i, weight) in weight[from..to].iter_mut().enumerate() {
            *weight += fade(i);
        }
        // The next piece still changes what comes after its start.
        let done = if to == length { length } else { from + STEP };
        told(from..done, &joined, &weight);
        if to == length {
            break;
        }
        from += STEP;
    }

    for side in joined.iter_mut().flatten() {
        side.iter_mut().zip(&weight).for_each(|(s, w)| *s /= w);
    }
    Ok(joined)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_song_goes_through_in_pieces_and_comes_back_whole() {
        // 26 s: more than two pieces, and no whole number of them.
        let length = 26 * SONG_RATE as usize + 123;
        let song = [441.0, 1_000.0].map(|hz: f32| -> Vec<f32> {
            (0..length)
                .map(|i| 0.3 * (std::f32::consts::TAU * hz * i as f32 / SONG_RATE as f32).sin())
                .collect()
        });
        let mut pieces = 0;
        // A "model" that hears a quarter of everything as drums, as bass and as the rest, and half
        // of it as voice.
        let mut steps = Vec::new();
        let model = |piece: &[f32]| {
            assert_eq!(piece.len(), PLANES * PLANE, "however long the song is");
            pieces += 1;
            let shares = [0.25, 0.25, 0.25, 0.5];
            Ok((shares.iter())
                .flat_map(|share| piece.iter().map(move |v| v * share))
                .collect())
        };
        let parts = split(&song, model, |step| steps.push(step)).expect("split");
        let untils: Vec<_> = steps.iter().map(|s| (s.until.round(), s.again)).collect();
        let once = [6.0, 11.0, 17.0, 26.0];
        assert_eq!(
            untils,
            [false, true]
                .map(|again| once.map(|until| (until, again)))
                .concat()
        );
        for (part, share) in [0.25, 0.25, 0.25, 0.25].into_iter().enumerate() {
            let levels: Vec<f32> = steps.iter().flat_map(|s| s.levels[part].clone()).collect();
            assert_eq!(levels.len(), 261, "ten a second");
            assert!(levels.iter().all(|l| *l < 0.3 * 0.5 + 0.01), "{share}");
        }
        assert_eq!(pieces, 8, "the voice goes through again");
        let parts = [parts.drums, parts.bass, parts.vocals, parts.other];
        for (part, share) in parts.iter().zip([0.25, 0.25, 0.25, 0.25]) {
            for (part, song) in part.iter().zip(&song) {
                assert_eq!(part.len(), length);
                let far = (part.iter().zip(song))
                    .map(|(p, s)| (p - s * share).abs())
                    .fold(0.0, f32::max);
                assert!(far < 1e-4, "{far} away from {share} of the song");
            }
        }
    }
}
