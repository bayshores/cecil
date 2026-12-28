//! The storyboard as a rough video that plays before anything is built: the build of the
//! storyboard (`compose {from:"board"}`) on a copy of the project. It is never saved. The person
//! watches it, takes a shot out or uses another version of it, and what they saw is what the
//! approved storyboard makes.

use std::sync::Arc;

use cecil_schema::{
    Board, BoardAlt, BoardCrop, BoardFollow, BoardInPoint, BoardMove, BoardShot, BoardSubject,
    BoardText, Document,
};
use cecil_store::AgentState;

use crate::board_op::Unshown;
use crate::{AgentError, AgentService};

mod person;
pub(crate) use person::question_follows;
pub use person::{remove_shot, use_version};

/// How many rough videos are kept at once.
pub(crate) const MAX_FILMS: usize = 6;
const NONE: &str = "none";
const ONE_FRAME: f64 = 1.0 / 30.0;
const LETTERS: [char; 3] = ['A', 'B', 'C'];

/// The storyboard as a video that plays, at project revision `rev`.
#[derive(Debug, Clone)]
pub struct BoardFilm {
    pub rev: u64,
    pub document: Arc<Document>,
    pub shots: Vec<FilmShot>,
}

/// One shot of the rough video, in the person's words. `from` and `to` are seconds of the video.
#[derive(Debug, Clone, PartialEq)]
pub struct FilmShot {
    pub id: String,
    pub name: String,
    pub from: f64,
    pub to: f64,
    /// The words on screen, or "".
    pub words: String,
    /// What happens in the shot beside its picture and words, or "" for a plain cut.
    pub effect: String,
    /// A is what the storyboard has now; B and C are its other versions.
    pub versions: Vec<FilmVersion>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FilmVersion {
    pub letter: char,
    pub name: String,
    /// The file it shows, and the second of the file it starts at.
    pub media: Option<String>,
    pub in_s: f64,
}

/// Which rough video a kept one is: the project, its revision, and the shot shown in another
/// version.
type FilmKey = (String, u64, Option<(String, char)>);

#[derive(Clone)]
pub(crate) struct KeptFilm {
    key: FilmKey,
    film: BoardFilm,
    unshown: Arc<Vec<Unshown>>,
}

/// The build of any storyboard on a copy of `doc`: what `compose {from:"board"}` makes of it.
pub async fn film_document(
    svc: &AgentService,
    doc: &Document,
    state: &AgentState,
    board: &Board,
) -> Result<Document, String> {
    let film = crate::board_op::film(svc, doc, state, board).await?;
    Ok(film.reached.document)
}

/// The storyboard as a video that plays. None: the project has no storyboard. Kept by project
/// revision, so asking again costs nothing.
pub async fn board_film(
    svc: &AgentService,
    project_id: &str,
) -> Result<Option<BoardFilm>, AgentError> {
    Ok(kept_film(svc, project_id, None)
        .await?
        .map(|kept| kept.film))
}

/// The video with one shot's other version in it. Saves nothing.
pub async fn version_film(
    svc: &AgentService,
    project_id: &str,
    shot: &str,
    letter: char,
) -> Result<BoardFilm, AgentError> {
    let version = (letter != 'A').then(|| (shot.to_string(), letter));
    let kept = kept_film(svc, project_id, version).await?;
    kept.map(|kept| kept.film).ok_or_else(no_storyboard)
}

/// The shots whose move has nothing to show yet.
pub(crate) async fn unshown(
    svc: &AgentService,
    project_id: &str,
) -> Result<Arc<Vec<Unshown>>, AgentError> {
    let kept = kept_film(svc, project_id, None).await?;
    Ok(kept.map(|kept| kept.unshown).unwrap_or_default())
}

/// The refusal of a storyboard whose moves cannot all be watched yet, with the call that gives a
/// shot its effect.
pub(crate) fn effect_needed(unshown: &[Unshown]) -> Option<crate::refusal::Refusal> {
    let first = unshown.first()?;
    let named = |shot: &Unshown| format!("{} \"{}\" ({})", shot.n, shot.name, shot.id);
    let names: Vec<String> = unshown.iter().map(named).collect();
    let how: Vec<&str> = unshown
        .iter()
        .take(3)
        .map(|shot| shot.how.as_str())
        .collect();
    let message = format!(
        "board refused: the person watches the storyboard as a video, and shot {} has a move with nothing to show. Give each its own ops: edit {{ops:[{{op:\"board\", shot:\"{}\", ops:[...]}}]}}. What goes in ops: {}",
        names.join(", "),
        first.id,
        how.join(" \u{b7} ")
    );
    let ids: Vec<&str> = unshown.iter().map(|shot| shot.id.as_str()).collect();
    let refused = crate::refusal::Refusal::new("effect_needed", message);
    Some(refused.with("shots", serde_json::json!(ids)))
}

fn no_storyboard() -> AgentError {
    AgentError::NotFound("This video has no storyboard.".to_string())
}

async fn kept_film(
    svc: &AgentService,
    project_id: &str,
    version: Option<(String, char)>,
) -> Result<Option<KeptFilm>, AgentError> {
    let entry = (svc.store().get_project_readonly(project_id).await?)
        .ok_or_else(|| AgentError::NotFound(format!("Project \"{project_id}\" not found.")))?;
    let doc = &entry.document;
    let Some(board) = doc.board.as_ref().filter(|board| !board.shots.is_empty()) else {
        return Ok(None);
    };
    let key: FilmKey = (project_id.to_string(), entry.revision, version);
    if let Ok(kept) = svc.board_films.lock()
        && let Some(kept) = kept.iter().find(|kept| kept.key == key)
    {
        return Ok(Some(kept.clone()));
    }
    let shown = match &key.2 {
        Some((shot, letter)) => {
            let mut other = with_version(board, shot, *letter).map_err(AgentError::InvalidInput)?;
            fit_clip(svc, &mut other, shot).map_err(AgentError::InvalidInput)?;
            other
        }
        None => board.clone(),
    };
    let state = svc.agent_state().read(project_id).await?;
    let made = (crate::board_op::film(svc, doc, &state, &shown).await)
        .map_err(AgentError::InvalidInput)?;
    let film = BoardFilm {
        rev: entry.revision,
        document: Arc::new(made.reached.document),
        shots: film_shots(board),
    };
    let kept = KeptFilm {
        key,
        film,
        unshown: Arc::new(made.unshown),
    };
    keep(svc, kept.clone());
    Ok(Some(kept))
}

fn keep(svc: &AgentService, film: KeptFilm) {
    if let Ok(mut kept) = svc.board_films.lock() {
        kept.retain(|other| other.key != film.key);
        while kept.len() >= MAX_FILMS {
            kept.pop_front();
        }
        kept.push_back(film);
    }
}

fn film_shots(board: &Board) -> Vec<FilmShot> {
    let shot = |(index, shot): (usize, &BoardShot)| FilmShot {
        id: shot.id.clone(),
        name: shot.plain_name(index + 1),
        from: shot.cue,
        to: round3(shot.cue + shot.dur),
        words: words_of(&shot.text),
        effect: effect_of(shot),
        versions: versions_of(shot, index + 1),
    };
    board.shots.iter().enumerate().map(shot).collect()
}

fn words_of(text: &BoardText) -> String {
    let BoardText::Spec(text) = text else {
        return String::new();
    };
    let more = (text.more.iter().flatten()).map(|line| line.text.as_str());
    let lines: Vec<&str> = std::iter::once(text.text.as_str()).chain(more).collect();
    lines.join(" \u{b7} ")
}

/// The effect in plain words: a move of its own says what happens, a named one its name.
fn effect_of(shot: &BoardShot) -> String {
    match &shot.move_spec {
        Some(BoardMove::Own { own, .. }) => own.clone(),
        Some(BoardMove::Designed { name, .. }) => {
            let words = name.replace('-', " ");
            let mut letters = words.chars();
            let first = letters.next().map(|first| first.to_uppercase().to_string());
            first.unwrap_or_default() + letters.as_str()
        }
        _ if shot.ops.is_some() => "Own effect".to_string(),
        _ => String::new(),
    }
}

fn versions_of(shot: &BoardShot, n: usize) -> Vec<FilmVersion> {
    let version = |letter: char, name: String, media: &str, in_point: &BoardInPoint| FilmVersion {
        letter,
        name,
        media: (media != NONE).then(|| media.to_string()),
        in_s: match in_point {
            BoardInPoint::Seconds(at) => *at,
            BoardInPoint::None(_) => 0.0,
        },
    };
    let now = version('A', shot.plain_name(n), &shot.media, &shot.in_point);
    let others = shot.alts.iter().zip(&LETTERS[1..]).map(|(alt, letter)| {
        let subject = match &alt.subject {
            Some(BoardSubject::Detail(detail)) => Some(detail.what.clone()),
            _ => None,
        };
        let name = (alt.name.clone().or(subject)).unwrap_or_else(|| format!("Version {letter}"));
        let media = alt.media.as_deref().unwrap_or(&shot.media);
        let in_point = alt.in_point.as_ref().unwrap_or(&shot.in_point);
        version(*letter, name, media, in_point)
    });
    std::iter::once(now).chain(others).collect()
}

fn round3(value: f64) -> f64 {
    crate::numbers::round(value, 3)
}

/// The storyboard with a shot's other version in it; the version it had becomes the alternative.
/// A field the alternative leaves out stays as the shot has it.
pub(crate) fn with_version(board: &Board, shot: &str, letter: char) -> Result<Board, String> {
    let mut board = board.clone();
    let index = shot_index(&board, shot)?;
    if letter == 'A' {
        return Ok(board);
    }
    let name = board.shots[index].plain_name(index + 1);
    let shot = &mut board.shots[index];
    let place = LETTERS[1..].iter().position(|own| *own == letter);
    let Some(kept) = place.and_then(|place| shot.alts.get_mut(place)) else {
        return Err(format!("\"{name}\" has no version {letter}."));
    };
    let next = kept.clone();
    *kept = BoardAlt {
        name: shot.name.take(),
        media: Some(shot.media.clone()),
        in_point: Some(shot.in_point.clone()),
        crop: Some(shot.crop.clone()),
        subject: Some(shot.subject.clone()),
        text: Some(shot.text.clone()),
        ops: Some(shot.ops.clone().unwrap_or_default()),
        why: std::mem::replace(&mut shot.why, next.why),
        extra: Default::default(),
    };
    shot.name = next.name;
    if let Some(media) = next.media {
        // Another file: how the old one was framed says nothing about it.
        let framing = if media == NONE { NONE } else { "whole" };
        shot.in_point = BoardInPoint::None(NONE.to_string());
        shot.crop = BoardCrop::Keyword(framing.to_string());
        shot.subject = BoardSubject::None(NONE.to_string());
        shot.media = media;
    }
    shot.in_point = next.in_point.unwrap_or_else(|| shot.in_point.clone());
    shot.crop = next.crop.unwrap_or_else(|| shot.crop.clone());
    shot.subject = next.subject.unwrap_or_else(|| shot.subject.clone());
    shot.text = next.text.unwrap_or_else(|| shot.text.clone());
    if let Some(ops) = next.ops {
        shot.ops = (!ops.is_empty()).then_some(ops);
    }
    match shot.in_point {
        _ if shot.media == NONE => shot.follow = BoardFollow::None,
        BoardInPoint::Seconds(_) if shot.follow == BoardFollow::None => {
            shot.follow = BoardFollow::Steady;
        }
        _ => {}
    }
    Ok(board)
}

fn shot_index(board: &Board, shot: &str) -> Result<usize, String> {
    (board.shots.iter())
        .position(|own| own.id == shot)
        .ok_or_else(|| "That shot is not in the storyboard any more.".to_string())
}

/// How long the shot's video file is; None for a picture, words alone or an unknown length.
fn clip_length(svc: &AgentService, shot: &BoardShot) -> Option<f64> {
    if !matches!(shot.in_point, BoardInPoint::Seconds(_)) {
        return None;
    }
    let id = cecil_store::parse_media_source(&shot.media)?.id;
    let record = svc.media().read_record(&id).ok().flatten()?;
    let (length, _) = crate::board_op::clip_facts(&[record], &shot.media)?;
    Some(length)
}

fn speed_of(shot: &BoardShot) -> f64 {
    shot.speed.filter(|speed| *speed > 0.0).unwrap_or(1.0)
}

/// Starts the shot's clip earlier when the file would end before the shot does.
fn fit_clip(svc: &AgentService, board: &mut Board, shot: &str) -> Result<(), String> {
    let index = shot_index(board, shot)?;
    let name = board.shots[index].plain_name(index + 1);
    let shot = &mut board.shots[index];
    let (Some(length), BoardInPoint::Seconds(at)) = (clip_length(svc, shot), &shot.in_point) else {
        return Ok(());
    };
    let latest = length - shot.dur * speed_of(shot);
    if latest < -ONE_FRAME {
        return Err(format!(
            "\"{name}\" is too short here: its clip is {length} s and the shot is {} s.",
            shot.dur
        ));
    }
    if *at > latest + ONE_FRAME && shot.ops.is_some() {
        // Its effect is made for the part of the clip it shows.
        return Err(format!(
            "\"{name}\" is too short here: its clip ends before the shot does. Nothing was changed."
        ));
    }
    if *at > latest {
        shot.in_point = BoardInPoint::Seconds(round3(latest.max(0.0)));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
