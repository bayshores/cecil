//! What each agent under the film says about its job, and where its speech bubble fits. Only its
//! own words, or what its call really does: nothing is made up. Time is counted in drawings, 12 a
//! second, as in `crew_walk`.

use std::collections::HashMap;

use cecil_agent::call_work::Tool;

use crate::state::CrewMember;

/// Drawings a finished change stays in view before the next words: 4 seconds.
const HOLDS: u64 = 48;
/// Drawings the new picture takes to wipe over the old one.
const WIPES: u64 = 11;
/// Most bubbles that are open at once.
const OPEN: usize = 4;
/// Room between two bubbles, and between a bubble and the end of the track.
const GAP: f32 = 8.0;
/// How near the end of its bubble the tail may stand.
const TAIL: f32 = 18.0;
/// The widest line of words.
const LINE: f32 = 176.0;
/// How wide a bubble with only its picture is.
pub(crate) const CLOSED: f32 = 72.0;
/// Where the words start, with and without a picture before them.
const AFTER_PICTURE: f32 = 82.0;
const SIDE: f32 = 16.0;

/// The words of one agent now. `lately`: its call runs, or ended a moment ago.
pub(crate) fn words(agent: &CrewMember, tool: Tool, lately: bool) -> String {
    if agent.cut_off {
        return "I had to stop before this was done".to_string();
    }
    let own = |text: &str| Some(text.trim().to_string()).filter(|text| !text.is_empty());
    let (first, second) = match lately {
        true => (&agent.why, &agent.next),
        false => (&agent.next, &agent.why),
    };
    // A helper's role is its job, a whole sentence; another agent's is only a title.
    let job = Some(agent.role.as_str()).filter(|role| role.trim().contains(' '));
    if agent.leads && !lately {
        // Why it made its last call is over by now.
        return own(&agent.next).unwrap_or_else(|| "Waiting for the others to finish".to_string());
    }
    own(first)
        .or_else(|| own(second))
        .or_else(|| job.and_then(own))
        .unwrap_or_else(|| {
            match tool {
                // Without a part it is about the whole video.
                Tool::Magnifier if agent.place.is_none() => "Looking over the video",
                Tool::Hammer if agent.place.is_none() => "Editing the video",
                Tool::Scissors => "Cutting the video",
                Tool::Brush => "Changing how this looks",
                Tool::Hammer => "Editing part of the video",
                Tool::Headphones => "Working on the sound",
                Tool::Magnifier => "Checking part of the video",
                Tool::Paper => "Reading the notes",
            }
            .to_string()
        })
}

/// An agent that may talk.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Speaker {
    pub id: String,
    /// It stands at its part. On the way there its bubble is closed.
    pub there: bool,
    /// Where its part starts and ends, in seconds.
    pub part: (f64, f64),
    /// What it says now, and what it said about its last call.
    pub words: String,
    pub did: String,
    pub busy: bool,
    /// The version its last edit made, and what is known about the pictures of that change.
    pub saved: Option<(u64, Pictures)>,
    /// That edit was made a moment ago, so it is news to somebody who just came to look.
    pub news: bool,
}

/// The pictures of a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pictures {
    Wanted,
    Here,
    /// The change cannot be seen in a picture.
    Never,
}

#[derive(Clone, Debug)]
struct Talk {
    words: String,
    part: (f64, f64),
    there: bool,
    opened: u64,
    /// When these words began.
    worded: u64,
    /// The change in the bubble, and when its pictures came.
    change: Option<(u64, u64)>,
    busy: bool,
    /// Its bubble was open with these words.
    heard: bool,
}

/// One drawing of what an agent says.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Said {
    pub id: String,
    pub words: String,
    /// How many words are out.
    pub out: usize,
    /// 0 and 1 while it pops open, then 2.
    pub size: u8,
    /// The change it shows, and how much of the new picture is in view (0 to 1).
    pub change: Option<(u64, f32)>,
    pub done: bool,
    /// The newest words come first when there is no room for all.
    pub since: u64,
}

/// What everybody says, by agent.
#[derive(Clone, Debug, Default)]
pub(crate) struct Talks {
    talks: HashMap<String, Talk>,
    /// The last change each agent showed, so it is not shown again under other words.
    showed: HashMap<String, u64>,
}

impl Talks {
    pub(crate) fn follow(&mut self, speakers: &[Speaker], beat: u64) {
        self.talks
            .retain(|id, _| speakers.iter().any(|one| one.id == *id));
        for one in speakers {
            let old = one.saved.filter(|_| !one.news).map_or(0, |(rev, _)| rev);
            let showed = self.showed.entry(one.id.clone()).or_insert(old);
            let fresh = one.saved.filter(|(rev, _)| rev > showed);
            // Until its change is shown, it says what that change is.
            let words = if fresh.is_some() {
                &one.did
            } else {
                &one.words
            };
            let talk = self.talks.entry(one.id.clone()).or_insert_with(|| Talk {
                words: words.clone(),
                part: one.part,
                there: false,
                opened: beat,
                worded: beat,
                change: None,
                busy: one.busy,
                heard: false,
            });
            talk.busy = one.busy;
            if talk.part != one.part {
                // Another part is another job: nothing of the last one comes along.
                (talk.part, talk.change, talk.heard) = (one.part, None, false);
                talk.words.clone_from(words);
                talk.worded = beat;
            }
            if one.there && !talk.there {
                talk.opened = beat;
                // What it has not said yet starts now. After a step aside it goes on as it was.
                talk.worded = if talk.heard { talk.worded } else { beat };
                talk.heard = true;
            }
            talk.there = one.there;
            if !one.there {
                continue;
            }
            let holds = talk.change.is_some_and(|(_, at)| beat < at + HOLDS);
            if talk.words != *words && !holds {
                talk.words.clone_from(words);
                talk.worded = beat;
                talk.change = None;
            }
            // Two changes in a row: the first one keeps its time.
            match fresh {
                Some((rev, Pictures::Here)) if !holds => {
                    *showed = rev;
                    talk.change = Some((rev, beat));
                }
                Some((rev, Pictures::Never)) => *showed = rev,
                _ => {}
            }
        }
    }

    /// Everybody's bubble at `beat`. With `still` each one is simply there.
    pub(crate) fn said(&self, beat: u64, still: bool) -> Vec<Said> {
        let mut all: Vec<Said> = (self.talks.iter())
            .filter(|(_, talk)| talk.there)
            .map(|(id, talk)| {
                let count = talk.words.split_whitespace().count();
                // Seven words a second, after a quarter of one.
                let out = (beat.saturating_sub(talk.worded + 3) * 7 / 12) as usize;
                let change = talk.change.map(|(rev, at)| {
                    let part = beat.saturating_sub(at) as f32 / WIPES as f32;
                    let part = if still { 1.0 } else { part.min(1.0) };
                    (rev, part * part * (3.0 - 2.0 * part))
                });
                Said {
                    id: id.clone(),
                    words: talk.words.clone(),
                    out: if still { count } else { out.min(count) },
                    size: if still {
                        2
                    } else {
                        (beat - talk.opened).min(2) as u8
                    },
                    change,
                    done: !talk.busy && change.is_some_and(|(_, part)| part >= 1.0),
                    since: talk
                        .change
                        .map_or(talk.worded, |(_, at)| at.max(talk.worded)),
                }
            })
            .collect();
        all.sort_by(|a, b| a.id.cmp(&b.id));
        all
    }
}

/// Where a bubble stands.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Bubble {
    /// Index into what was said.
    pub of: usize,
    pub left: f32,
    pub width: f32,
    /// Where its tail is, from its left end.
    pub tail: f32,
    /// None: it is closed and shows only its picture.
    pub lines: Vec<String>,
}

/// The words on two lines at most, as even as they get.
fn wrap(words: &str, measure: &dyn Fn(&str) -> f32) -> Vec<String> {
    wrap_in(words, LINE, measure)
}

/// The same for lines `limit` wide.
pub(crate) fn wrap_in(words: &str, limit: f32, measure: &dyn Fn(&str) -> f32) -> Vec<String> {
    let words: Vec<&str> = words.split_whitespace().collect();
    let whole = words.join(" ");
    if measure(&whole) <= limit || words.len() < 2 {
        return vec![whole];
    }
    let halves = |at: usize| [words[..at].join(" "), words[at..].join(" ")];
    let widest = |lines: &[String; 2]| f32::max(measure(&lines[0]), measure(&lines[1]));
    let even = (1..words.len())
        .map(halves)
        .min_by(|a, b| widest(a).total_cmp(&widest(b)));
    if let Some(lines) = even.filter(|lines| widest(lines) <= limit) {
        return lines.to_vec();
    }
    // Too much for two lines: as much as fits, and "...".
    let fits = |from: usize, more: &str| {
        let line = |to: usize| format!("{}{more}", words[from..to].join(" "));
        let last = (from + 1..=words.len()).rfind(|&to| measure(&line(to)) <= limit);
        let to = last.unwrap_or((from + 1).min(words.len()));
        (to, line(to))
    };
    let (next, first) = fits(0, "");
    vec![first, fits(next.min(words.len() - 1), "...").1]
}

/// `row` pushed apart, each as near to its agent at `xs` as it gets. None when that moves a tail
/// off its bubble, or a bubble off the track.
fn spread(mut row: Vec<Bubble>, xs: &[f32], width: f32) -> Option<Vec<Bubble>> {
    row.sort_by(|a, b| xs[a.of].total_cmp(&xs[b.of]));
    let mut least = GAP;
    for bubble in &mut row {
        let over = xs[bubble.of] - bubble.width / 2.0;
        bubble.left = over.max(least);
        least = bubble.left + bubble.width + GAP;
    }
    let mut most = width - GAP;
    for bubble in row.iter_mut().rev() {
        bubble.left = bubble.left.min(most - bubble.width).round();
        most = bubble.left - GAP;
        bubble.tail = xs[bubble.of] - bubble.left;
    }
    let fits = row.first().is_none_or(|first| first.left >= 0.0)
        && (row.iter()).all(|b| b.tail >= TAIL && b.tail <= b.width - TAIL);
    fits.then_some(row)
}

/// Places a bubble for each of `said`, over the agents at `xs`, on a track `width` wide. Never on
/// top of each other: the newest open first, and the others show only their picture while there
/// is room for that.
pub(crate) fn arrange(
    said: &[Said],
    xs: &[f32],
    pictured: &[bool],
    width: f32,
    measure: &dyn Fn(&str) -> f32,
) -> Vec<Bubble> {
    let mut newest: Vec<usize> = (0..said.len()).collect();
    newest.sort_by_key(|&index| (std::cmp::Reverse(said[index].since), index));
    let bubble = |of: usize, open: bool| {
        let lines = if open {
            wrap(&said[of].words, measure)
        } else {
            Vec::new()
        };
        let widest = lines.iter().map(|line| measure(line)).fold(0.0, f32::max);
        let start = if pictured[of] { AFTER_PICTURE } else { SIDE };
        // Whole cells of 4 points, like the characters.
        let wide = ((start + widest.min(LINE + SIDE) + SIDE) / 4.0).ceil() * 4.0;
        Bubble {
            of,
            left: 0.0,
            width: if open { wide.max(CLOSED) } else { CLOSED },
            tail: 0.0,
            lines,
        }
    };
    let mut row: Vec<Bubble> = Vec::new();
    let mut opened = 0;
    let mut closed: Vec<usize> = Vec::new();
    for &of in &newest {
        let with = |one: Bubble| spread(row.iter().cloned().chain([one]).collect(), xs, width);
        match with(bubble(of, true)).filter(|_| opened < OPEN) {
            Some(wider) => {
                row = wider;
                opened += 1;
            }
            None => closed.push(of),
        }
    }
    for of in closed.into_iter().filter(|&of| pictured[of]) {
        let with = row.iter().cloned().chain([bubble(of, false)]).collect();
        row = spread(with, xs, width).unwrap_or(row);
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speaker(words: &str, busy: bool, saved: Option<(u64, Pictures)>) -> Speaker {
        Speaker {
            id: "a".into(),
            there: true,
            part: (0.0, 2.0),
            words: words.into(),
            did: "Make it blue".into(),
            busy,
            saved,
            news: true,
        }
    }

    #[test]
    fn it_says_its_own_words_first_and_never_makes_any_up() {
        let mut agent = crate::state::AppState::demo_populated().crew[0].clone();
        (agent.why, agent.next, agent.role) = (
            "Make it blue".into(),
            "Slow it down".into(),
            "Fix the lamp".into(),
        );
        assert_eq!(words(&agent, Tool::Brush, true), "Make it blue");
        assert_eq!(words(&agent, Tool::Brush, false), "Slow it down");
        (agent.why, agent.next) = (" ".into(), String::new());
        assert_eq!(words(&agent, Tool::Brush, true), "Fix the lamp");
        agent.role = "Director".into();
        assert_eq!(words(&agent, Tool::Brush, true), "Changing how this looks");
        // One that leads and makes no call waits; why it made its last call is over.
        (agent.leads, agent.why) = (true, "Read the layers".into());
        let waits = "Waiting for the others to finish";
        assert_eq!(words(&agent, Tool::Magnifier, false), waits);
        assert_eq!(words(&agent, Tool::Magnifier, true), "Read the layers");
        // One that broke off says that, not what it was about to do.
        agent.cut_off = true;
        for lately in [true, false] {
            let said = words(&agent, Tool::Brush, lately);
            assert_eq!(said, "I had to stop before this was done");
        }
    }

    #[test]
    fn a_saved_change_is_shown_and_holds_its_words_for_four_seconds() {
        let mut talks = Talks::default();
        talks.follow(&[speaker("Make it blue", true, None)], 0);
        let at = |talks: &Talks, beat| talks.said(beat, false).remove(0);
        assert_eq!((at(&talks, 0).size, at(&talks, 0).out), (0, 0));
        assert_eq!((at(&talks, 20).size, at(&talks, 20).out), (2, 3));
        // Its edit is saved. The next words wait for the new picture, which then wipes in.
        let after = |is| speaker("Slow it down", false, Some((4, is)));
        talks.follow(&[after(Pictures::Wanted)], 25);
        assert_eq!(at(&talks, 25).words, "Make it blue");
        talks.follow(&[after(Pictures::Here)], 30);
        assert_eq!(at(&talks, 30).change, Some((4, 0.0)));
        let done = at(&talks, 45);
        assert_eq!((done.change, done.done), (Some((4, 1.0)), true));
        assert_eq!(done.words, "Make it blue");
        // It steps aside for another: closed on the way, then as it was.
        let mut walks = after(Pictures::Here);
        walks.there = false;
        talks.follow(&[walks], 50);
        assert!(talks.said(50, false).is_empty());
        talks.follow(&[after(Pictures::Here)], 55);
        let back = at(&talks, 58);
        assert_eq!((back.out, back.done), (3, true));
        talks.follow(&[after(Pictures::Here)], 78);
        let next = at(&talks, 78);
        assert_eq!((next.words.as_str(), next.change), ("Slow it down", None));
        // On to another part: the last change does not come along.
        let mut on = after(Pictures::Here);
        on.part = (2.0, 4.0);
        let mut early = talks.clone();
        early.follow(&[on], 59);
        assert_eq!(early.said(59, false)[0].change, None);
        // The same change is not shown twice.
        talks.follow(&[after(Pictures::Here)], 90);
        assert_eq!(at(&talks, 90).change, None);
    }

    #[test]
    fn bubbles_stand_over_their_agents_and_never_on_each_other() {
        let said: Vec<Said> = (0..6)
            .map(|index| Said {
                id: index.to_string(),
                words: "Making the crash hit right on the beat".into(),
                out: 8,
                size: 2,
                change: None,
                done: false,
                since: index,
            })
            .collect();
        let measure = |text: &str| text.len() as f32 * 7.0;
        for (xs, width) in [
            (vec![60.0, 220.0, 400.0, 640.0, 900.0, 1200.0], 1280.0),
            (vec![700.0, 816.0, 932.0, 1048.0, 1164.0, 1222.0], 1280.0),
            (vec![60.0, 176.0], 640.0),
        ] {
            let said = &said[..xs.len()];
            let row = arrange(said, &xs, &vec![true; xs.len()], width, &measure);
            let open = row.iter().filter(|b| !b.lines.is_empty()).count();
            assert!((1..=OPEN).contains(&open), "{row:?}");
            for pair in row.windows(2) {
                assert!(pair[0].left + pair[0].width <= pair[1].left, "{row:?}");
            }
            for bubble in &row {
                assert!(bubble.left >= 0.0 && bubble.left + bubble.width <= width);
                assert_eq!(bubble.left + bubble.tail, xs[bubble.of]);
            }
        }
        // Side by side, the newest words keep their bubble open.
        let xs = [700.0, 816.0, 932.0];
        let row = arrange(&said[..3], &xs, &[true; 3], 1280.0, &measure);
        let newest = row.iter().find(|b| b.of == 2).expect("the newest");
        assert!(!newest.lines.is_empty());
        // No word stands alone on its line, and nothing runs out of the bubble.
        let even = wrap("Slow down how the letters come in", &measure);
        assert_eq!(even, ["Slow down how the", "letters come in"]);
        let long = wrap(&"Making it so much better ".repeat(5), &measure);
        assert!(long[1].ends_with("...") && long.iter().all(|line| measure(line) <= LINE));
    }
}
