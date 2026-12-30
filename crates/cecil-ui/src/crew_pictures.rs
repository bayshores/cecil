//! Before and after pictures of the last edit of each agent at work, for its speech bubble. One
//! pair is made at a time, on the thread of the shot pictures, and only the newest few are held.

use std::cell::RefCell;
use std::collections::VecDeque;

use crate::change_view::{ChangeAsk, ChangePair};
use crate::crew_says::Pictures;
use crate::state::AppState;

/// Pairs that are held: one for each agent that can be in view, and a few to spare.
const HELD: usize = 8;

enum Answer {
    Waits,
    /// The change cannot be seen in a picture.
    Cannot,
    Is(ChangePair),
}

thread_local! {
    static PAIRS: RefCell<VecDeque<(ChangeAsk, Answer)>> = const { RefCell::new(VecDeque::new()) };
}

fn ask_for(state: &AppState, rev: u64) -> Option<ChangeAsk> {
    (rev > 1).then(|| ChangeAsk {
        project_id: state.project.id.clone(),
        before_rev: rev - 1,
        after_rev: rev,
    })
}

/// The pair to make now: of an agent in the timeline, the oldest edit first. None while one is
/// made.
pub(crate) fn next_ask(state: &AppState) -> Option<ChangeAsk> {
    let mut revs: Vec<u64> = (crate::timeline::crew::workers(state).iter())
        .filter_map(|worker| worker.saved_rev)
        .collect();
    revs.sort_unstable();
    PAIRS.with_borrow_mut(|pairs| {
        if pairs.iter().any(|(_, is)| matches!(is, Answer::Waits)) {
            return None;
        }
        let ask = (revs.into_iter())
            .filter_map(|rev| ask_for(state, rev))
            .find(|ask| !pairs.iter().any(|(held, _)| held == ask))?;
        pairs.push_back((ask.clone(), Answer::Waits));
        Some(ask)
    })
}

pub(crate) fn waits_for(ask: &ChangeAsk) -> bool {
    PAIRS.with_borrow(|pairs| {
        (pairs.iter()).any(|(held, is)| held == ask && matches!(is, Answer::Waits))
    })
}

/// Keeps a pair that was asked for. The oldest one comes back when there are too many, so the
/// window can free it.
pub(crate) fn keep(ask: &ChangeAsk, pair: Option<ChangePair>) -> Option<ChangePair> {
    PAIRS.with_borrow_mut(|pairs| {
        let (_, is) = pairs.iter_mut().find(|(held, _)| held == ask)?;
        *is = pair.map_or(Answer::Cannot, Answer::Is);
        let (_, old) = (pairs.len() > HELD).then(|| pairs.pop_front()).flatten()?;
        match old {
            Answer::Is(pair) => Some(pair),
            Answer::Waits | Answer::Cannot => None,
        }
    })
}

/// What is known about the pictures of the edit that made version `rev` of the open video.
pub(crate) fn known(state: &AppState, rev: u64) -> Pictures {
    let Some(ask) = ask_for(state, rev) else {
        return Pictures::Never;
    };
    PAIRS.with_borrow(|pairs| {
        let found = pairs.iter().find(|(held, _)| *held == ask);
        match found.map(|(_, is)| is) {
            Some(Answer::Is(_)) => Pictures::Here,
            Some(Answer::Cannot) => Pictures::Never,
            Some(Answer::Waits) | None => Pictures::Wanted,
        }
    })
}

/// The pictures of the edit that made version `rev` of the open video.
pub(crate) fn pair(state: &AppState, rev: u64) -> Option<ChangePair> {
    let ask = ask_for(state, rev)?;
    PAIRS.with_borrow(|pairs| {
        pairs.iter().find_map(|(held, is)| match is {
            Answer::Is(pair) if *held == ask => Some(pair.clone()),
            _ => None,
        })
    })
}
