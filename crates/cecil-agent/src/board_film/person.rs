//! What the person changes in the storyboard while they watch it: a shot taken out, or another
//! version of it used. It is their own change, so the question they are looking at goes on waiting
//! and an approval they gave goes on standing. Each is one step of undo.

use cecil_store::{MediaRecord, ProjectEntry};
use serde_json::{Value, json};

use super::*;
use crate::board::FrozenBoard;
use crate::board_op::move_effects;

/// How many states of the storyboard a waiting question remembers, for undo and redo.
const PRINTS_KEPT: usize = 50;

/// Uses another version of a shot. The one it had becomes the alternative.
pub async fn use_version(
    svc: &AgentService,
    project_id: &str,
    shot: &str,
    letter: char,
) -> Result<(), AgentError> {
    if letter == 'A' {
        return Ok(());
    }
    change(svc, project_id, |board| {
        let mut next = with_version(board, shot, letter)?;
        fit_clip(svc, &mut next, shot)?;
        let index = shot_index(board, shot)?;
        let (was, now) = (&board.shots[index], &next.shots[index]);
        let n = index + 1;
        let said = format!(
            "shot {n} now uses version {letter}, \"{}\" (it was \"{}\")",
            now.plain_name(n),
            was.plain_name(n)
        );
        Ok((next, said))
    })
    .await
}

/// Takes a shot out. The shots next to it fill its time, so the video keeps its length and its
/// song.
pub async fn remove_shot(
    svc: &AgentService,
    project_id: &str,
    shot: &str,
) -> Result<(), AgentError> {
    change(svc, project_id, |board| {
        let records = svc.media().read_all_records().unwrap_or_default();
        without_shot(board, shot, &|shot| Room::of(shot, &records))
    })
    .await
}

/// How many more seconds a shot can play: before its start and after its end.
#[derive(Debug, Clone, Copy)]
pub(super) struct Room {
    pub before: f64,
    pub after: f64,
    /// The same without running over a cut inside the file.
    pub before_cut: f64,
    pub after_cut: f64,
}

impl Room {
    /// Words, a picture or a drawn shot: as long as it takes.
    pub(super) const ENDLESS: Room = Room {
        before: f64::INFINITY,
        after: f64::INFINITY,
        before_cut: f64::INFINITY,
        after_cut: f64::INFINITY,
    };

    fn of(shot: &BoardShot, records: &[MediaRecord]) -> Room {
        let BoardInPoint::Seconds(from) = shot.in_point else {
            return Self::ENDLESS;
        };
        let Some((length, cuts)) = crate::board_op::clip_facts(records, &shot.media) else {
            return Self::ENDLESS;
        };
        let speed = speed_of(shot);
        let to = from + shot.dur * speed;
        let near = ONE_FRAME * speed;
        let first = cuts.iter().copied().filter(|cut| *cut <= from + near);
        let last = cuts.iter().copied().filter(|cut| *cut >= to - near);
        let (first, last) = (first.fold(0.0, f64::max), last.fold(length, f64::min));
        Room {
            before: (from / speed).max(0.0),
            after: ((length - to) / speed).max(0.0),
            before_cut: ((from - first) / speed).max(0.0),
            after_cut: ((last - to) / speed).max(0.0),
        }
    }
}

/// The storyboard without a shot, and what that changed in words. The shot before it plays longer
/// as far as its file goes; the shot after it starts earlier for the rest. That one shows an
/// earlier part of its file first, so what it shows stays in step with the song, and only then
/// more at its end. With an effect of its own it moves as a whole, picture, sound and effect.
pub(super) fn without_shot(
    board: &Board,
    shot: &str,
    room: &dyn Fn(&BoardShot) -> Room,
) -> Result<(Board, String), Refused> {
    let index = shot_index(board, shot)?;
    let gone = &board.shots[index];
    let name = gone.plain_name(index + 1);
    if board.shots.len() == 1 {
        return Err(Refused::OnlyShot { name });
    }
    let before = index.checked_sub(1).map(|i| room(&board.shots[i]));
    let after = board.shots.get(index + 1);
    let as_one = after.is_some_and(|shot| {
        has_effect(&shot.ops) || shot.alts.iter().any(|version| has_effect(&version.ops))
    });
    let after = after.map(room).map(|room| match as_one {
        true => Room {
            before: 0.0,
            before_cut: 0.0,
            ..room
        },
        false => room,
    });
    // Rather split between the two than let one run into another picture of its file.
    let split = |longer: f64, earlier: f64| {
        let longer = if longer + ONE_FRAME >= gone.dur {
            gone.dur
        } else {
            longer
        };
        let rest = round3(gone.dur - longer);
        (rest <= earlier + ONE_FRAME).then_some((round3(longer), rest))
    };
    let (longer, earlier) = split(
        before.map_or(0.0, |room| room.after_cut),
        after.map_or(0.0, |room| room.before_cut + room.after_cut),
    )
    .or_else(|| {
        split(
            before.map_or(0.0, |room| room.after),
            after.map_or(0.0, |room| room.before + room.after),
        )
    })
    .ok_or_else(|| Refused::NoFill {
        name: name.clone(),
        seconds: gone.dur,
        between: index > 0 && index + 1 < board.shots.len(),
    })?;

    let mut next = board.clone();
    next.shots.remove(index);
    let mut said = format!("shot {} \"{name}\" was taken out", index + 1);
    if longer > 0.0 {
        let shot = &mut next.shots[index - 1];
        shot.dur = round3(shot.dur + longer);
        said += &format!("; \"{}\" is now {} s", shot.plain_name(index), shot.dur);
    }
    if earlier > 0.0 {
        let shot = &mut next.shots[index];
        shot.cue = round3(shot.cue - earlier);
        shot.dur = round3(shot.dur + earlier);
        if let BoardInPoint::Seconds(at) = shot.in_point {
            let sooner = earlier.min(after.map_or(0.0, |room| {
                if earlier <= room.before_cut + room.after_cut {
                    room.before_cut
                } else {
                    room.before
                }
            }));
            shot.in_point = BoardInPoint::Seconds(round3((at - sooner * speed_of(shot)).max(0.0)));
        }
        move_effects(shot, -earlier).map_err(|_| Refused::NextStays {
            name,
            next: shot.plain_name(index + 2),
        })?;
        said += &format!(
            "; \"{}\" starts at {} s and is {} s",
            shot.plain_name(index + 1),
            shot.cue,
            shot.dur
        );
    }
    point_past(&mut next, &gone.id, index);
    Ok((next, said))
}

/// What pointed at the shot that is gone points at the one before it: words held until it, and
/// effects that start from it. The new first shot has nothing before it to change from.
fn point_past(board: &mut Board, gone: &str, index: usize) {
    let Some(before) = index.checked_sub(1) else {
        let first = &mut board.shots[0];
        let joins =
            |kind: &cecil_schema::BoardMoveKind| *kind == cecil_schema::BoardMoveKind::Transition;
        if let Some(BoardMove::Designed { kind, .. } | BoardMove::Own { kind, .. }) =
            &first.move_spec
            && joins(kind)
        {
            first.move_spec = Some(BoardMove::Plain {
                none: "the first shot".to_string(),
            });
            first.ops = None;
            first.alts.iter_mut().for_each(|alt| alt.ops = None);
        }
        return;
    };
    let id = board.shots[before].id.clone();
    let layers = |id: &str| [format!("board-{id}"), format!("board-{id}-text")];
    let names = layers(gone).into_iter().zip(layers(&id));
    let names: Vec<(String, String)> = names.collect();
    for shot in &mut board.shots {
        // Its other versions too: the person can use them later.
        let (texts, ops): (Vec<_>, Vec<_>) = (shot
            .alts
            .iter_mut()
            .map(|alt| (&mut alt.text, &mut alt.ops)))
        .unzip();
        for text in std::iter::once(&mut shot.text).chain(texts.into_iter().flatten()) {
            if let BoardText::Spec(text) = text
                && let Some(cecil_schema::HoldUntil::ShotId(until)) = &mut text.until
                && until == gone
            {
                until.clone_from(&id);
            }
        }
        for op in std::iter::once(&mut shot.ops)
            .chain(ops)
            .flatten()
            .flatten()
        {
            rename(op, &names);
        }
    }
}

fn rename(value: &mut Value, names: &[(String, String)]) {
    match value {
        Value::String(text) => {
            if let Some((_, now)) = names.iter().find(|(was, _)| was == text) {
                text.clone_from(now);
            }
        }
        Value::Array(list) => list.iter_mut().for_each(|item| rename(item, names)),
        Value::Object(map) => map.values_mut().for_each(|item| rename(item, names)),
        _ => {}
    }
}

/// Saves the person's change to the storyboard as one step of undo. A storyboard that would not
/// play afterwards is refused and nothing changes.
async fn change(
    svc: &AgentService,
    project_id: &str,
    make: impl FnOnce(&Board) -> Result<(Board, String), Refused>,
) -> Result<(), AgentError> {
    let entry = (svc.store().get_project(project_id).await?)
        .ok_or_else(|| AgentError::NotFound(format!("Project \"{project_id}\" not found.")))?;
    let board = entry.document.board.as_ref().ok_or_else(no_storyboard)?;
    let (mut next, said) = make(board).map_err(refusal)?;
    next.rev = board.rev + 1;
    let state = svc.agent_state().read(project_id).await?;
    let made =
        (crate::board_op::film(svc, &entry.document, &state, &next).await).map_err(|why| {
            // Why is in an agent's words: for the log, not for the person.
            eprintln!("cecil: the changed storyboard does not play: {why}");
            refusal(Refused::WouldNotPlay)
        })?;
    let shots = film_shots(&next);
    let mut document = entry.document.clone();
    document.board = Some(next);

    // The question knows the new storyboard before it is saved, so it never lapses in between.
    let print = crate::stops::work_print(&document);
    svc.agent_state()
        .update(project_id, |state| know_print(state, &print))
        .await?;
    let rev = save(svc, project_id, &entry, document, &said).await?;
    if rev == entry.revision + 1 {
        let film = BoardFilm {
            rev,
            document: Arc::new(made.reached.document),
            shots,
        };
        let key = (project_id.to_string(), rev, None);
        let unshown = Arc::new(made.unshown);
        keep(svc, KeptFilm { key, film, unshown });
    }
    Ok(())
}

async fn save(
    svc: &AgentService,
    project_id: &str,
    entry: &ProjectEntry,
    document: Document,
    said: &str,
) -> Result<u64, AgentError> {
    let summary = format!("Storyboard: {said}");
    let step = |state: &mut AgentState, doc: &Document, rev: u64| {
        let footage = || crate::board_ask::footage_sizes(svc, doc);
        let waits = question_follows(state, doc, rev, footage);
        keep_approval(state, &entry.document, doc, rev, said);
        let then = match &waits {
            Some(id) => format!("{id} still waits for them, now at rev {rev}. "),
            None => String::new(),
        };
        state.inbox.push(crate::notes::inbox_entry(
            "board",
            format!(
                "The person changed the storyboard in cecil: {said}. {then}Work from it as it is now (look {{\"mode\":\"board\"}})."
            ),
        ));
    };
    crate::timeline_edit::save_step(svc, project_id, entry, document, &summary, step).await
}

fn waiting_board(state: &mut AgentState) -> Option<&mut Value> {
    let round = state
        .stops
        .iter_mut()
        .rev()
        .find(|round| crate::stops::is_waiting(round))?;
    (round["kind"] == "board").then_some(round)
}

/// Adds a state of the project to the ones the waiting storyboard question stands for.
fn know_print(state: &mut AgentState, print: &str) {
    let Some(round) = waiting_board(state) else {
        return;
    };
    let mut prints = round["prints"].as_array().cloned().unwrap_or_default();
    for print in [round["workPrint"].clone(), json!(print)] {
        if print.is_string() && !prints.contains(&print) {
            prints.push(print);
        }
    }
    let old = prints.len().saturating_sub(PRINTS_KEPT);
    round["prints"] = json!(prints[old..]);
}

/// After the person changed the storyboard, or undid or redid that: the question they look at goes
/// on waiting, about the storyboard as it is now. Any other change is left to `settle_waiting`.
/// Returns the question's id.
pub(crate) fn question_follows(
    state: &mut AgentState,
    doc: &Document,
    rev: u64,
    footage: impl FnOnce() -> Vec<(f64, f64)>,
) -> Option<String> {
    let print = crate::stops::work_print(doc);
    let round = waiting_board(state)?;
    if !crate::stops::stands_for(round, &print) {
        return None;
    }
    round["rev"] = json!(rev);
    round["workPrint"] = json!(print);
    let id = round["id"].as_str().unwrap_or_default().to_string();
    crate::board_ask::write_again(state, doc, &footage());
    Some(id)
}

/// An approval that stands goes on standing after the person's own change: what they see now is
/// what they approved.
fn keep_approval(state: &mut AgentState, before: &Document, doc: &Document, rev: u64, said: &str) {
    let approval = crate::board::active_approval(state).and_then(|index| {
        let kept = state.boards[index].clone();
        Some((index, serde_json::from_value::<FrozenBoard>(kept).ok()?))
    });
    let Some((index, mut approval)) = approval else {
        return;
    };
    if approval.lapsed.is_some() {
        crate::board::settle_board(state, before, doc, rev);
        return;
    }
    let Some(board) = doc.board.clone() else {
        return;
    };
    approval.copy = board;
    crate::new_look::ApprovedLook::outdate(&mut approval.look);
    approval.revisions.push(crate::board::RevisionLine {
        at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        rev: Some(rev),
        line: format!("the person's own change: {said}"),
    });
    if let Ok(approval) = serde_json::to_value(&approval) {
        state.boards[index] = approval;
    }
}
