//! Whether parts that are laid together from different places of a song are in the same chords.
//!
//! The singing of one place over the bass of another is what makes a remix, and what makes it sound
//! wrong when the chords differ. The notes of the song are measured in both places, every half bar.
//! Told to the agent as a hint and never judged: two chords can rub on purpose.

use std::collections::BTreeMap;

use cecil_audio_plan::SongPart;
use cecil_audio_plan::remix_song::{Cut, cuts_of};
use cecil_schema::SongRemix;
use realfft::RealFftPlanner;

use crate::decode::StereoAudio;

/// Under this the notes of two places have little to do with each other (1 is the same notes).
const CLASH: f32 = 0.5;
/// A place that fits at least this well is worth moving to.
const FITS: f32 = 0.7;
/// A shorter meeting is over before the chords are heard.
const LEAST_HALF_BARS: usize = 4;
/// How many bars around a piece are tried for one that fits.
const TRIED_BARS: i32 = 3;
/// The notes that make the chord, in Hz.
const NOTES_HZ: std::ops::Range<f64> = 50.0..2_000.0;
const SIZE: usize = 1 << 16;
/// A place this far (as a share of the power) under the loudest has no chord.
const SILENT: f32 = 1e-4;

/// A part whose chords are not those of what plays under it. All times are seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct Clash {
    pub part: SongPart,
    /// Where in the remix.
    pub at: f64,
    /// Where in the song the part is from, and what plays under it there.
    pub from: f64,
    pub under: SongPart,
    pub under_from: f64,
    /// Where in the song it would be from to fit.
    pub fits_from: f64,
}

/// The parts of a remix that clash, in the order of time.
pub fn clashes(remix: &SongRemix, song: [&StereoAudio; 4]) -> Vec<Clash> {
    let [drums, bass, vocals, other] = SongPart::ALL.map(|part| cuts_of(remix, part));
    drop(drums);
    let mut notes = Notes::of(song, remix.bar() / 2.0);
    let mut found = Vec::new();
    let over_bass: [(_, &Vec<Cut>, &[_]); 2] = [
        (SongPart::Other, &other, &[(SongPart::Bass, &bass)]),
        (
            SongPart::Vocals,
            &vocals,
            &[(SongPart::Bass, &bass), (SongPart::Other, &other)],
        ),
    ];
    for (part, line, under) in over_bass {
        let mut meetings: BTreeMap<usize, Vec<Meeting>> = BTreeMap::new();
        for cut in line.iter().filter(|cut| plain(remix, cut)) {
            let half = notes.half;
            let count = (cut.seconds / half + 0.01) as usize;
            for at in (0..count).map(|index| cut.at + index as f64 * half) {
                let below = under.iter().find_map(|(part, line)| {
                    let below = line
                        .iter()
                        .find(|c| c.at <= at + 0.01 && at + half <= c.end() + 0.01);
                    below.map(|below| (*part, below))
                });
                if let Some((under, below)) = below.filter(|(_, below)| plain(remix, below)) {
                    meetings.entry(cut.piece).or_default().push(Meeting {
                        at,
                        from: cut.from + at - cut.at,
                        under,
                        under_from: below.from + at - below.at,
                    });
                }
            }
        }
        for met in meetings
            .into_values()
            .filter(|met| met.len() >= LEAST_HALF_BARS)
        {
            if met.iter().all(|m| (m.from - m.under_from).abs() < 0.01) {
                continue;
            }
            let bar = remix.bar();
            let mut fit = |bars: i32| notes.fit(&met, f64::from(bars) * bar);
            if fit(0).is_none_or(|fit| fit >= CLASH) {
                continue;
            }
            let tried: Vec<(i32, f32)> = (-TRIED_BARS..=TRIED_BARS)
                .filter_map(|bars| Some((bars, fit(bars)?)))
                .collect();
            let best = tried.iter().map(|tried| tried.1).fold(0.0, f32::max);
            // The nearest of those that fit as well as the best one.
            let near = (tried.into_iter())
                .filter(|tried| tried.1 >= FITS.max(best - 0.05))
                .min_by_key(|tried| tried.0.abs());
            if let Some((bars, _)) = near {
                let first = &met[0];
                found.push(Clash {
                    part,
                    at: first.at,
                    from: first.from,
                    under: first.under,
                    under_from: first.under_from,
                    fits_from: first.from + f64::from(bars) * bar,
                });
            }
        }
    }
    found.sort_by(|a, b| a.at.total_cmp(&b.at));
    found
}

/// It plays as recorded, so its chord is the one that is measured.
fn plain(remix: &SongRemix, cut: &Cut) -> bool {
    !cut.reverse && cut.speed == 1.0 && remix.pieces[cut.piece].hits.is_empty()
}

/// Half a bar where a part plays over another one.
struct Meeting {
    at: f64,
    from: f64,
    under: SongPart,
    under_from: f64,
}

/// The notes of the song at any of its places, measured once each.
struct Notes {
    sound: Vec<f32>,
    rate: f64,
    half: f64,
    loudest: f32,
    planner: RealFftPlanner<f32>,
    known: BTreeMap<i64, Option<[f32; 12]>>,
}

impl Notes {
    /// The bass and the instruments make the chord; drums and singing only blur it.
    fn of(song: [&StereoAudio; 4], half: f64) -> Self {
        let [_, bass, _, other] = song;
        let sides = (bass.left.iter().zip(&bass.right)).zip(other.left.iter().zip(&other.right));
        let sound: Vec<f32> = sides
            .map(|((a, b), (c, d))| (a + b + c + d) / 2.0)
            .collect();
        let rate = f64::from(bass.sample_rate);
        let loudest = (sound.chunks((rate * half) as usize + 1))
            .map(power)
            .fold(0.0, f32::max);
        Self {
            sound,
            rate,
            half,
            loudest,
            planner: RealFftPlanner::new(),
            known: BTreeMap::new(),
        }
    }

    /// How well the meetings fit when the part comes from `later` seconds further on.
    fn fit(&mut self, met: &[Meeting], later: f64) -> Option<f32> {
        let mut fits = Vec::new();
        for one in met {
            if let (Some(a), Some(b)) = (self.at(one.from + later), self.at(one.under_from)) {
                fits.push(a.iter().zip(&b).map(|(a, b)| a * b).sum::<f32>());
            }
        }
        (fits.len() >= LEAST_HALF_BARS).then(|| fits.iter().sum::<f32>() / fits.len() as f32)
    }

    /// How strong each of the twelve notes is in the half bar from `time` on.
    fn at(&mut self, time: f64) -> Option<[f32; 12]> {
        let key = (time * 1_000.0).round() as i64;
        if let Some(known) = self.known.get(&key) {
            return *known;
        }
        let measured = self.measure(time);
        self.known.insert(key, measured);
        measured
    }

    fn measure(&mut self, time: f64) -> Option<[f32; 12]> {
        let from = (time.max(0.0) * self.rate) as usize;
        let long = ((self.half * self.rate) as usize).min(SIZE);
        let some = self.sound.get(from..from + long).filter(|_| time > -0.01)?;
        if power(some) <= self.loudest * SILENT {
            return None;
        }
        let mut input = vec![0.0_f32; SIZE];
        for (index, (to, sample)) in input.iter_mut().zip(some).enumerate() {
            let turn = std::f32::consts::TAU * index as f32 / long as f32;
            *to = sample * (0.5 - 0.5 * turn.cos());
        }
        let plan = self.planner.plan_fft_forward(SIZE);
        let mut output = plan.make_output_vec();
        plan.process(&mut input, &mut output).ok()?;
        let mut notes = [0.0_f32; 12];
        for (index, value) in output.iter().enumerate() {
            let hz = index as f64 * self.rate / SIZE as f64;
            if NOTES_HZ.contains(&hz) {
                let note = (12.0 * (hz / 440.0).log2()).round() as i64;
                notes[note.rem_euclid(12) as usize] += value.norm_sqr();
            }
        }
        let long = notes.iter().map(|note| note * note).sum::<f32>().sqrt();
        (long > 0.0).then(|| notes.map(|note| note / long))
    }
}

fn power(some: &[f32]) -> f32 {
    some.iter().map(|sample| sample * sample).sum::<f32>() / some.len().max(1) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use cecil_audio_plan::remix_song::{SaidPiece, lay};
    use serde_json::{Value, json};

    const RATE: u32 = 8000;

    /// Sixteen bars of 2 s whose bass and instruments play four chords, one a bar, again and again.
    fn song() -> [StereoAudio; 4] {
        let tone = |up: f64| {
            let sound: Vec<f32> = (0..RATE * 32)
                .map(|at| {
                    let time = f64::from(at) / f64::from(RATE);
                    let hz = [110.0, 146.83, 98.0, 130.81][(time / 2.0) as usize % 4] * up;
                    ((time * hz * std::f64::consts::TAU).sin() * 0.2) as f32
                })
                .collect();
            StereoAudio::new(sound.clone(), sound, RATE, RATE, 2)
        };
        [tone(1.0), tone(1.0), tone(2.0), tone(4.0)]
    }

    fn found(pieces: Value) -> Vec<Clash> {
        let mut remix = SongRemix {
            song_seconds: 32.0,
            beat: 0.5,
            ..SongRemix::default()
        };
        let pieces: Vec<SaidPiece> = serde_json::from_value(pieces).unwrap();
        lay(&mut remix, &pieces).unwrap();
        clashes(&remix, song().each_ref())
    }

    #[test]
    fn a_part_over_other_chords_is_told_with_the_bar_that_fits() {
        let bass = json!({ "from": 1, "bars": 4, "parts": "drums bass", "why": "The beat" });
        let over = |from: u32| json!({ "from": from, "at": 1, "bars": 4, "parts": "vocals", "why": "The voice" });
        assert_eq!(found(json!([bass, over(1)])), []);
        // Two rounds of the chords later it is the same chord again.
        assert_eq!(found(json!([bass, over(9)])), []);
        let told = found(json!([bass, over(10)]));
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(
            (told[0].at, told[0].from, told[0].fits_from),
            (0.0, 18.0, 16.0)
        );
        assert_eq!(
            (told[0].part, told[0].under),
            (SongPart::Vocals, SongPart::Bass)
        );
    }
}
