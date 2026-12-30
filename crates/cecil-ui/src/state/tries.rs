//! Every picture the agent drew for the open video, for the row under the big picture: which ones
//! there are, what each is called, and which one the person looks at.

use cecil_agent::making::{Try, Work};
use serde::{Deserialize, Serialize};

use super::AppState;

/// One picture among all of them; it stays the same as new ones come.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TryKey {
    pub work: String,
    /// It is a step of a movement.
    pub moves: bool,
    pub number: u64,
}

/// What the person looks at while the drawings have the big picture.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TriesShown {
    pub shown: TryKey,
    /// The person chose it. Until they do, the newest one shows.
    pub picked: bool,
    /// The one on the left side of the picture while two are compared.
    pub beside: Option<TryKey>,
    /// Where the line between the two stands (0 to 1).
    pub split: f32,
    /// The steps of the movement play one after another.
    pub plays: bool,
}

/// A place in the row.
#[derive(Clone, Debug, PartialEq)]
pub struct TryTile {
    pub key: TryKey,
    /// What it is called in the row: "3. Sharper eyes".
    pub label: String,
    /// None: it is still being drawn, since `since`.
    pub made: Option<Try>,
    pub since: u64,
}

pub fn capital(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

impl TryKey {
    /// "The rider, drawing 3".
    pub fn title(&self) -> String {
        format!("{}, drawing {}", capital(&self.work), self.number)
    }
}

fn key_of(work: &Work, number: u64) -> TryKey {
    TryKey {
        work: work.name.clone(),
        moves: work.plays.is_some(),
        number,
    }
}

/// The work `key` is a try of.
pub fn work_of<'a>(works: &'a [Work], key: &TryKey) -> Option<&'a Work> {
    let same = |work: &&Work| work.name == key.work && work.plays.is_some() == key.moves;
    works.iter().find(same)
}

/// The finished picture `key` names.
pub fn made<'a>(works: &'a [Work], key: &TryKey) -> Option<&'a Try> {
    let tries = &work_of(works, key)?.tries;
    tries.iter().find(|made| made.number == key.number)
}

/// The finished picture of `work` that came last.
fn last_of(work: &Work) -> Option<&Try> {
    work.tries.iter().max_by_key(|made| (made.at, made.number))
}

/// The one to look at: the last picture of what the agent draws now, or drew last.
pub fn newest(works: &[Work]) -> Option<TryKey> {
    let work = (works.iter().filter(|work| !work.tries.is_empty())).max_by_key(|work| work.at)?;
    Some(key_of(work, last_of(work)?.number))
}

/// Every try of the thing `key` belongs to, in order, and those that are being drawn.
pub fn row(works: &[Work], key: &TryKey) -> Vec<TryTile> {
    let Some(work) = work_of(works, key) else {
        return Vec::new();
    };
    let label = |number: u64, change: Option<&String>| match change {
        Some(change) => format!("{number}. {}", capital(change)),
        None if number == 1 && !key.moves => "1. First try".to_string(),
        None => format!("Drawing {number}"),
    };
    let last = work.tries.iter().map(|made| made.number).max().unwrap_or(0);
    let made = work.tries.iter().map(|made| TryTile {
        key: key_of(work, made.number),
        label: label(made.number, made.change.as_ref()),
        made: Some(made.clone()),
        since: made.at,
    });
    let coming = work.under_way.iter().zip(last + 1..).map(|(coming, next)| {
        let number = coming.step.unwrap_or(next);
        TryTile {
            key: key_of(work, number),
            label: label(number, coming.change.as_ref()),
            made: None,
            since: coming.since,
        }
    });
    made.chain(coming).collect()
}

/// The other things the agent drew, each by its last picture and its name.
pub fn others(works: &[Work], key: &TryKey) -> Vec<TryTile> {
    let shown = work_of(works, key);
    let others = works.iter().filter(|work| Some(*work) != shown);
    let tile = |work: &Work| {
        let last = last_of(work);
        let coming = work.under_way.first().map(|coming| coming.since);
        TryTile {
            key: key_of(work, last.map_or(1, |made| made.number)),
            label: capital(&work.name),
            made: last.cloned(),
            since: last.map(|made| made.at).or(coming).unwrap_or(work.at),
        }
    };
    others.map(tile).collect()
}

/// What `key` is compared with: the finished one before it of the same thing, or the one after the
/// first.
pub fn neighbor(works: &[Work], key: &TryKey) -> Option<TryKey> {
    let work = work_of(works, key)?;
    let at = work
        .tries
        .iter()
        .position(|made| made.number == key.number)?;
    let other = work.tries.get(at.checked_sub(1).unwrap_or(at + 1))?;
    Some(key_of(work, other.number))
}

impl AppState {
    /// Nothing that comes first has the big picture: a question with clips, a storyboard, the page
    /// cecil films, or the video while it plays.
    pub fn drawings_may_show(&self) -> bool {
        self.video_on_screen()
            && self.stage_shows_video()
            && !self.playing
            && !self.plays_choices()
            && !self.films_on_stage()
            && self.board.is_none()
    }

    /// The drawings, while they have the big picture.
    pub fn drawings_on_stage(&self) -> Option<&TriesShown> {
        self.tries.as_ref().filter(|_| self.drawings_may_show())
    }

    /// The video has the big picture and there are drawings to go to.
    pub fn offers_drawings(&self) -> bool {
        self.tries.is_none() && self.making.iter().any(|work| !work.tries.is_empty())
    }

    /// The finished drawing the person looks at.
    pub fn drawing_shown(&self) -> Option<&Try> {
        made(&self.making, &self.drawings_on_stage()?.shown)
    }

    /// What goes in front of a note for the agent, so it knows which drawing the note is about.
    pub fn about_drawing(&self) -> Option<String> {
        let name = &self.drawing_shown()?.name;
        let share = |part: f32| (part * 100.0).round();
        let spot = self.pointed_spot.map_or_else(String::new, |(x, y)| {
            format!(
                ", at the spot {}% from its left and {}% from its top",
                share(x),
                share(y)
            )
        });
        Some(format!("[About the drawing \"{name}\"{spot}]\n"))
    }
}

#[cfg(test)]
mod tests {
    use cecil_agent::making::Coming;

    use super::*;

    fn work(name: &str, begun: u64, changes: &[Option<&str>]) -> Work {
        let made = |(index, change): (usize, &Option<&str>)| Try {
            number: index as u64 + 1,
            picture: format!("/{name} {index}.png").into(),
            src: None,
            name: format!("{name} try {}", index + 1),
            change: change.map(str::to_string),
            at: begun + index as u64,
        };
        let tries: Vec<Try> = changes.iter().enumerate().map(made).collect();
        Work {
            name: name.into(),
            plays: None,
            under_way: Vec::new(),
            at: begun + tries.len() as u64,
            tries,
        }
    }

    #[test]
    fn the_row_has_the_tries_of_one_thing_and_the_others_once() {
        let mut rider = work("the rider", 10, &[None, Some("calm, mouth closed")]);
        rider.under_way.push(Coming {
            step: None,
            change: Some("a visor".into()),
            since: 90,
        });
        rider.at = 90;
        let works = [rider, work("street", 50, &[None, None])];
        let labels =
            |row: Vec<TryTile>| -> Vec<String> { row.into_iter().map(|tile| tile.label).collect() };
        // What is drawn now comes first, though the street has the newer picture.
        let shown = newest(&works).expect("a picture");
        assert_eq!(shown.title(), "The rider, drawing 2");
        let row = row(&works, &shown);
        assert_eq!(row[2].made, None);
        let first = row[0].key.clone();
        assert_eq!(
            labels(row),
            ["1. First try", "2. Calm, mouth closed", "3. A visor"]
        );
        let others = others(&works, &shown);
        assert_eq!(others[0].key.number, 2, "its last picture");
        assert_eq!(labels(others), ["Street"]);

        // A try is compared with the one before it, the first with the second, one alone with none.
        assert_eq!(neighbor(&works, &shown), Some(first.clone()));
        assert_eq!(neighbor(&works, &first), Some(shown));
        let alone = [work("map", 1, &[None])];
        assert_eq!(neighbor(&alone, &newest(&alone).expect("one")), None);
    }
}
