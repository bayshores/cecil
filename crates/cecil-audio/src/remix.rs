//! Turns the pieces of a remix into its four parts, as sound.
//!
//! Every cut starts a moment early, so the hit it begins with is whole, and crosses over with what
//! plays before it. Cuts that go on where the last one stopped are played as one, untouched.

use cecil_audio_plan::remix_song::{Cut, cuts_of};
use cecil_schema::{FilterKeeps, RemixFilter, SongPart, SongRemix};

use crate::AudioError;
use crate::decode::StereoAudio;
use crate::dsp::{BiquadCoeffs, BiquadMode, StereoBiquad, TruePeakLimiter};

/// How early a cut starts, and how long it takes to give way to the next one.
const EARLY: f64 = 0.004;
const RISE: f64 = 0.003;
/// Sound played backward has no hit at its start, so it comes in softer.
const RISE_BACKWARD: f64 = 0.010;
/// What is left of the drums under a drum cut: the hats and cymbals.
const TOPS_HZ: f64 = 4_500.0;
const TOPS_GAIN: f64 = 0.8;
/// Seconds a filter runs before what it is used for, so it has settled.
const SETTLE: f64 = 0.4;
/// The two halves of a steep filter with the corner of a Butterworth one.
const STEEP: [f64; 2] = [0.541, 1.307];
/// A sweep moves on every this many frames.
const SWEEP_FRAMES: usize = 32;
/// The echo repeats after three steps of a bar's sixteen, each time darker and on the other side.
const ECHO_BEATS: f64 = 0.75;
const ECHO_REPEATS: usize = 7;
const ECHO_FEEDBACK: f64 = 0.62;
const ECHO_LOW_HZ: f64 = 350.0;
const ECHO_HIGH_HZ: f64 = 3_600.0;

type Pair = [Vec<f32>; 2];

/// The four parts of the remix, in the order of [`SongPart::ALL`], from the four of the recording.
/// `clean` is the singing for the pieces that ask for it clean, as long as the singing.
pub fn remixed_parts(
    remix: &SongRemix,
    song: [&StereoAudio; 4],
    clean: Option<&StereoAudio>,
) -> Result<[StereoAudio; 4], AudioError> {
    let rate = song[0].sample_rate;
    if rate == 0 || (song.iter().chain(&clean)).any(|part| part.sample_rate != rate) {
        return Err(AudioError::Audio(
            "the four parts of the song do not have one sample rate".into(),
        ));
    }
    let lines = SongPart::ALL.map(|part| cuts_of(remix, part));
    let sr = f64::from(rate);
    let echoes = (lines.iter().flatten())
        .filter(|cut| cut.echo > 0.0)
        .map(|cut| cut.end() + ECHO_REPEATS as f64 * ECHO_BEATS * remix.beat)
        .fold(0.0, f64::max);
    let frames = (remix.seconds().max(echoes) * sr).round() as usize;
    let mut parts = lines.iter().zip(song).map(|(line, song)| {
        let [left, right] = part_of(line, song, clean.unwrap_or(song), frames, remix.beat);
        StereoAudio::new(left, right, rate, rate, 2)
    });
    Ok(std::array::from_fn(|_| parts.next().expect("four parts")))
}

/// All four together: the whole remix.
pub fn together(parts: &[StereoAudio; 4]) -> StereoAudio {
    let mut whole = parts[0].clone();
    for part in &parts[1..] {
        for (sum, add) in [
            (&mut whole.left, &part.left),
            (&mut whole.right, &part.right),
        ] {
            sum.iter_mut().zip(add).for_each(|(sum, add)| *sum += add);
        }
    }
    whole
}

/// The whole remix for a file of whole numbers, which holds nothing over 1: its loudest moments
/// are turned down as the mixer does it.
pub fn for_a_file(parts: &[StereoAudio; 4]) -> StereoAudio {
    let mut whole = together(parts);
    let over = |side: &[f32]| side.iter().any(|sample| sample.abs() > 1.0);
    if !over(&whole.left) && !over(&whole.right) {
        return whole;
    }
    let mut limiter = TruePeakLimiter::standard(whole.sample_rate);
    let (late, count) = (limiter.latency_frames(), whole.left.len());
    for at in 0..count + late {
        let side = |side: &[f32]| f64::from(side.get(at).copied().unwrap_or(0.0));
        let (left, right) = limiter.process_sample(side(&whole.left), side(&whole.right));
        if let Some(to) = at.checked_sub(late) {
            (whole.left[to], whole.right[to]) = (left as f32, right as f32);
        }
    }
    whole
}

fn part_of(
    line: &[Cut],
    song: &StereoAudio,
    clean: &StereoAudio,
    frames: usize,
    beat: f64,
) -> Pair {
    let sr = f64::from(song.sample_rate);
    let mut out: Pair = [vec![0.0; frames], vec![0.0; frames]];
    let mut sent: Option<Pair> = None;
    let mut at = 0;
    while at < line.len() {
        let mut end = at + 1;
        while end < line.len() && line[end - 1].joins(&line[end]) && line[end].echo == line[at].echo
        {
            end += 1;
        }
        let run = &line[at..end];
        let sound = read(run, if run[0].clean { clean } else { song }, frames);
        add(&mut out, &sound, 1.0);
        if run[0].echo > 0.0 {
            let sent = sent.get_or_insert_with(|| [vec![0.0; frames], vec![0.0; frames]]);
            add(sent, &sound, run[0].echo);
        }
        at = end;
    }
    if let Some(sent) = sent {
        echo(
            &mut out,
            sent,
            sr,
            (ECHO_BEATS * beat * sr).round() as usize,
        );
    }
    out
}

/// The sound of cuts that go on in one another, and the frame of the remix it starts at.
fn read(run: &[Cut], song: &StereoAudio, frames: usize) -> (usize, Pair) {
    let sr = f64::from(song.sample_rate);
    let (first, last) = (run[0], run[run.len() - 1]);
    let start = (((first.at - EARLY) * sr).round().max(0.0) as usize).min(frames);
    let end = ((last.end() * sr).round() as usize).min(frames);
    let count = end.saturating_sub(start);
    // Where in the recording a frame of the remix is. A plain cut lands on whole frames, so it is
    // the recording itself and not a guess between two of its samples.
    let plain = first.speed == 1.0 && !first.reverse;
    let shift = ((first.from - first.at) * sr).round();
    let place = |frame: f64| match (plain, first.reverse) {
        (true, _) => frame + shift,
        (_, false) => (first.from + (frame / sr - first.at) * first.speed) * sr,
        (_, true) => (first.from + (first.end() - frame / sr) * first.speed) * sr,
    };
    let settle = if first.tops || first.filter.is_some() {
        (SETTLE * sr) as usize
    } else {
        0
    };
    let mut sound: Pair = [Vec::with_capacity(count), Vec::with_capacity(count)];
    let mut sweep = first.filter.map(|filter| Sweep::new(filter, sr));
    let mut filters = STEEP.map(|q| {
        StereoBiquad::new(BiquadCoeffs::design(
            BiquadMode::Highpass,
            sr,
            TOPS_HZ,
            q,
            0.0,
        ))
    });
    for frame in 0..settle + count {
        let time = start as f64 + frame as f64 - settle as f64;
        let mut both = song.sample_cubic(place(time));
        if first.tops {
            let (mut left, mut right) = (f64::from(both.0), f64::from(both.1));
            for filter in &mut filters {
                (left, right) = filter.process_sample(left, right);
            }
            both = ((left * TOPS_GAIN) as f32, (right * TOPS_GAIN) as f32);
        }
        if let Some(sweep) = &mut sweep {
            let along = (time / sr - first.at) / first.seconds.max(1e-9);
            both = sweep.pass(both, frame, along);
        }
        if frame >= settle {
            sound[0].push(both.0);
            sound[1].push(both.1);
        }
    }
    let rise = if first.reverse { RISE_BACKWARD } else { RISE } * sr;
    let fall = EARLY * sr;
    let mut now = 0;
    for frame in 0..count {
        let time = (start + frame) as f64 / sr;
        while now + 1 < run.len() && time >= run[now + 1].at {
            now += 1;
        }
        let cut = &run[now];
        let along = ((time - cut.at) / cut.seconds.max(1e-9)).clamp(0.0, 1.0);
        let level = cut.gain[0] + (cut.gain[1] - cut.gain[0]) * along;
        let edge = (frame as f64 / rise).min((count - frame) as f64 / fall);
        let gain = (level * edge.min(1.0)) as f32;
        for side in &mut sound {
            side[frame] *= gain;
        }
    }
    (start, sound)
}

/// A filter that moves while it plays.
struct Sweep {
    filter: RemixFilter,
    rate: f64,
    steps: [StereoBiquad; 2],
}

impl Sweep {
    fn new(filter: RemixFilter, rate: f64) -> Self {
        let steps = Self::at(&filter, rate, 0.0).map(StereoBiquad::new);
        Self {
            filter,
            rate,
            steps,
        }
    }

    fn at(filter: &RemixFilter, rate: f64, along: f64) -> [BiquadCoeffs; 2] {
        let mode = match filter.keeps {
            FilterKeeps::Above => BiquadMode::Highpass,
            FilterKeeps::Below => BiquadMode::Lowpass,
        };
        let hz = filter.hz_at(along).min(rate * 0.45);
        STEEP.map(|q| BiquadCoeffs::design(mode, rate, hz, q, 0.0))
    }

    fn pass(&mut self, both: (f32, f32), frame: usize, along: f64) -> (f32, f32) {
        if frame.is_multiple_of(SWEEP_FRAMES) {
            let now = Self::at(&self.filter, self.rate, along);
            for (step, now) in self.steps.iter_mut().zip(now) {
                step.set_coeffs(now);
            }
        }
        let (mut left, mut right) = (f64::from(both.0), f64::from(both.1));
        for step in &mut self.steps {
            (left, right) = step.process_sample(left, right);
        }
        (left as f32, right as f32)
    }
}

fn add(out: &mut Pair, (start, sound): &(usize, Pair), gain: f64) {
    for (out, sound) in out.iter_mut().zip(sound) {
        let to = out[*start..].iter_mut().zip(sound);
        to.for_each(|(out, sample)| *out += sample * gain as f32);
    }
}

fn echo(out: &mut Pair, mut sent: Pair, sr: f64, every: usize) {
    let frames = out[0].len();
    for repeat in 1..=ECHO_REPEATS {
        let mut filters = [
            (BiquadMode::Highpass, ECHO_LOW_HZ),
            (BiquadMode::Lowpass, ECHO_HIGH_HZ),
        ]
        .map(|(mode, hz)| StereoBiquad::new(BiquadCoeffs::design(mode, sr, hz, 0.5, 0.0)));
        let [left, right] = &mut sent;
        for (left, right) in left.iter_mut().zip(right) {
            let mut both = (f64::from(*left), f64::from(*right));
            for filter in &mut filters {
                both = filter.process_sample(both.0, both.1);
            }
            *left = (both.0 * ECHO_FEEDBACK) as f32;
            *right = (both.1 * ECHO_FEEDBACK) as f32;
        }
        sent.swap(0, 1);
        let late = (repeat * every).min(frames);
        for (out, side) in out.iter_mut().zip(&sent) {
            let to = out[late..].iter_mut().zip(side);
            to.for_each(|(out, sample)| *out += sample);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cecil_audio_plan::remix_song::{SaidPiece, lay};
    use serde_json::{Value, json};

    const RATE: u32 = 8_000;

    /// 16 seconds, a different steady tone in each part; bars of two seconds.
    fn parts() -> [StereoAudio; 4] {
        [330.0, 110.0, 440.0, 550.0].map(|hz: f64| {
            let wave = |i: usize| (i as f64 / f64::from(RATE) * hz * std::f64::consts::TAU).sin();
            let left: Vec<f32> = (0..16 * RATE as usize)
                .map(|i| wave(i) as f32 * 0.2)
                .collect();
            StereoAudio::new(left.clone(), left, RATE, RATE, 2)
        })
    }

    fn remix(pieces: Value) -> [StereoAudio; 4] {
        let mut remix = SongRemix {
            song_seconds: 16.0,
            beat: 0.5,
            ..SongRemix::default()
        };
        let said: Vec<SaidPiece> = serde_json::from_value(pieces).unwrap();
        lay(&mut remix, &said).unwrap();
        let song = parts();
        remixed_parts(&remix, song.each_ref(), None).unwrap()
    }

    #[test]
    fn a_song_that_is_only_cut_and_joined_again_is_the_song() {
        let made = remix(json!([
            { "from": 1, "bars": 8, "why": "The song" },
            { "from": 3, "at": 3, "bars": 2, "why": "The same bars again" }
        ]));
        for (made, song) in made.iter().zip(parts()) {
            assert_eq!(made.len(), song.len());
            let inside = 40..song.len() - 40;
            assert_eq!(made.left[inside.clone()], song.left[inside]);
        }
    }

    #[test]
    fn a_cut_neither_clicks_nor_leaves_a_hole() {
        let made = remix(json!([
            { "from": 1, "bars": 2, "why": "One" },
            { "from": "6:4", "bars": 2, "why": "Two" },
            { "from": 2, "at": 2, "bars": 1, "parts": "bass", "hits": [[1, 3, 1], [5, 9, 2], [9, 2, 1]],
              "why": "Three" }
        ]));
        for (part, song) in made.iter().zip(parts()) {
            let step = |sound: &StereoAudio| {
                let steps = sound.left.windows(2).map(|pair| (pair[1] - pair[0]).abs());
                steps.fold(0.0_f32, f32::max)
            };
            assert!(
                step(part) < step(&song) * 1.8,
                "{} {}",
                step(part),
                step(&song)
            );
            // In every 20 ms something is heard.
            let quiet = (part.left[80..part.len() - 80].as_chunks::<160>().0.iter())
                .map(|some| some.iter().fold(0.0_f32, |a, b| a.max(b.abs())))
                .fold(1.0_f32, f32::min);
            assert!(quiet > 0.08, "{quiet}");
        }
    }

    #[test]
    fn a_loud_remix_is_not_cut_off_in_its_file() {
        let quiet = remix(json!([{ "from": 1, "bars": 1, "why": "One" }]));
        assert_eq!(for_a_file(&quiet), together(&quiet));
        let mut loud = quiet;
        for part in &mut loud {
            for side in [&mut part.left, &mut part.right] {
                side.iter_mut().for_each(|sample| *sample *= 4.0);
            }
        }
        let (whole, file) = (together(&loud), for_a_file(&loud));
        let peak = |sound: &StereoAudio| sound.left.iter().fold(0.0_f32, |a, b| a.max(b.abs()));
        assert!(peak(&whole) > 1.0 && peak(&file) < 0.95, "{}", peak(&file));
        assert_eq!(file.len(), whole.len());
    }

    #[test]
    fn an_echo_goes_on_after_the_last_piece_and_only_in_its_part() {
        let made = remix(json!([
            { "from": 1, "bars": 1, "why": "One" },
            { "from": 3, "at": 2, "steps": 4, "parts": "vocals", "echo": 1.0, "why": "It rings out" }
        ]));
        let late = (3.2 * f64::from(RATE)) as usize;
        let loud = |sound: &StereoAudio| sound.left[late..].iter().any(|s| s.abs() > 0.005);
        assert!(loud(&made[2]) && !loud(&made[0]) && made[2].duration_seconds() > 5.0);
    }

    #[test]
    fn a_sweep_takes_the_low_out_and_lets_it_back() {
        let mut remix = SongRemix {
            song_seconds: 16.0,
            beat: 0.5,
            ..SongRemix::default()
        };
        let said = json!([
            { "from": 1, "bars": 2, "filter": { "above": [20, 2000] }, "why": "It rises" },
            { "from": 3, "bars": 1, "why": "All of it again" }
        ]);
        let said: Vec<SaidPiece> = serde_json::from_value(said).unwrap();
        lay(&mut remix, &said).unwrap();
        let song = parts();
        let made = remixed_parts(&remix, song.each_ref(), None).unwrap();
        let loud = |from: f64| {
            let from = (from * f64::from(RATE)) as usize;
            let some = &made[1].left[from..from + RATE as usize / 4];
            (some.iter().map(|s| s * s).sum::<f32>() / some.len() as f32).sqrt()
        };
        let as_recorded = loud(4.5);
        assert!(loud(0.1) > as_recorded * 0.9, "the bass is there at first");
        assert!(loud(3.6) < as_recorded * 0.02, "and gone before the drop");
    }
}
