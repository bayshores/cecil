//! Changes one saved shot, or one of its other versions, while the rest of the storyboard stays:
//! its effect, its name, and the color and place of its words.

use cecil_schema::{BoardAlt, BoardShot, BoardText};

use super::*;
use crate::AgentService;
use crate::board_film::{as_version, color, shown_by};

const KEYS: [&str; 8] = [
    "type", "sceneId", "shot", "version", "ops", "addOps", "text", "name",
];

/// `board {shot:"S2", version?, ops?, addOps?, text?, name?}`.
pub(super) fn set(doc: &mut Document, op: &Value, notes: &mut Vec<String>) -> Result<(), String> {
    let mut board = doc.board.clone().ok_or(NO_BOARD)?;
    let given = |key: &str| op.get(key).filter(|value| !value.is_null());
    if let Some(extra) = (op.as_object().into_iter().flat_map(|op| op.keys()))
        .find(|key| !KEYS.contains(&key.as_str()))
    {
        return Err(format!(
            "board {{shot}} changes one shot's ops, words (text) or name; {extra} needs the whole storyboard."
        ));
    }
    let ids: Vec<&str> = board.shots.iter().map(|shot| shot.id.as_str()).collect();
    let index = (op["shot"].as_str())
        .and_then(|id| {
            ids.iter()
                .position(|own| own.eq_ignore_ascii_case(id.trim()))
        })
        .ok_or_else(|| format!("shot is the id of a shot: {}.", ids.join(", ")))?;
    if !["ops", "addOps", "text", "name"]
        .iter()
        .any(|key| given(key).is_some())
    {
        return Err("board {shot} takes ops, addOps, text or name.".into());
    }
    let place = version_place(&board.shots[index], given("version"))?;
    let frame_height = main_scene(doc).map_or(1080.0, |index| doc.scenes[index].height);

    let shot = &mut board.shots[index];
    let mut now = match place {
        Some(place) => shown_by(shot, &shot.alts[place]),
        None => as_version(shot),
    };
    if let Some(name) = given("name") {
        now.name = Some(name.as_str().ok_or("name is words.")?.to_string());
    }
    for (key, kept) in [("ops", false), ("addOps", true)] {
        let Some(ops) = given(key) else { continue };
        let ops = ops
            .as_array()
            .ok_or_else(|| format!("{key} is a list of edit ops."))?;
        let own = now.ops.get_or_insert_default();
        if !kept {
            own.clear();
        }
        own.extend(ops.iter().cloned());
    }
    if let Some(change) = given("text") {
        place_words(now.text.as_mut(), change, frame_height)?;
    }
    let changed = (given("text").is_some(), given("addOps").is_some());
    let count = now.ops.as_ref().map_or(0, Vec::len);
    match place {
        Some(place) => {
            let alt = &mut shot.alts[place];
            alt.name = now.name;
            if given("text").is_some() {
                alt.text = now.text;
            }
            if given("ops").is_some() || given("addOps").is_some() {
                alt.ops = now.ops;
            }
        }
        None => {
            keep_versions(shot, changed);
            shot.name = now.name;
            shot.ops = now.ops.filter(|ops| !ops.is_empty());
            shot.text = now.text.unwrap_or_else(|| shot.text.clone());
        }
    }
    board.rev += 1;
    let rev = board.rev;
    let kept = kept_board(serde_json::to_value(board).map_err(|e| e.to_string())?)?;
    let version = given("version").and_then(Value::as_str).unwrap_or("A");
    notes.push(format!(
        "board r{rev}: shot {} (\"{}\"){} is changed ({count} ops of its own), every other shot as it was",
        index + 1,
        kept.shots[index].plain_name(index + 1),
        if place.is_some() {
            format!(" version {version}")
        } else {
            String::new()
        }
    ));
    doc.board = Some(kept);
    Ok(())
}

/// Which of the shot's other versions is meant; none for the shot as it is (A).
fn version_place(shot: &BoardShot, version: Option<&Value>) -> Result<Option<usize>, String> {
    let Some(version) = version else {
        return Ok(None);
    };
    let place = match version.as_str().map(str::trim) {
        Some("A" | "a") => return Ok(None),
        Some("B" | "b") => Some(0),
        Some("C" | "c") => Some(1),
        _ => None,
    };
    (place.filter(|place| *place < shot.alts.len()))
        .map(Some)
        .ok_or_else(|| {
            let has: Vec<&str> = ["A", "B", "C"][..=shot.alts.len().min(2)].to_vec();
            format!("shot {} has version {}.", shot.id, has.join(", "))
        })
}

/// The change is measured on the shot's own picture, so a version that had its words or effect
/// from the shot keeps what it had.
fn keep_versions(shot: &mut BoardShot, (words, effect): (bool, bool)) {
    let had: Vec<BoardAlt> = shot.alts.iter().map(|alt| shown_by(shot, alt)).collect();
    for (alt, had) in shot.alts.iter_mut().zip(had) {
        if words && alt.text.is_none() {
            alt.text = had.text;
        }
        if effect && alt.ops.is_none() {
            alt.ops = Some(had.ops.unwrap_or_default());
        }
    }
}

/// `text {line?, fill?, y?, size?}` on the words a shot has. `line`: 2 or 3 for one of `more`.
fn place_words(
    words: Option<&mut BoardText>,
    change: &Value,
    frame_height: f64,
) -> Result<(), String> {
    const RULE: &str = "text here is {line? (1 to 3), fill? (a hex color), y? (0 to 100, the center in % from the top), size?}; other words need the whole storyboard.";
    let Some(BoardText::Spec(words)) = words else {
        return Err("This shot has no words to change.".into());
    };
    let line = change.get("line").map_or(Some(1), Value::as_u64);
    let (fill, y, size) = match line {
        Some(1) => (&mut words.fill, &mut words.y, &mut words.size),
        Some(line @ 2..) => {
            let more = words.more.iter_mut().flatten().nth(line as usize - 2);
            let more = more.ok_or_else(|| format!("This shot has no text {line}."))?;
            (&mut more.fill, &mut more.y, &mut more.size)
        }
        _ => return Err(RULE.into()),
    };
    for (key, value) in change.as_object().ok_or(RULE)? {
        let number = value.as_f64();
        match key.as_str() {
            "line" => {}
            "fill" => *fill = value.as_str().and_then(long_hex).ok_or(RULE)?,
            "y" => *y = number.filter(|y| (0.0..=100.0).contains(y)).ok_or(RULE)?,
            "size" => {
                let given = number.filter(|size| *size > 0.0 && *size <= 2000.0);
                *size = resolve_text_size(given.ok_or(RULE)?, frame_height);
            }
            _ => return Err(RULE.into()),
        }
    }
    Ok(())
}

/// Words sent without a color get the one that reads on what is behind them.
pub(super) async fn color_words(
    svc: &AgentService,
    before: &Document,
    next: &mut Document,
    op: &Value,
    state: &AgentState,
    notes: &mut Vec<String>,
) {
    let Some(mut board) = next.board.clone() else {
        return;
    };
    let sent = shots_of(op);
    let without = |text: &Value| !text.is_null() && text["fill"].is_null();
    let mut open: HashSet<(usize, char)> = HashSet::new();
    for (index, shot) in sent.iter().enumerate().take(board.shots.len()) {
        let own = without(&shot["text"]);
        if own {
            open.insert((index, 'A'));
        }
        for (alt, letter) in shot["alts"]
            .as_array()
            .into_iter()
            .flatten()
            .zip(['B', 'C'])
        {
            let text = &alt["text"];
            if without(text) || (text.is_null() && own) {
                open.insert((index, letter));
            }
        }
    }
    color(svc, next, state, &mut board, &open).await;
    // Sent again as it was, it is the same storyboard once its words have their color.
    let same = before.board.as_ref().filter(|old| {
        let rev = board.rev;
        board.rev = old.rev;
        let same = board == **old;
        board.rev = rev;
        same
    });
    if let Some(old) = same {
        *notes = vec![format!("board r{}: no change", old.rev)];
    }
    next.board = Some(same.cloned().unwrap_or(board));
}
