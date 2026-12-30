//! What the app shows while an agent gets a song ready to cut it up (`remix_song`): the song, and
//! how far it is split. Nothing here is saved.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use cecil_ml::stems::SplitStep;
use cecil_store::parse_media_source;
use serde_json::json;

use crate::AgentService;

/// How often the app hears of a change.
const TICK: Duration = Duration::from_millis(300);
/// The most videos whose last song is kept.
const VIDEOS: usize = 8;

/// The song an agent works on, and what cecil does with it.
#[derive(Clone, Debug, PartialEq)]
pub struct SongWork {
    /// The recording, as a layer's `src` names it.
    pub src: String,
    pub step: SongStep,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SongStep {
    /// Its beats, its sections and its words are measured.
    Measures,
    /// Pieces of it are laid in a new order.
    Lays,
    /// The model that splits songs is fetched, once: its size in MB.
    Fetches(u64),
    Splits(Split),
}

/// How far a song is split.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Split {
    /// Up to this second.
    pub until: f64,
    /// All four parts are there; the singing is gone through once more.
    pub again: bool,
    /// How loud each part is so far, in the order of `SongPart::ALL`.
    pub levels: [Vec<f32>; 4],
}

/// Where the last song an agent asked for in a video stands.
#[derive(Clone, Debug, PartialEq)]
pub enum SongNow {
    Working(SongWork),
    /// The agent has what it asked for.
    Done,
    /// It cannot be cut up: the agent was told why.
    Refused,
}

struct Call {
    project: String,
    src: String,
    file: PathBuf,
    lays: bool,
    id: u64,
    /// Of the call itself; the split goes on after a call that waited too long.
    ended: Option<SongNow>,
    /// A task tells the app about it.
    followed: bool,
}

struct State {
    ids: u64,
    calls: Vec<Call>,
    split: Option<(PathBuf, Split)>,
}

static STATE: Mutex<State> = Mutex::new(State {
    ids: 0,
    calls: Vec::new(),
    split: None,
});

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One call of an agent that needs a song. Dropped before [`Working::done`], it was refused.
pub(crate) struct Working {
    id: u64,
}

impl Working {
    pub fn done(self) {
        self.ends(SongNow::Done);
    }

    fn ends(&self, how: SongNow) {
        let mut state = state();
        let splits = state.split.as_ref().map(|(file, _)| file.clone());
        if let Some(call) = state.calls.iter_mut().find(|call| call.id == self.id) {
            // A call that waited too long for the split was not refused: it is sent again.
            let how = if splits.as_ref() == Some(&call.file) {
                SongNow::Done
            } else {
                how
            };
            call.ended.get_or_insert(how);
        }
    }
}

impl Drop for Working {
    fn drop(&mut self) {
        self.ends(SongNow::Refused);
    }
}

/// An agent works on the song `src` of `project` until the answer is done or dropped: it asks
/// about it, or `lays` pieces of it.
pub(crate) fn begins(svc: &AgentService, project: &str, src: &str, lays: bool) -> Working {
    let file = parse_media_source(src).map(|media| svc.media().media_path(&media.id));
    let mut state = state();
    state.ids += 1;
    let id = state.ids;
    let followed = (state.calls.iter())
        .find(|call| call.project == project)
        .is_some_and(|call| call.followed);
    state.calls.retain(|call| call.project != project);
    if state.calls.len() >= VIDEOS {
        state.calls.remove(0);
    }
    state.calls.push(Call {
        project: project.to_string(),
        src: src.to_string(),
        file: file.unwrap_or_default(),
        lays,
        id,
        ended: None,
        followed: true,
    });
    drop(state);
    if !followed {
        tokio::spawn(follow(svc.clone(), project.to_string()));
    }
    Working { id }
}

/// Tells the app each time something changed, until nothing goes on any more.
async fn follow(svc: AgentService, project: String) {
    let mut told = None;
    loop {
        let now = {
            let mut state = state();
            let now = of(&state, &project);
            if !matches!(now, Some(SongNow::Working(_)))
                && let Some(call) = state.calls.iter_mut().find(|call| call.project == project)
            {
                call.followed = false;
            }
            now
        };
        let goes_on = matches!(now, Some(SongNow::Working(_)));
        if now != told {
            svc.emit_event(json!({ "type": EVENT, "projectId": project }));
            told = now;
        }
        if !goes_on {
            return;
        }
        tokio::time::sleep(TICK).await;
    }
}

/// The kind of event that tells of a change.
pub const EVENT: &str = "song_work";

/// Where the last song an agent asked for in `project` stands.
pub fn now(project: &str) -> Option<SongNow> {
    of(&state(), project)
}

fn of(state: &State, project: &str) -> Option<SongNow> {
    let call = state.calls.iter().find(|call| call.project == project)?;
    let working = |step| {
        SongNow::Working(SongWork {
            src: call.src.clone(),
            step,
        })
    };
    if let Some((file, split)) = &state.split
        && *file == call.file
    {
        return Some(working(SongStep::Splits(split.clone())));
    }
    if let Some(mb) = crate::song_parts::fetches() {
        return Some(working(SongStep::Fetches(mb)));
    }
    let step = if call.lays {
        SongStep::Lays
    } else {
        SongStep::Measures
    };
    let ended = call.ended.clone();
    Some(ended.unwrap_or_else(|| working(step)))
}

/// `song` is being split until the answer is dropped.
pub(crate) struct Splitting;

impl Splitting {
    pub fn of(song: &Path) -> Self {
        state().split = Some((song.to_path_buf(), Split::default()));
        Self
    }

    pub fn step(&self, step: SplitStep) {
        if let Some((_, split)) = &mut state().split {
            (split.until, split.again) = (step.until, step.again);
            for (all, new) in split.levels.iter_mut().zip(step.levels) {
                all.extend(new);
            }
        }
    }
}

impl Drop for Splitting {
    fn drop(&mut self) {
        state().split = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempWorkspace;

    #[tokio::test]
    async fn the_app_hears_how_far_the_song_is_split_and_how_the_call_ends() {
        let space = TempWorkspace::new("song-work");
        let svc = space.service();
        let mut events = svc.subscribe_events();
        let src = "/api/media/0123abcd-0000-4000-8000-0000000050a8.wav";
        let call = begins(&svc, "p-song-work", src, false);
        let step = || match now("p-song-work") {
            Some(SongNow::Working(work)) => work.step,
            other => panic!("{other:?}"),
        };
        assert_eq!(step(), SongStep::Measures);
        let file = svc
            .media()
            .media_path("0123abcd-0000-4000-8000-0000000050a8.wav");
        let splitting = Splitting::of(&file);
        for until in [5.5, 11.0] {
            splitting.step(SplitStep {
                until,
                again: false,
                levels: [0.1, 0.2, 0.3, 0.4].map(|level| vec![level]),
            });
        }
        let SongStep::Splits(split) = step() else {
            panic!("splits");
        };
        assert_eq!((split.until, &split.levels[2]), (11.0, &vec![0.3, 0.3]));
        let event = events.recv().await.unwrap();
        assert_eq!(event["type"], EVENT);
        // A call that waited too long is over, and the split goes on.
        drop(call);
        assert!(matches!(step(), SongStep::Splits(_)));
        drop(splitting);
        assert_eq!(now("p-song-work"), Some(SongNow::Done));
        drop(begins(&svc, "p-song-work", src, false));
        assert_eq!(now("p-song-work"), Some(SongNow::Refused));
        let call = begins(&svc, "p-song-work", src, true);
        assert_eq!(step(), SongStep::Lays);
        call.done();
        assert_eq!(now("p-song-work"), Some(SongNow::Done));
    }
}
