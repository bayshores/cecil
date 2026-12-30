//! What the answer of `remix_song` says about a remix that nobody has heard yet: its shape in numbers,
//! what comes back unchanged and where everything changes at once.

use std::fmt::Write;

use cecil_audio::remix_shape::Shape;
use cecil_audio_plan::remix_again::{hard_changes, heard_again, worked};
use cecil_schema::SongRemix;

/// The shape of the remix in numbers. Every one is a fact to work with, not a fault to fix.
pub fn shape(shape: &Shape) -> String {
    /// More bars than this are told as one number for every two.
    const EACH: usize = 48;
    /// A lead that ends this much louder or brighter than it begins rises, in dB.
    const RISES: f32 = 3.0;
    let Some(loudest) = shape.bars.iter().map(|bar| bar.all).reduce(f32::max) else {
        return String::new();
    };
    let list = |some: &[f32]| {
        let said: Vec<String> = some
            .iter()
            .map(|db| (db.round() as i64).to_string())
            .collect();
        said.join(" ")
    };
    let every = if shape.bars.len() > EACH { 2 } else { 1 };
    let bars: Vec<f32> = (shape.bars.chunks(every))
        .map(|some| {
            some.iter()
                .map(|bar| bar.all - loudest)
                .fold(f32::MIN, f32::max)
        })
        .collect();
    let mut told = format!(
        "\nloudness (dB, 0 is the loudest) of {}: {}",
        if every == 1 {
            "each bar"
        } else {
            "every 2 bars"
        },
        list(&bars)
    );
    for jump in &shape.jumps {
        let lead = shape.lead(*jump);
        let (Some(first), Some(last)) = (lead.first(), lead.last()) else {
            continue;
        };
        let all: Vec<f32> = lead.iter().map(|bar| bar.all - loudest).collect();
        let bright: Vec<f32> = lead.iter().map(|bar| bar.bright - first.bright).collect();
        let rises = last.all - first.all >= RISES || last.bright - first.bright >= RISES;
        let _ = write!(
            told,
            "\nit jumps at bar {}; the bars before it: loudness {}, brightness {}: {}",
            jump + 1,
            list(&all),
            list(&bright),
            if rises {
                "it rises into it"
            } else {
                "nothing rises into it"
            }
        );
    }
    if let Some(from) = shape.falls_from {
        let _ = write!(
            told,
            "\nthe ending falls: from bar {} the last {} bars are far quieter than what came before. After a \
             loud part that sounds like the song broke off. To end it loud: a last hit that rings (echo), or \
             the parts leaving one by one",
            from + 1,
            shape.bars.len() - from
        );
    }
    told
}

/// With fewer than one bar in this many cut inside, it is a row of whole stretches.
const FEW: usize = 5;

/// What a listener has heard before, and where nothing leads from one stretch into the next.
pub fn again(remix: &SongRemix) -> String {
    let worked = worked(remix);
    let mut told = format!(
        "\nof {} bars, {} are the recording as it is{}, {} have a cut inside",
        worked.bars,
        worked.as_recorded.len(),
        match ranges(&worked.as_recorded).as_str() {
            "" => String::new(),
            bars => format!(" ({bars})"),
        },
        worked.cut_inside
    );
    if worked.cut_inside * FEW < worked.bars {
        told.push_str(
            ". That is a shorter version of the song more than a remix: give the bass and the drums cuts of \
             their own on top (hits; library guide mixing tells how)",
        );
    }
    for again in heard_again(remix) {
        let parts: Vec<&str> = again.parts.iter().map(|part| part.name()).collect();
        let _ = write!(
            told,
            "\nheard before: bars {} to {} play the {} of bars {} to {} again, unchanged",
            again.at + 1,
            again.at + again.bars,
            parts.join("+"),
            again.first + 1,
            again.first + again.bars
        );
    }
    let hard: Vec<String> = (hard_changes(remix).iter())
        .map(|bar| (bar + 1).to_string())
        .collect();
    if !hard.is_empty() {
        let _ = write!(
            told,
            "\nevery part changes at once at bar {}: nothing leads over the line there",
            hard.join(", ")
        );
    }
    told
}

/// Bars from 0 as a person counts them: "3 to 8, 12".
fn ranges(bars: &[usize]) -> String {
    let runs = bars.chunk_by(|a, b| a + 1 == *b);
    let said: Vec<String> = runs
        .map(|run| match run {
            [one] => (one + 1).to_string(),
            _ => format!("{} to {}", run[0] + 1, run[run.len() - 1] + 1),
        })
        .collect();
    said.join(", ")
}
