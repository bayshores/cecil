//! `remix_song`: pieces of a song, its four parts apart, laid in a new order on the song's own bars.
//!
//! An agent says where a piece comes from and where it goes in bars and steps (16 to a bar). Here
//! that becomes seconds, and the pieces that lie over each other become one line of cuts for every
//! part ([`cuts_of`]), which is what is heard and what the app draws.

use cecil_schema::{FilterKeeps, RemixFilter, RemixHit, RemixPiece, SongPart, SongRemix};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::AudioPlanError;
use crate::beats::BeatAnalysis;
use crate::common::round3;

const STEPS: f64 = 16.0;
const MOST_PIECES: usize = 400;
const MOST_HITS: usize = 64;
const LONGEST: f64 = 600.0;
const LOUDEST: f64 = 4.0;
const LONGEST_WHY: usize = 160;
/// Two times nearer than this are one: cuts are kept in milliseconds.
const TOUCH: f64 = 0.002;
/// How far a whole tempo may be from the measured one by the end of the song, in seconds.
const WHOLE_TEMPO: f64 = 0.012;
/// Beats closer together than this (over 150 a minute) are mostly half beats of a slower song. Its
/// bars are then twice as long, which also fits a song that is really that fast.
const HALF_BEAT: f64 = 0.4;
/// How far from the start of a bar an onset counts for it, in seconds.
const NEAR_BAR: f64 = 0.09;
/// How far a beat may lie from an even grid, on average, before cuts sound off.
const UNSTEADY: f64 = 0.035;

fn refuse(why: impl std::fmt::Display) -> AudioPlanError {
    AudioPlanError::Plan(format!("remix_song: {why}"))
}

/// The even bars of a song.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SongBars {
    /// The second where bar 1 begins.
    pub first: f64,
    pub beat: f64,
}

/// The even bars that fit the beats of a song best. An error says that it has no steady beat.
pub fn even_bars(analysis: &BeatAnalysis) -> Result<SongBars, AudioPlanError> {
    let unsteady = || {
        refuse(
            "this song has no steady beat, so its pieces would not fit together. Ask the person with notes {action:\"ask\"}: \"Pick another song\" or \"Leave it as it is\"",
        )
    };
    let grid = crate::beats::bar_grid(analysis, &[]).ok_or_else(unsteady)?;
    let beats = &analysis.beats;
    // Each beat's number on the grid, so a beat that was missed does not bend it.
    let start = beats[0];
    let mut beat = grid.beat;
    let mut first = start;
    for _ in 0..3 {
        let numbered: Vec<(f64, f64)> = (beats.iter())
            .map(|time| (((time - first) / beat).round(), *time))
            .collect();
        let count = numbered.len() as f64;
        let mean_n = numbered.iter().map(|p| p.0).sum::<f64>() / count;
        let mean_t = numbered.iter().map(|p| p.1).sum::<f64>() / count;
        let spread: f64 = numbered.iter().map(|p| (p.0 - mean_n).powi(2)).sum();
        if spread < 1.0 {
            return Err(unsteady());
        }
        let along: f64 = (numbered.iter())
            .map(|p| (p.0 - mean_n) * (p.1 - mean_t))
            .sum();
        beat = along / spread;
        // Songs are made at whole tempos. One that stays with the beats to the end is the song's.
        let whole = 60.0 / (60.0 / beat).round();
        let last = numbered[numbered.len() - 1].0;
        if (whole - beat).abs() * last < WHOLE_TEMPO {
            beat = whole;
        }
        first = mean_t - beat * mean_n;
    }
    let off = |time: &f64| {
        let place = (time - first) / beat;
        ((place - place.round()) * beat).abs()
    };
    let average = beats.iter().map(off).sum::<f64>() / beats.len() as f64;
    if !(0.2..=2.0).contains(&beat) || average > UNSTEADY {
        return Err(unsteady());
    }
    let to_downbeat = ((grid.downbeat - first) / beat).round();
    let mut start = first + to_downbeat * beat;
    if beat < HALF_BEAT {
        let short_bar = beat * 4.0;
        beat *= 2.0;
        let begins = |start: f64| -> f64 {
            let near = |time: f64| {
                let bars = (time - start) / (beat * 4.0);
                ((bars - bars.round()) * beat * 4.0).abs() < NEAR_BAR
            };
            (analysis.onsets.iter())
                .filter(|onset| near(onset.time))
                .map(|onset| onset.weight.unwrap_or(0.0))
                .sum()
        };
        if begins(start + short_bar) > begins(start) {
            start += short_bar;
        }
    }
    while start - beat * 4.0 > -0.02 {
        start -= beat * 4.0;
    }
    while start < -0.02 {
        start += beat * 4.0;
    }
    Ok(SongBars {
        first: start.max(0.0),
        beat,
    })
}

/// A filter as the agent says it: `{above: [30, 900]}` or `{below: [300, 16000]}`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaidFilter {
    #[serde(default)]
    pub above: Option<Value>,
    #[serde(default)]
    pub below: Option<Value>,
}

/// A piece as the agent says it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaidPiece {
    #[serde(default)]
    pub parts: Option<Value>,
    #[serde(default)]
    pub from: Option<Value>,
    #[serde(default)]
    pub at: Option<Value>,
    #[serde(default)]
    pub bars: Option<f64>,
    #[serde(default)]
    pub steps: Option<f64>,
    #[serde(default)]
    pub hits: Vec<Vec<f64>>,
    #[serde(default)]
    pub gain: Option<Value>,
    #[serde(default)]
    pub reverse: bool,
    #[serde(default)]
    pub speed: Option<f64>,
    #[serde(default)]
    pub echo: Option<f64>,
    #[serde(default)]
    pub clean: bool,
    #[serde(default)]
    pub filter: Option<SaidFilter>,
    #[serde(default)]
    pub off: bool,
    #[serde(default)]
    pub why: Option<String>,
}

/// A place in bars: `9`, `9.5` or `"9:13"` (bar 9, step 13 of 16), counted from 0 inside.
fn place(field: &str, said: &Value) -> Result<f64, AudioPlanError> {
    let wrong = || {
        refuse(format!(
            "{field} is a bar such as 9, or \"9:13\" for its step 13 of 16"
        ))
    };
    if let Some(bar) = said.as_f64() {
        return (bar.is_finite() && bar >= 1.0)
            .then_some(bar - 1.0)
            .ok_or_else(wrong);
    }
    let text = said.as_str().ok_or_else(wrong)?.trim();
    let text = text.strip_prefix("bar").unwrap_or(text).trim();
    let (bar, step) = text.split_once(':').unwrap_or((text, "1"));
    let bar: f64 = bar.trim().parse().map_err(|_| wrong())?;
    let step: f64 = step.trim().parse().map_err(|_| wrong())?;
    let good = bar >= 1.0 && (1.0..STEPS + 1.0).contains(&step);
    good.then_some(bar - 1.0 + (step - 1.0) / STEPS)
        .ok_or_else(wrong)
}

fn parts_of(said: Option<&Value>) -> Result<Vec<SongPart>, AudioPlanError> {
    let names: Vec<String> = match said {
        None => return Ok(SongPart::ALL.to_vec()),
        Some(Value::String(names)) => names
            .split([' ', ','])
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect(),
        Some(Value::Array(names)) => (names.iter())
            .map(|name| name.as_str().unwrap_or_default().to_string())
            .collect(),
        Some(_) => Vec::new(),
    };
    if names == ["all"] {
        return Ok(SongPart::ALL.to_vec());
    }
    let mut parts = Vec::new();
    for name in &names {
        let part = SongPart::ALL.into_iter().find(|part| part.name() == name);
        let part = part.ok_or_else(|| refuse("parts are drums, bass, vocals and other, or all"))?;
        if !parts.contains(&part) {
            parts.push(part);
        }
    }
    (!parts.is_empty())
        .then_some(parts)
        .ok_or_else(|| refuse("parts are drums, bass, vocals and other, or all"))
}

fn gain_of(said: Option<&Value>) -> Result<[f64; 2], AudioPlanError> {
    let good = |gain: f64| (0.0..=LOUDEST).contains(&gain);
    let gain = match said {
        None => Some([1.0; 2]),
        Some(Value::Array(ends)) => match ends.as_slice() {
            [a, b] => a.as_f64().zip(b.as_f64()).map(|(a, b)| [a, b]),
            _ => None,
        },
        Some(one) => one.as_f64().map(|gain| [gain; 2]),
    };
    gain.filter(|gain| gain.iter().all(|g| good(*g)))
        .ok_or_else(|| {
            refuse(format!(
                "gain is 0 to {LOUDEST} (1 is as recorded), or [start, end]"
            ))
        })
}

/// Lays `said` on top of the pieces of `remix`, in order. The new pieces' ids are the answer.
pub fn lay(remix: &mut SongRemix, said: &[SaidPiece]) -> Result<Vec<String>, AudioPlanError> {
    let (bar, step) = (remix.bar(), remix.bar() / STEPS);
    let mut pieces = remix.pieces.clone();
    let mut next = (pieces.iter())
        .filter_map(|piece| piece.id.strip_prefix('p')?.parse::<usize>().ok())
        .fold(remix.laid, usize::max);
    let mut made = Vec::new();
    for (index, one) in said.iter().enumerate() {
        let told = |why: AudioPlanError| match why {
            AudioPlanError::Plan(why) => {
                let why = why.trim_start_matches("remix_song: ");
                refuse(format!("pieces[{index}]: {why}"))
            }
            other => other,
        };
        let end = pieces.iter().map(|p| p.at + p.seconds).fold(0.0, f64::max);
        let piece = read(remix, one, end, (bar, step)).map_err(told)?;
        next += 1;
        made.push(format!("p{next}"));
        pieces.push(RemixPiece {
            id: format!("p{next}"),
            ..piece
        });
    }
    pieces = heard(pieces);
    if pieces.len() > MOST_PIECES {
        return Err(refuse(format!("a remix has up to {MOST_PIECES} pieces")));
    }
    remix.pieces = pieces;
    remix.laid = next;
    Ok(made)
}

fn read(
    remix: &SongRemix,
    said: &SaidPiece,
    end: f64,
    (bar, step): (f64, f64),
) -> Result<RemixPiece, AudioPlanError> {
    let seconds = match (said.bars, said.steps) {
        (Some(bars), None) => bars * bar,
        (None, Some(steps)) => steps * step,
        _ => return Err(refuse("say how long it is: bars or steps, one of them")),
    };
    let at = said.at.as_ref().map(|at| place("at", at)).transpose()?;
    let at = at.map_or(end, |at| at * bar);
    if seconds < step * 0.24 || at + seconds > LONGEST {
        return Err(refuse(
            "a piece is a quarter of a step or longer, inside ten minutes",
        ));
    }
    let speed = said.speed.unwrap_or(1.0);
    if !(0.25..=4.0).contains(&speed) {
        return Err(refuse("speed is 0.25 to 4"));
    }
    let echo = said.echo.unwrap_or(0.0);
    if !(0.0..=1.0).contains(&echo) {
        return Err(refuse("echo is 0 to 1"));
    }
    let from = match (&said.from, said.off) {
        (None, true) => None,
        (Some(from), false) => Some(remix.first_bar + place("from", from)? * bar),
        _ => {
            return Err(refuse(
                "say from (a bar of the song), or off:true for silence",
            ));
        }
    };
    if said.hits.len() > MOST_HITS {
        return Err(refuse(format!("a piece has up to {MOST_HITS} hits")));
    }
    let mut hits = (said.hits.iter())
        .map(|hit| {
            let (at, from, steps, gain) = match hit.as_slice() {
                [at, from, steps] => (*at, *from, *steps, 1.0),
                [at, from, steps, gain] => (*at, *from, *steps, *gain),
                _ => return None,
            };
            let good = at >= 1.0 && from >= 1.0 && steps > 0.0 && (0.0..=LOUDEST).contains(&gain);
            let at = (at - 1.0) * step;
            (good && at < seconds - TOUCH).then(|| RemixHit {
                at: round3(at),
                from: round3((from - 1.0) * step),
                seconds: round3((steps * step).min(seconds - at)),
                gain,
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| {
            refuse("hits are [step it plays at, step of the piece it takes, steps long, gain?], from 1, inside the piece")
        })?;
    hits.sort_by(|a, b| a.at.total_cmp(&b.at));
    if let Some(from) = from {
        let reach = (hits.iter().map(|hit| hit.from + hit.seconds)).fold(0.0, f64::max);
        let reach = if hits.is_empty() {
            seconds * speed
        } else {
            reach
        };
        if from + reach > remix.song_seconds + 0.05 {
            return Err(refuse(format!(
                "it reads past the end of the song, which has {} bars",
                ((remix.song_seconds - remix.first_bar) / bar).floor()
            )));
        }
    }
    let why = said.why.as_deref().unwrap_or_default().trim();
    if why.is_empty() || why.chars().count() > LONGEST_WHY {
        return Err(refuse(format!(
            "why is needed, up to {LONGEST_WHY} characters: the person reads it in the app"
        )));
    }
    Ok(RemixPiece {
        id: String::new(),
        parts: parts_of(said.parts.as_ref())?,
        from: from.map(round3),
        at: round3(at),
        seconds: round3(seconds),
        hits,
        gain: gain_of(said.gain.as_ref())?,
        reverse: said.reverse,
        speed,
        echo,
        clean: said.clean,
        filter: said.filter.as_ref().map(filter_of).transpose()?,
        why: why.to_string(),
    })
}

fn filter_of(said: &SaidFilter) -> Result<RemixFilter, AudioPlanError> {
    let (keeps, hz) = match (&said.above, &said.below) {
        (Some(hz), None) => (FilterKeeps::Above, hz),
        (None, Some(hz)) => (FilterKeeps::Below, hz),
        _ => return Err(refuse("filter is {above: Hz} or {below: Hz}, one of them")),
    };
    let ends = match hz {
        Value::Number(_) => [hz.as_f64(), hz.as_f64()],
        _ => [hz[0].as_f64(), hz[1].as_f64()],
    };
    match ends {
        [Some(from), Some(to)] if [from, to].iter().all(|hz| (20.0..=20_000.0).contains(hz)) => {
            Ok(RemixFilter {
                keeps,
                hz: [from, to],
            })
        }
        _ => Err(refuse(
            "filter takes a frequency from 20 to 20000 Hz, or [start, end] for a sweep",
        )),
    }
}

/// `pieces` without the ones that nothing is left of.
fn heard(pieces: Vec<RemixPiece>) -> Vec<RemixPiece> {
    let covered = |index: usize, part: SongPart| {
        let piece = &pieces[index];
        // Drum cuts let the hats under them through, so what lies under those is still heard.
        pieces[index + 1..].iter().any(|later| {
            later.parts.contains(&part)
                && later.at <= piece.at + TOUCH
                && later.at + later.seconds >= piece.at + piece.seconds - TOUCH
                && (later.hits.is_empty() || part != SongPart::Drums)
        })
    };
    let kept: Vec<bool> = (0..pieces.len())
        .map(|i| (pieces[i].parts.iter()).any(|part| !covered(i, *part)))
        .collect();
    (pieces.into_iter().zip(kept))
        .filter_map(|(piece, kept)| kept.then_some(piece))
        .collect()
}

/// A stretch of one part of the recording at its place in the remix.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cut {
    /// Which piece it belongs to, by its place in the list.
    pub piece: usize,
    pub at: f64,
    pub seconds: f64,
    pub from: f64,
    pub gain: [f64; 2],
    pub speed: f64,
    pub reverse: bool,
    pub echo: f64,
    /// Of the singing: without what leaked into it.
    pub clean: bool,
    pub filter: Option<RemixFilter>,
    /// Only the hats and cymbals of the drums, under a drum cut.
    pub tops: bool,
}

impl Cut {
    pub fn end(&self) -> f64 {
        self.at + self.seconds
    }

    /// The rest of it between `from` and `to` of the remix.
    fn between(&self, from: f64, to: f64) -> Option<Self> {
        let (a, z) = (self.at.max(from), self.end().min(to));
        if z - a < TOUCH {
            return None;
        }
        let level = |time: f64| {
            let along = (time - self.at) / self.seconds.max(1e-9);
            self.gain[0] + (self.gain[1] - self.gain[0]) * along
        };
        let skipped = if self.reverse {
            self.end() - z
        } else {
            a - self.at
        };
        Some(Self {
            at: a,
            seconds: z - a,
            from: self.from + skipped * self.speed,
            gain: [level(a), level(z)],
            filter: self.filter.map(|filter| {
                let along = |time: f64| (time - self.at) / self.seconds.max(1e-9);
                filter.between(along(a), along(z))
            }),
            ..*self
        })
    }

    /// `next` goes on where this one stops, in the recording too.
    fn goes_on_in(&self, next: &Self) -> bool {
        let plain =
            |cut: &Self| !cut.reverse && cut.speed == 1.0 && !cut.tops && cut.filter.is_none();
        plain(self)
            && plain(next)
            && (self.end() - next.at).abs() < TOUCH
            && self.clean == next.clean
            && (self.from + self.seconds - next.from).abs() < TOUCH
    }

    /// Nothing changes where `next` takes over, so no edge is heard or drawn.
    pub fn joins(&self, next: &Self) -> bool {
        self.goes_on_in(next) && (self.gain[1] - next.gain[0]).abs() < 0.01
    }
}

/// What is heard of `part`, in the order of time. Cuts of drums let the hats of what they replace
/// through, and lie beside those in the list.
pub fn cuts_of(remix: &SongRemix, part: SongPart) -> Vec<Cut> {
    let mut line: Vec<Cut> = Vec::new();
    for (index, piece) in remix.pieces.iter().enumerate() {
        if !piece.parts.contains(&part) {
            continue;
        }
        let (from, to) = (piece.at, piece.at + piece.seconds);
        let under: Vec<Cut> = line
            .iter()
            .filter_map(|cut| cut.between(from, to))
            .collect();
        line = (line.iter())
            .flat_map(|cut| [cut.between(0.0, from), cut.between(to, f64::MAX)])
            .flatten()
            .collect();
        let Some(source) = piece.from else { continue };
        if piece.hits.is_empty() {
            line.push(Cut {
                piece: index,
                at: from,
                seconds: piece.seconds,
                from: source,
                gain: piece.gain,
                speed: piece.speed,
                reverse: piece.reverse,
                echo: piece.echo,
                clean: piece.clean && part == SongPart::Vocals,
                filter: piece.filter,
                tops: false,
            });
            continue;
        }
        if part == SongPart::Drums {
            let tops = under.into_iter().filter(|cut| !cut.tops && !cut.reverse);
            line.extend(tops.map(|cut| Cut {
                tops: true,
                piece: index,
                echo: 0.0,
                ..cut
            }));
        }
        for (i, hit) in piece.hits.iter().enumerate() {
            let next = piece.hits.get(i + 1).map_or(piece.seconds, |next| next.at);
            // A bass note rings until the next one: a hole after every note sounds broken.
            let seconds = match part {
                SongPart::Bass => next - hit.at,
                _ => hit.seconds.min(next - hit.at),
            };
            let along = |at: f64| {
                let along = at / piece.seconds.max(1e-9);
                (piece.gain[0] + (piece.gain[1] - piece.gain[0]) * along) * hit.gain
            };
            if seconds > TOUCH {
                line.push(Cut {
                    piece: index,
                    at: from + hit.at,
                    seconds,
                    from: source + hit.from,
                    gain: [along(hit.at), along(hit.at + seconds)],
                    speed: piece.speed,
                    reverse: piece.reverse,
                    echo: piece.echo,
                    clean: piece.clean && part == SongPart::Vocals,
                    filter: piece.filter.map(|filter| {
                        let share = |at: f64| at / piece.seconds.max(1e-9);
                        filter.between(share(hit.at), share(hit.at + seconds))
                    }),
                    tops: false,
                });
            }
        }
    }
    line.sort_by(|a, b| a.at.total_cmp(&b.at).then(a.tops.cmp(&b.tops)));
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A song of 40 bars of two seconds; bar 1 begins at 0.5 s.
    fn song() -> SongRemix {
        SongRemix {
            song: "/api/media/song.mp3".into(),
            song_seconds: 80.5,
            first_bar: 0.5,
            beat: 0.5,
            ..SongRemix::default()
        }
    }

    fn laid(remix: &mut SongRemix, pieces: Value) -> Result<Vec<String>, String> {
        let said: Vec<SaidPiece> = serde_json::from_value(pieces).map_err(|e| e.to_string())?;
        lay(remix, &said).map_err(|e| e.to_string())
    }

    #[test]
    fn a_piece_goes_from_a_bar_of_the_song_to_a_bar_of_the_remix() {
        let mut remix = song();
        let made = laid(
            &mut remix,
            json!([
                { "from": 17, "bars": 4, "why": "The hook first" },
                { "from": "9:5", "steps": 8, "parts": "drums bass", "why": "Two beats of the verse" },
                { "at": 2, "bars": 1, "parts": ["vocals"], "off": true, "why": "Let the beat breathe" }
            ]),
        )
        .unwrap();
        assert_eq!(made, ["p1", "p2", "p3"]);
        let drums = cuts_of(&remix, SongPart::Drums);
        assert_eq!(
            (drums[0].from, drums[0].at, drums[0].seconds),
            (32.5, 0.0, 8.0)
        );
        // Without `at` a piece follows the last one.
        assert_eq!(
            (drums[1].from, drums[1].at, drums[1].seconds),
            (17.0, 8.0, 1.0)
        );
        let vocals = cuts_of(&remix, SongPart::Vocals);
        let heard: Vec<_> = vocals.iter().map(|c| (c.from, c.at, c.seconds)).collect();
        assert_eq!(heard, [(32.5, 0.0, 2.0), (36.5, 4.0, 4.0)]);
        assert_eq!(remix.seconds(), 9.0);
    }

    #[test]
    fn a_later_piece_takes_the_place_of_an_earlier_one() {
        let mut remix = song();
        let whole = json!([{ "from": 1, "at": 1, "bars": 8, "why": "The start" }]);
        laid(&mut remix, whole.clone()).unwrap();
        laid(
            &mut remix,
            json!([{ "from": 5, "at": 5, "bars": 2, "why": "The same" }]),
        )
        .unwrap();
        let bass = cuts_of(&remix, SongPart::Bass);
        assert_eq!(bass.len(), 3);
        assert!(bass.windows(2).all(|pair| pair[0].joins(&pair[1])));
        // What is covered whole is gone from the list.
        laid(&mut remix, whole.clone()).unwrap();
        assert_eq!(remix.pieces.len(), 1);
        // The id of a piece that was taken out is not used again.
        remix.pieces.clear();
        laid(&mut remix, whole).unwrap();
        assert_eq!(remix.pieces[0].id, "p4");
    }

    #[test]
    fn chopped_bass_rings_on_and_hats_run_under_chopped_drums() {
        let mut remix = song();
        laid(
            &mut remix,
            json!([
                { "from": 1, "bars": 2, "why": "The beat" },
                { "from": 1, "at": 2, "bars": 1, "parts": "drums bass",
                  "hits": [[1, 1, 2], [5, 9, 1, 0.5], [9, 1, 2]], "why": "A stumble" }
            ]),
        )
        .unwrap();
        let bass = cuts_of(&remix, SongPart::Bass);
        assert!((bass.windows(2)).all(|pair| (pair[0].end() - pair[1].at).abs() < 1e-9));
        assert_eq!(bass.last().unwrap().end(), 4.0);
        let drums = cuts_of(&remix, SongPart::Drums);
        let tops: Vec<_> = drums.iter().filter(|cut| cut.tops).collect();
        assert_eq!((tops.len(), tops[0].at, tops[0].seconds), (1, 2.0, 2.0));
        assert_eq!(drums.iter().filter(|cut| !cut.tops).count(), 4);
        assert_eq!(
            drums.iter().find(|cut| cut.at == 2.5).unwrap().gain,
            [0.5; 2]
        );
    }

    #[test]
    fn what_cannot_be_laid_is_told_and_changes_nothing() {
        let mut remix = song();
        for (piece, says) in [
            (json!({ "from": 1, "why": "x" }), "how long"),
            (json!({ "from": 39, "bars": 4, "why": "x" }), "40 bars"),
            (json!({ "bars": 4, "why": "x" }), "off:true"),
            (json!({ "from": 1, "bars": 1 }), "why is needed"),
            (json!({ "from": "1:17", "bars": 1, "why": "x" }), "step 13"),
            (
                json!({ "from": 1, "bars": 1, "parts": "piano", "why": "x" }),
                "parts are",
            ),
            (
                json!({ "from": 1, "bars": 1, "hits": [[17, 1, 1]], "why": "x" }),
                "hits are",
            ),
        ] {
            let told = laid(&mut remix, json!([piece])).unwrap_err();
            assert!(told.contains(says) && told.contains("pieces[0]"), "{told}");
        }
        assert!(remix.pieces.is_empty());
    }

    #[test]
    fn bars_are_even_and_a_song_without_a_steady_beat_is_told() {
        let analysis = |beats: Vec<f64>| BeatAnalysis {
            version: 1,
            duration: 60.0,
            bpm: Some(125.0),
            alt: None,
            period: Some(0.48),
            beats,
            onsets: Vec::new(),
            confidence: 0.9,
            bar_votes: None,
            note: None,
        };
        // Each beat is measured up to 8 ms wrong, and one is missing.
        let beats = (0..100)
            .filter(|i| *i != 40)
            .map(|i| 0.075 + i as f64 * 0.48 + if i % 2 == 0 { 0.008 } else { -0.008 });
        let bars = even_bars(&analysis(beats.collect())).unwrap();
        assert!(
            (bars.beat - 0.48).abs() < 1e-9 && bars.first < 1.92,
            "{bars:?}"
        );
        // Counted twice as fast as people count it: a bar is as long as they hear it, and begins
        // where the song is struck hardest.
        let mut fast = analysis((0..160).map(|i| 0.1 + i as f64 * 0.355).collect());
        (fast.period, fast.bpm) = (Some(0.355), Some(169.0));
        fast.onsets = (0..160)
            .map(|i| crate::beats::Onset {
                time: 0.1 + i as f64 * 0.355,
                strength: 1.0,
                low: 0.5,
                band: None,
                weight: Some(if i % 8 == 4 { 0.9 } else { 0.4 }),
            })
            .collect();
        let bars = even_bars(&fast).unwrap();
        assert!((bars.beat - 0.71).abs() < 1e-3, "{bars:?}");
        assert!((bars.first - 1.52).abs() < 0.01, "{bars:?}");
        let loose = (0..100).map(|i| i as f64 * 0.48 + (i as f64 * 1.7).sin() * 0.12);
        let told = even_bars(&analysis(loose.collect()))
            .unwrap_err()
            .to_string();
        assert!(told.contains("no steady beat"), "{told}");
    }
}
