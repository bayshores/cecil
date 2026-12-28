//! A shot's own effect: the edit ops the storyboard keeps with the shot (`ops`), run on the shot
//! the build made. So the storyboard plays the effect before anything of it is saved.

use std::future::Future;
use std::pin::Pin;

use cecil_schema::BoardShot;

use super::*;
use crate::AgentService;

/// A shot whose move has nothing to show yet, and the call that shows it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Unshown {
    pub n: usize,
    pub id: String,
    pub name: String,
    pub how: String,
}

fn ops_of(value: &Value) -> &[Value] {
    value["ops"].as_array().map_or(&[], Vec::as_slice)
}

pub(super) fn name_of(shot: &Value, n: usize) -> String {
    let own = shot["name"].as_str().or(shot["subject"]["what"].as_str());
    own.map_or(format!("Shot {n}"), str::to_string)
}

/// Names a layer the build added after its shot, so building again replaces it.
fn name_after_shot(layer: &mut cecil_schema::Layer, shot: &str) {
    if !layer.name.starts_with(BUILT_PREFIX) {
        layer.name = format!("{BUILT_PREFIX}{shot}-{}", layer.name);
    }
}

/// `after`, with the layers a shot's move added to `before` named after the shot.
pub(super) fn moved_layers_named(
    mut after: Document,
    before: &Document,
    scene_index: usize,
    shot: &Value,
) -> Document {
    let old: HashSet<&str> = (before.scenes[scene_index].layers.iter())
        .map(|layer| layer.id.as_str())
        .collect();
    for layer in &mut after.scenes[scene_index].layers {
        if !old.contains(layer.id.as_str()) {
            name_after_shot(layer, shot["id"].as_str().unwrap_or_default());
        }
    }
    after
}

/// Runs each shot's ops on the built scene, in shot order. Every layer they add is named after its
/// shot (`board-S2-<name>`), so building again replaces it. The storyboard and the length of the
/// video stay as they are. Boxed: an op may lead back to the build this is a part of.
pub(super) fn run<'a>(
    svc: &'a AgentService,
    built: Document,
    scene_index: usize,
    shots: &'a [Value],
    state: &'a cecil_store::AgentState,
) -> Pin<Box<dyn Future<Output = Result<Document, String>> + Send + 'a>> {
    Box::pin(async move {
        let mut next = built;
        let Some(scene) = next.scenes.get(scene_index) else {
            return Ok(next);
        };
        let (scene_id, duration, board) = (scene.id.clone(), scene.duration, next.board.clone());
        let mut made: Vec<(String, String)> = Vec::new();
        for (index, shot) in shots.iter().enumerate() {
            let ops = ops_of(shot);
            if ops.is_empty() {
                continue;
            }
            let n = index + 1;
            let refused = |why: &str| {
                format!(
                    "shot {n} (\"{}\"): its own effect was refused: {why} Fix it in that shot's ops.",
                    name_of(shot, n)
                )
            };
            let before: HashSet<String> = (next.scenes[scene_index].layers.iter())
                .map(|layer| layer.id.clone())
                .collect();
            let scenes = next.scenes.len();
            next = crate::try_clips::document_with(svc, &next, state, &scene_id, ops)
                .await
                .map_err(|why| refused(&why))?;
            if next.scenes.len() != scenes || next.scenes[scene_index].id != scene_id {
                return Err(refused("it may only change the scene its shot is in."));
            }
            let id = shot["id"].as_str().unwrap_or_default();
            let added = next.scenes[scene_index].layers.iter();
            made.extend(
                added
                    .filter(|layer| !before.contains(&layer.id))
                    .map(|layer| (layer.id.clone(), id.to_string())),
            );
        }
        let scene = &mut next.scenes[scene_index];
        scene.duration = duration;
        for layer in &mut scene.layers {
            if let Some((_, shot)) = made.iter().find(|(id, _)| *id == layer.id) {
                name_after_shot(layer, shot);
            }
        }
        next.board = board;
        Ok(next)
    })
}

/// Tries every effect of a changed storyboard on a copy, the ones of a shot's other versions too:
/// one that does not work refuses the storyboard before it is saved.
pub(super) async fn check(
    svc: &AgentService,
    doc: &Document,
    records: &[MediaRecord],
    state: &cecil_store::AgentState,
    fonts: &FontRegistry,
) -> Result<(), String> {
    let Some(board) = &doc.board else {
        return Ok(());
    };
    let has = crate::board_film::has_effect;
    if board.shots.iter().any(|shot| has(&shot.ops)) {
        build(svc, doc, records, state, fonts).await?;
    }
    for shot in &board.shots {
        for (alt, letter) in shot.alts.iter().zip(['B', 'C']) {
            if !has(&alt.ops) {
                continue;
            }
            let mut other = doc.clone();
            other.board = Some(
                crate::board_film::with_version(board, &shot.id, letter)
                    .map_err(|_| format!("shot {} has no version {letter}.", shot.id))?,
            );
            build(svc, &other, records, state, fonts)
                .await
                .map_err(|why| format!("version {letter}, {why}"))?;
        }
    }
    Ok(())
}

/// A shot's ops, and those of its other versions, after its start moved by `by` seconds. The
/// error is the op that cannot move with its shot.
pub(crate) fn move_effects(shot: &mut BoardShot, by: f64) -> Result<(), String> {
    let alts = shot.alts.iter_mut().map(|alt| &mut alt.ops);
    for ops in std::iter::once(&mut shot.ops).chain(alts).flatten() {
        *ops = scene_times::moved(ops, by)?;
    }
    Ok(())
}

/// A shot's own effect as it is from the shot's start: a shot that only moved in time has the same.
pub(crate) fn own_effect(shot: &BoardShot) -> Vec<Value> {
    let ops = shot.ops.as_deref().unwrap_or_default();
    scene_times::moved(ops, -shot.cue).unwrap_or_else(|_| ops.to_vec())
}

/// Why a storyboard with a shot moved in time is refused, for the agent.
pub(super) fn cannot_move(n: usize, op: &str) -> String {
    format!(
        "shot {n} moves in time, and {op} in its ops cannot move with it: send that shot's ops again for its new time."
    )
}

/// A shot sent again without its name or its ops keeps them while it shows the same thing: same
/// file, same move. An empty list takes the effect out.
pub(super) fn keep_name_and_ops(
    shots: &mut [Map<String, Value>],
    previous: &[Value],
) -> Result<(), String> {
    for (index, shot) in shots.iter_mut().enumerate() {
        let old = previous
            .iter()
            .find(|old| Some(&old["id"]) == shot.get("id"));
        if let Some(old) = old.filter(|old| {
            shot.get("media") == old.get("media") && shot.get("move") == old.get("move")
        }) {
            if !shot.contains_key("name") && old["name"].is_string() {
                shot.insert("name".into(), old["name"].clone());
            }
            if !shot.contains_key("ops") && !ops_of(old).is_empty() {
                let by = num(shot.get("cue")).unwrap_or(0.0) - old["cue"].as_f64().unwrap_or(0.0);
                let ops = scene_times::moved(ops_of(old), by);
                let ops = ops.map_err(|op| cannot_move(index + 1, &op))?;
                shot.insert("ops".into(), json!(ops));
            }
        }
        if (shot.get("ops").and_then(Value::as_array)).is_some_and(Vec::is_empty) {
            shot.remove("ops");
        }
    }
    Ok(())
}

/// `board {shot:"S2", ops:[...], name?}`: gives one saved shot its effect or its name; every other
/// shot stays, so the storyboard need not be sent again.
pub(super) fn set_shot(
    doc: &mut Document,
    op: &Value,
    notes: &mut Vec<String>,
) -> Result<(), String> {
    let mut board = saved_board(doc).ok_or(NO_BOARD)?;
    if let Some(extra) = (op.as_object().into_iter().flat_map(|op| op.keys()))
        .find(|key| !["type", "sceneId", "shot", "ops", "name"].contains(&key.as_str()))
    {
        return Err(format!(
            "board {{shot}} changes one shot's ops or name; {extra} needs the whole storyboard."
        ));
    }
    let shots = shots_of(&board);
    let ids: Vec<&str> = shots
        .iter()
        .filter_map(|shot| shot["id"].as_str())
        .collect();
    let index = (op["shot"].as_str())
        .and_then(|id| {
            ids.iter()
                .position(|own| own.eq_ignore_ascii_case(id.trim()))
        })
        .ok_or_else(|| format!("shot is the id of a shot: {}.", ids.join(", ")))?;
    if op["ops"].is_null() && op["name"].is_null() {
        return Err("board {shot} takes ops, name or both.".into());
    }
    let shot = &mut board["shots"][index];
    for key in ["ops", "name"] {
        if !op[key].is_null() {
            shot[key] = op[key].clone();
        }
    }
    if shot["ops"].as_array().is_some_and(Vec::is_empty)
        && let Some(shot) = shot.as_object_mut()
    {
        shot.remove("ops");
    }
    let rev = board["rev"].as_u64().unwrap_or(0) + 1;
    board["rev"] = json!(rev);
    let kept = kept_board(board)?;
    let count = kept.shots[index].ops.as_ref().map_or(0, Vec::len);
    notes.push(format!(
        "board r{rev}: shot {} (\"{}\") has {count} op(s) of its own, every other shot as it was",
        index + 1,
        kept.shots[index].plain_name(index + 1)
    ));
    doc.board = Some(kept);
    Ok(())
}
