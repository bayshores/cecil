//! What is wrong with the sound of a remix, and at which second: a hole the song does not have, a
//! word that is cut off, a place louder than the song ever gets.
//!
//! Clicks and two voices at once need no check: every cut is eased, and a part plays one piece at
//! a time (`cuts_of`). Whether a remix is good is not measured here.

use cecil_audio_plan::SongPart;
use cecil_audio_plan::remix_song::{Cut, cuts_of};
use cecil_schema::{RemixFault, RemixFaultKind, SongRemix};

use crate::decode::StereoAudio;

/// Seconds of one measured level.
const STEP: f64 = 0.02;
/// This far (dB) under how loud it is around it, a place is a hole.
const HOLE_DB: f32 = 20.0;
/// A shorter hole is part of the beat.
const HOLE_SECONDS: f64 = 0.2;
/// A cut this close (s) to where a word begins or ends leaves it whole.
const EDGE: f64 = 0.07;
/// A voice that is this much lower (dB) at a cut than [`NEAR`] it stops between two sounds.
const FALL_DB: f32 = 9.0;
const NEAR: f64 = 0.25;
/// Singing this far (dB) under the loudest is not missed.
const SUNG_DB: f32 = 20.0;
/// Under the loudest of the whole song by this much (dB), it is what the splitter left over and no
/// singing at all.
const LEFT_OVER_DB: f32 = 35.0;
/// Louder than the loudest moment of the song by this much (dB).
const LOUD_DB: f32 = 3.0;
/// Over how long loudness is measured, in seconds.
const LOUD_SECONDS: f64 = 0.4;
/// A piece quieter than this at a cut is already gone.
const GONE: f64 = 0.15;

/// The faults of a remix, in the order of time. `words` are the sung words of the recording, from
/// and to; without them no word is checked.
pub fn faults(
    remix: &SongRemix,
    song: [&StereoAudio; 4],
    made: &[StereoAudio; 4],
    words: &[[f64; 2]],
) -> (Vec<RemixFault>, Sung) {
    let recorded = levels(&song);
    let singing = levels(&[song[2]]);
    let loud = (loudest(&singing) - SUNG_DB).max(loudest(&recorded) - LEFT_OVER_DB);
    let heard = levels(&made.each_ref());
    let mut faults = holes(remix, &recorded, &heard);
    faults.extend(cut_words(remix, &singing, loud, words));
    faults.extend(too_loud(step_at(remix.bar()), &recorded, &heard));
    faults.sort_by(|a, b| a.at.total_cmp(&b.at));
    (faults, sung(remix, &singing, loud))
}

/// How much of a remix is singing. Told and never judged: how much is right is a matter of taste.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Sung {
    pub seconds: f64,
    /// Of those, the ones that play a line which was heard before.
    pub again: f64,
}

fn sung(remix: &SongRemix, singing: &[f32], loud: f32) -> Sung {
    let mut heard = std::collections::HashSet::new();
    let mut sung = Sung::default();
    for cut in cuts_of(remix, SongPart::Vocals) {
        let from = step_at(cut.from);
        for step in from..from + step_at(cut.seconds * cut.speed) {
            // A breath belongs to the line.
            let near = singing.get(step.saturating_sub(10)..(step + 10).min(singing.len()));
            if near.unwrap_or_default().iter().any(|level| *level > loud) {
                sung.seconds += STEP / cut.speed;
                if !heard.insert(step) {
                    sung.again += STEP / cut.speed;
                }
            }
        }
    }
    sung
}

/// How loud the loudest twentieth begins.
fn loudest(levels: &[f32]) -> f32 {
    let mut sorted = levels.to_vec();
    sorted.sort_by(f32::total_cmp);
    (sorted.get(sorted.len() * 19 / 20).copied()).unwrap_or(f32::MAX)
}

/// How loud (dB) these sound together, for every [`STEP`].
fn levels(parts: &[&StereoAudio]) -> Vec<f32> {
    let step = ((f64::from(parts[0].sample_rate) * STEP) as usize).max(1);
    let frames = parts.iter().map(|part| part.left.len()).min().unwrap_or(0);
    (0..frames / step)
        .map(|index| {
            let power: f32 = (index * step..(index + 1) * step)
                .map(|at| {
                    let side = |of: fn(&StereoAudio) -> &Vec<f32>| {
                        parts.iter().map(|part| of(part)[at]).sum::<f32>()
                    };
                    let (left, right) = (side(|p| &p.left), side(|p| &p.right));
                    (left * left + right * right) / 2.0
                })
                .sum();
            db(power / step as f32)
        })
        .collect()
}

fn db(power: f32) -> f32 {
    10.0 * (power + 1e-9).log10()
}

fn step_at(time: f64) -> usize {
    (time / STEP).max(0.0) as usize
}

/// Stretches where `yes` holds, as from and to.
fn stretches(count: usize, yes: impl Fn(usize) -> bool) -> Vec<(usize, usize)> {
    let mut found: Vec<(usize, usize)> = Vec::new();
    for index in (0..count).filter(|index| yes(*index)) {
        match found.last_mut() {
            Some(last) if last.1 == index => last.1 += 1,
            _ => found.push((index, index + 1)),
        }
    }
    found
}

/// What one is a hole against: how loud it is a bar around each step.
fn around(levels: &[f32], bar: usize) -> Vec<f32> {
    let every = (bar / 8).max(1);
    let marks: Vec<f32> = (0..levels.len())
        .step_by(every)
        .map(|at| {
            let near = &levels[at.saturating_sub(bar)..(at + bar).min(levels.len())];
            let mut near = near.to_vec();
            near.sort_by(f32::total_cmp);
            near[near.len() * 4 / 5]
        })
        .collect();
    (0..levels.len()).map(|at| marks[at / every]).collect()
}

fn holes(remix: &SongRemix, recorded: &[f32], heard: &[f32]) -> Vec<RemixFault> {
    let bar = step_at(remix.bar()).max(1);
    let count = heard.len().min(step_at(remix.seconds()));
    let heard = &heard[..count];
    let (near, near_recorded) = (around(heard, bar), around(recorded, bar));
    let lines = SongPart::ALL.map(|part| cuts_of(remix, part));
    stretches(count, |at| heard[at] < near[at] - HOLE_DB)
        .into_iter()
        // It may begin softly, and it ends in silence.
        .filter(|(from, to)| *from > 5 && *to < count)
        .filter_map(|(from, to)| {
            let (at, seconds) = (from as f64 * STEP, (to - from) as f64 * STEP);
            let middle = at + seconds / 2.0;
            let plays = |line: &Vec<Cut>| {
                let cut = line.iter().find(|c| c.at <= middle && middle < c.end())?;
                let along = if cut.reverse {
                    cut.end() - middle
                } else {
                    middle - cut.at
                };
                Some(step_at(cut.from + along * cut.speed))
            };
            let playing = lines.each_ref().map(plays);
            // The song itself is that quiet there.
            let own = |at: &usize| {
                (recorded.get(*at)).is_some_and(|level| *level < near_recorded[*at] - HOLE_DB)
            };
            // A voice takes a breath, and there is air between two drum hits.
            let some = playing.iter().any(Option::is_some);
            let least = if some { remix.beat } else { HOLE_SECONDS };
            let fault = seconds >= least - STEP / 2.0 && !playing.iter().flatten().any(own);
            fault.then(|| fault_of(RemixFaultKind::Hole, at, seconds))
        })
        .collect()
}

fn cut_words(remix: &SongRemix, singing: &[f32], loud: f32, words: &[[f64; 2]]) -> Vec<RemixFault> {
    let level = |from: f64, to: f64, pick: fn(f32, f32) -> f32| {
        let some = singing.get(step_at(from)..step_at(to).min(singing.len()));
        some.unwrap_or_default()
            .iter()
            .copied()
            .reduce(pick)
            .unwrap_or(f32::MIN)
    };
    // From and to of what is sung on through the second `time` of the recording: the voice does
    // not fall there, and where the words are known it is inside one.
    let through = |time: f64| {
        let edge = level(time - EDGE, time + EDGE, f32::min);
        let near = level(time - NEAR, time + NEAR, f32::max);
        let within = time > EDGE && step_at(time + EDGE) < singing.len();
        if !within || edge < loud || edge < near - FALL_DB {
            return None;
        }
        let known = words.iter().any(|w| w[0] - 1.0 < time && time < w[1] + 1.0);
        let word = words
            .iter()
            .find(|w| w[0] + EDGE < time && time < w[1] - EDGE);
        match (known, word) {
            (true, word) => word.copied(),
            (false, _) => Some([time - NEAR, time + NEAR]),
        }
    };
    // Chops, echoes and changed speed cut words on purpose.
    let meant =
        |cut: &Cut| cut.reverse || cut.speed != 1.0 || !remix.pieces[cut.piece].hits.is_empty();
    let line = cuts_of(remix, SongPart::Vocals);
    let mut found = Vec::new();
    for (index, cut) in line.iter().enumerate().filter(|(_, cut)| !meant(cut)) {
        let goes_on = |other: Option<&Cut>, before: bool| {
            other.is_some_and(|other| {
                if before {
                    other.joins(cut)
                } else {
                    cut.joins(other)
                }
            })
        };
        if !goes_on(index.checked_sub(1).map(|i| &line[i]), true)
            && cut.gain[0] > GONE
            && let Some(word) = through(cut.from)
        {
            let seconds = (word[1] - cut.from).min(cut.seconds);
            found.push(fault_of(RemixFaultKind::CutWord, cut.at, seconds));
        }
        let end = cut.from + cut.seconds;
        if !goes_on(line.get(index + 1), false)
            && cut.gain[1] > GONE
            && cut.echo == 0.0
            && let Some(word) = through(end)
        {
            let seconds = (end - word[0]).min(cut.seconds);
            found.push(fault_of(
                RemixFaultKind::CutWord,
                cut.end() - seconds,
                seconds,
            ));
        }
    }
    found
}

fn too_loud(bar: usize, recorded: &[f32], heard: &[f32]) -> Vec<RemixFault> {
    let wide = step_at(LOUD_SECONDS).max(1);
    let over = |levels: &[f32]| -> Vec<f32> {
        let power: Vec<f32> = levels
            .iter()
            .map(|level| 10_f32.powf(level / 10.0))
            .collect();
        (power
            .windows(wide)
            .map(|some| some.iter().sum::<f32>() / wide as f32))
        .map(db)
        .collect()
    };
    let loudest = over(recorded).into_iter().fold(f32::MIN, f32::max);
    let heard = over(heard);
    let mut places: Vec<(usize, usize)> = Vec::new();
    for (from, to) in stretches(heard.len(), |at| heard[at] > loudest + LOUD_DB) {
        // Two beats of one loud place are not two faults.
        match places.last_mut() {
            Some(last) if from < last.1 + bar * 2 => last.1 = to,
            _ => places.push((from, to)),
        }
    }
    (places.into_iter())
        .map(|(from, to)| {
            let seconds = (to - from + wide) as f64 * STEP;
            fault_of(RemixFaultKind::TooLoud, from as f64 * STEP, seconds)
        })
        .collect()
}

fn fault_of(kind: RemixFaultKind, at: f64, seconds: f64) -> RemixFault {
    let round = |time: f64| (time * 100.0).round() / 100.0;
    RemixFault {
        kind,
        at: round(at),
        seconds: round(seconds),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remix::remixed_parts;
    use cecil_audio_plan::remix_song::{SaidPiece, lay};
    use serde_json::{Value, json};

    const RATE: u32 = 8000;

    /// Eight bars of 2 s: a steady tone in every part, and singing that is one held note a beat
    /// long and then one beat of nothing. The song itself stops for half a second in bar 7.
    fn song(singing: f64) -> [StereoAudio; 4] {
        [110.0, 60.0, 330.0, 220.0].map(|hz| {
            let sound: Vec<f32> = (0..RATE * 16)
                .map(|at| {
                    let time = f64::from(at) / f64::from(RATE);
                    let rests = hz == 330.0 && time % 1.0 >= 0.5;
                    let stops = (12.5..13.0).contains(&time);
                    let level = if rests || stops { 0.0 } else { 0.1 };
                    let level = if hz == 330.0 { level * singing } else { level };
                    ((time * hz * std::f64::consts::TAU).sin() * level) as f32
                })
                .collect();
            StereoAudio::new(sound.clone(), sound, RATE, RATE, 2)
        })
    }

    fn found(pieces: Value, words: &[[f64; 2]]) -> (Vec<(RemixFaultKind, f64)>, Sung) {
        found_in(&song(1.0), pieces, words)
    }

    fn found_in(
        song: &[StereoAudio; 4],
        pieces: Value,
        words: &[[f64; 2]],
    ) -> (Vec<(RemixFaultKind, f64)>, Sung) {
        let mut remix = SongRemix {
            song_seconds: 16.0,
            beat: 0.5,
            ..SongRemix::default()
        };
        let pieces: Vec<SaidPiece> = serde_json::from_value(pieces).unwrap();
        lay(&mut remix, &pieces).unwrap();
        let made = remixed_parts(&remix, song.each_ref(), None).unwrap();
        let (faults, sung) = faults(&remix, song.each_ref(), &made, words);
        (faults.iter().map(|f| (f.kind, f.at)).collect(), sung)
    }

    #[test]
    fn a_hole_a_cut_word_and_a_loud_place_are_named_with_their_second() {
        use RemixFaultKind::{CutWord, Hole, TooLoud};
        // As recorded there is nothing wrong, and the stop of the song is its own.
        let (faults, sung) = found(json!([{ "from": 1, "bars": 8, "why": "The song" }]), &[]);
        assert_eq!(faults, []);
        assert!(
            (sung.seconds - 14.0).abs() < 0.5 && sung.again == 0.0,
            "{sung:?}"
        );

        let whole = json!({ "from": 1, "bars": 4, "why": "The song" });
        let stop = json!({ "at": "2:9", "steps": 4, "off": true, "why": "A stop" });
        let (faults, _) = found(json!([whole, stop]), &[]);
        assert!(
            matches!(faults[..], [(Hole, at)] if (at - 3.0).abs() < 0.05),
            "{faults:?}"
        );

        // Step 3 of a beat is in the middle of the held note.
        let cut = json!([whole, { "at": "2:3", "steps": 14, "off": true, "parts": "vocals", "why": "Rest" }]);
        let (faults, _) = found(cut.clone(), &[]);
        assert!(
            matches!(faults[..], [(CutWord, at)] if (at - 2.0).abs() < 0.05),
            "{faults:?}"
        );
        // What the splitter left over in the singing of a song without a singer is no word.
        assert_eq!(
            found_in(&song(0.003), cut.clone(), &[]),
            (Vec::new(), Sung::default())
        );
        // Where the words are known, a word that ends there is whole.
        assert_eq!(found(cut, &[[2.0, 2.27], [2.28, 2.5]]).0, []);

        let loud = json!([whole, { "from": 1, "at": 3, "bars": 1, "gain": 2.0, "why": "Loud" }]);
        let (faults, sung) = found(loud, &[]);
        assert!(
            matches!(faults[..], [(TooLoud, at)] if (at - 4.0).abs() < 0.45),
            "{faults:?}"
        );
        assert!(sung.again > 1.0, "{sung:?}");
    }
}
