//! What a listener notices about the order of a remix without knowing why: a stretch that comes
//! back just as it was, and a place where every part changes at once. Told to the agent as facts:
//! a hook that comes back can be the whole point.

use std::collections::BTreeMap;

use cecil_schema::{SongPart, SongRemix};

use crate::remix_song::{Cut, cuts_of};

/// Shorter than this many bars, what comes back is a beat and no stretch.
const LEAST_BARS: usize = 4;
/// Two places of the recording this near (seconds) sound the same.
const SAME: f64 = 0.02;

/// Parts that play a stretch again without any change. Bars count from 0.
#[derive(Debug, Clone, PartialEq)]
pub struct Again {
    pub parts: Vec<SongPart>,
    pub at: usize,
    pub first: usize,
    pub bars: usize,
}

/// What a part plays in one bar: where each cut begins in the bar and in the recording, how long.
type Bar = Vec<[f64; 3]>;

/// The stretches that were heard before, in the order they come back.
pub fn heard_again(remix: &SongRemix) -> Vec<Again> {
    let mut found = BTreeMap::<(usize, usize, usize), Vec<SongPart>>::new();
    for part in SongPart::ALL {
        let bars = bars_of(remix, part);
        let mut at = 1;
        while at < bars.len() {
            let long = |first: usize| {
                let pairs = bars[first..].iter().zip(&bars[at..]);
                // What comes back starts after the first time is over.
                pairs
                    .take(at - first)
                    .take_while(|(a, b)| same(a, b))
                    .count()
            };
            let best = (0..at).map(|first| (long(first), first));
            let (bars, first) = best
                .reduce(|a, b| if b.0 > a.0 { b } else { a })
                .unwrap_or((0, 0));
            if bars >= LEAST_BARS {
                found.entry((at, first, bars)).or_default().push(part);
            }
            at += if bars >= LEAST_BARS { bars } else { 1 };
        }
    }
    (found.into_iter())
        .map(|((at, first, bars), parts)| Again {
            parts,
            at,
            first,
            bars,
        })
        .collect()
}

/// The bars (from 0) where all that plays changes at once: no part goes on over the line.
pub fn hard_changes(remix: &SongRemix) -> Vec<usize> {
    let lines = SongPart::ALL.map(|part| cuts_of(remix, part));
    let bars = (remix.seconds() / remix.bar()).round() as usize;
    (1..bars)
        .filter(|bar| {
            let at = *bar as f64 * remix.bar();
            let before = lines
                .iter()
                .filter(|line| over(line, at - SAME * 2.0).is_some());
            let after = lines
                .iter()
                .filter(|line| over(line, at + SAME * 2.0).is_some());
            let goes_on = lines.iter().any(|line| {
                let (a, b) = (over(line, at - SAME * 2.0), over(line, at + SAME * 2.0));
                a.zip(b).is_some_and(|(a, b)| {
                    (a.piece == b.piece && !a.tops) || a.joins(b) || a.echo > 0.0
                })
            });
            before.count() > 1 && after.count() > 1 && !goes_on
        })
        .collect()
}

/// How much of the remix is new: its bars (from 0) that are the recording and nothing else, and how
/// many have a cut inside them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Worked {
    pub bars: usize,
    pub as_recorded: Vec<usize>,
    pub cut_inside: usize,
}

pub fn worked(remix: &SongRemix) -> Worked {
    let parts = SongPart::ALL.map(|part| bars_of(remix, part));
    let count = parts[0].len();
    let whole = |bar: &Bar| match bar.as_slice() {
        [[start, from, long]] if *start < SAME && *long > remix.bar() - SAME => Some(*from),
        _ => None,
    };
    let as_recorded = |bar: usize| {
        let from = parts.each_ref().map(|part| whole(&part[bar]));
        from.iter()
            .all(|one| one.zip(from[0]).is_some_and(|(a, b)| (a - b).abs() < SAME))
    };
    // A part that is silent for the whole bar is not cut inside it.
    let cut = |bar: usize| {
        let mut some = parts.iter().map(|part| &part[bar]);
        some.any(|bar| !bar.is_empty() && whole(bar).is_none())
    };
    Worked {
        bars: count,
        as_recorded: (0..count).filter(|bar| as_recorded(*bar)).collect(),
        cut_inside: (0..count).filter(|bar| cut(*bar)).count(),
    }
}

fn over(line: &[Cut], at: f64) -> Option<&Cut> {
    line.iter().find(|cut| cut.at <= at && at < cut.end())
}

fn bars_of(remix: &SongRemix, part: SongPart) -> Vec<Bar> {
    let line = cuts_of(remix, part);
    let bar = remix.bar();
    let count = (remix.seconds() / bar).round() as usize;
    (0..count)
        .map(|index| {
            let (from, to) = (index as f64 * bar, (index + 1) as f64 * bar);
            let cuts = (line.iter().enumerate())
                .filter(|(_, cut)| cut.at < to - SAME && cut.end() > from + SAME)
                .map(|(place, cut)| {
                    let start = cut.at.max(from);
                    // A sound that was worked on is not the same again: its own number keeps it apart.
                    let changed = cut.reverse || cut.speed != 1.0 || cut.filter.is_some();
                    let own = if changed {
                        1e6 * (place + 1) as f64
                    } else {
                        0.0
                    };
                    [
                        start - from,
                        cut.from + (start - cut.at) * cut.speed + own,
                        cut.end().min(to) - start,
                    ]
                });
            // Two cuts that go on in one another are one.
            cuts.fold(Bar::new(), |mut bar, next| {
                match bar.last_mut() {
                    Some(last)
                        if (last[0] + last[2] - next[0]).abs() < SAME
                            && (last[1] + last[2] - next[1]).abs() < SAME =>
                    {
                        last[2] += next[2];
                    }
                    _ => bar.push(next),
                }
                bar
            })
        })
        .collect()
}

fn same(a: &Bar, b: &Bar) -> bool {
    let near = |(a, b): (&[f64; 3], &[f64; 3])| a.iter().zip(b).all(|(a, b)| (a - b).abs() < SAME);
    !a.is_empty() && a.len() == b.len() && a.iter().zip(b).all(near)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remix_song::{SaidPiece, lay};
    use serde_json::{Value, json};

    fn made(pieces: Value) -> SongRemix {
        let mut remix = SongRemix {
            song_seconds: 200.0,
            beat: 0.5,
            ..SongRemix::default()
        };
        let said: Vec<SaidPiece> = serde_json::from_value(pieces).unwrap();
        lay(&mut remix, &said).unwrap();
        remix
    }

    #[test]
    fn a_stretch_that_comes_back_unchanged_is_told_and_a_changed_one_is_not() {
        let remix = made(json!([
            { "from": 1, "bars": 8, "why": "First" },
            { "from": 20, "bars": 4, "why": "Between" },
            { "from": 1, "bars": 8, "parts": "drums bass", "why": "Again" },
            { "from": 1, "at": 13, "bars": 8, "parts": "vocals", "filter": { "below": 900 }, "why": "Dull" }
        ]));
        let again = Again {
            parts: vec![SongPart::Drums, SongPart::Bass],
            at: 12,
            first: 0,
            bars: 8,
        };
        assert_eq!(heard_again(&remix), [again]);
    }

    #[test]
    fn bars_that_are_only_the_recording_and_bars_with_a_cut_are_counted() {
        let remix = made(json!([
            { "from": 1, "bars": 2, "why": "First" },
            { "from": 3, "bars": 2, "why": "It goes on" },
            { "from": 20, "at": 2, "bars": 1, "parts": "vocals", "why": "Another voice" },
            { "from": 1, "at": "4:9", "steps": 8, "parts": "bass", "hits": [[1, 1, 2], [5, 1, 2]], "why": "A line" }
        ]));
        let found = Worked {
            bars: 4,
            as_recorded: vec![0, 2],
            cut_inside: 1,
        };
        assert_eq!(worked(&remix), found);
    }

    #[test]
    fn a_change_is_hard_only_when_no_part_goes_on() {
        let hard = json!([
            { "from": 1, "bars": 8, "why": "First" },
            { "from": 20, "bars": 8, "why": "All at once" }
        ]);
        assert_eq!(hard_changes(&made(hard)), [8]);
        let soft = json!([
            { "from": 1, "bars": 8, "why": "First" },
            { "from": 20, "bars": 8, "why": "The rest" },
            { "from": 9, "at": 9, "bars": 2, "parts": "vocals", "why": "The line goes on over it" }
        ]);
        assert!(hard_changes(&made(soft)).is_empty());
    }
}
