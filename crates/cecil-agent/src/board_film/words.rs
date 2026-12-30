//! Whether the person can read the storyboard's words. They are measured on the picture behind
//! them, in the video the person watches and in the other versions of its shots.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use cecil_quality::{
    CheckContext, CheckOptions, CheckViewOptions, DARKER, Finding, FixSpec, Severity, check_scene,
    create_check_view, darker_effects, words_in_colors,
};
use cecil_render_gpu::GpuFrameProvider;
use cecil_schema::{Board, BoardText, BoardTextSpec, Document, Layer, LayerType, Paint, Scene};
use cecil_store::AgentState;
use serde_json::{Map, Value, json};

use super::{LETTERS, fit_clip, shot_of_layer, shown_by, with_version, words_of};
use crate::board_op::{DARK_WORDS, LIGHT_WORDS};
use crate::numbers::round;
use crate::refusal::Refusal;
use crate::stage_media::StageMedia;
use crate::{AgentError, AgentService};

/// How many storyboards are kept as read.
const MOST_KEPT: usize = 16;
/// How many texts one refusal names.
const MOST_NAMED: usize = 6;

/// The storyboards read last, by project and revision, the oldest out first.
#[derive(Default)]
pub(crate) struct ReadBoards(Mutex<VecDeque<ReadBoard>>);
type ReadBoard = (String, u64, Arc<Vec<Unreadable>>);

/// A text the person could not read, and the op that changes that. No op: `how` says what to do.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Unreadable {
    pub shot: String,
    /// The shot and its version, and what was measured: `2 "Open sea" (S2), version B: ...`.
    line: String,
    how: String,
    op: Option<Value>,
}

/// A storyboard built with some shots in one of their versions, and those shots.
struct Shown {
    letter: char,
    shots: Vec<usize>,
    document: Arc<Document>,
}

/// The texts of the storyboard, and of its other versions, that cannot be read on the picture
/// behind them. Kept by project revision. Empty where no graphics adapter can draw them.
pub(crate) async fn unreadable(
    svc: &AgentService,
    project_id: &str,
) -> Result<Arc<Vec<Unreadable>>, AgentError> {
    let Some(film) = super::board_film(svc, project_id).await? else {
        return Ok(Arc::default());
    };
    let is_it = |kept: &&ReadBoard| kept.0 == project_id && kept.1 == film.rev;
    if let Ok(kept) = svc.read_boards.0.lock()
        && let Some(kept) = kept.iter().find(is_it)
    {
        return Ok(Arc::clone(&kept.2));
    }
    let Some(board) = film.document.board.clone() else {
        return Ok(Arc::default());
    };
    let state = svc.agent_state().read(project_id).await?;
    let mut shown = vec![Shown {
        letter: 'A',
        shots: (0..board.shots.len()).collect(),
        document: Arc::clone(&film.document),
    }];
    shown.extend(other_versions(svc, &film.document, &state, &board, |_, _| true).await);
    let read = on_frames(svc, shown, move |frames| frames.unreadable(&board)).await;
    let found = Arc::new(read);
    if let Ok(mut kept) = svc.read_boards.0.lock() {
        kept.retain(|kept| !is_it(&kept));
        while kept.len() >= MOST_KEPT {
            kept.pop_front();
        }
        kept.push_back((project_id.to_string(), film.rev, Arc::clone(&found)));
    }
    Ok(found)
}

/// The refusal of a storyboard with words that cannot be read, with the call that repairs them.
pub(super) fn words_needed(found: &[Unreadable]) -> Option<Refusal> {
    if found.is_empty() {
        return None;
    }
    let named = &found[..found.len().min(MOST_NAMED)];
    let lines: Vec<String> = (named.iter())
        .map(|text| format!("shot {} {}", text.line, text.how))
        .collect();
    let more = match found.len() - named.len() {
        0 => String::new(),
        more => format!(" ({more} more after these.)"),
    };
    let mut ops: Vec<Value> = Vec::new();
    let mut darkened: Vec<Value> = Vec::new();
    for op in named.iter().filter_map(|text| text.op.clone()) {
        ops.extend(without_repeats(op, &mut darkened));
    }
    let send = if ops.is_empty() {
        String::new()
    } else {
        format!(" Send: edit {{ops:{}}}, then ask again.", json!(ops))
    };
    let mut ids: Vec<&str> = Vec::new();
    for text in found {
        if !ids.contains(&text.shot.as_str()) {
            ids.push(&text.shot);
        }
    }
    let message = format!(
        "board refused: the person could not read all the words. {}{more}{send}",
        lines.join(" \u{b7} ")
    );
    let refused = Refusal::new("words_unreadable", message).with("shots", json!(ids));
    Some(if ops.is_empty() {
        refused
    } else {
        refused.with("fix", json!(ops))
    })
}

/// Two texts over one clip ask for the same darker picture: it is made once.
fn without_repeats(mut op: Value, darkened: &mut Vec<Value>) -> Option<Value> {
    let version = op["version"].clone();
    if let Some(adds) = op.get_mut("addOps").and_then(Value::as_array_mut) {
        adds.retain(|add| {
            let this = json!([version, add]);
            let new = !darkened.contains(&this);
            if new {
                darkened.push(this);
            }
            new
        });
        if adds.is_empty() {
            op.as_object_mut()?.remove("addOps");
        }
    }
    let says = !op["text"].is_null() || !op["addOps"].is_null();
    says.then_some(op)
}

/// True for an op that only darkens a shot behind its words: nothing the person would call an
/// effect.
pub(super) fn only_darkens(op: &Value) -> bool {
    op["animation"]["name"] == DARKER
}

/// Gives the words the agent chose no color for (`open`: the shot and its version) the one of
/// cecil's two that reads on what is behind them while they show. A color that reads stays.
pub(crate) async fn color(
    svc: &AgentService,
    doc: &Document,
    state: &AgentState,
    board: &mut Board,
    open: &HashSet<(usize, char)>,
) {
    let first: Vec<usize> = (0..board.shots.len())
        .filter(|index| {
            open.contains(&(*index, 'A')) && !words_of(&board.shots[*index].text).is_empty()
        })
        .collect();
    let mut shown = Vec::new();
    if !first.is_empty()
        && let Ok(film) = crate::board_op::film(svc, doc, state, board).await
    {
        shown.push(Shown {
            letter: 'A',
            shots: first,
            document: Arc::new(film.reached.document),
        });
    }
    let asked = |index: usize, letter: char| open.contains(&(index, letter));
    shown.extend(other_versions(svc, doc, state, board, asked).await);
    if shown.is_empty() {
        return;
    }
    let same = board.clone();
    let picked = on_frames(svc, shown, move |frames| frames.colors(&same)).await;
    // The shots first: a version without words of its own has the shot's.
    for (index, letter, fill) in picked {
        let shot = &mut board.shots[index];
        if letter == 'A' {
            recolor(&mut shot.text, &fill);
            continue;
        }
        let place = LETTERS[1..].iter().position(|own| *own == letter);
        let Some(place) = place.filter(|place| *place < shot.alts.len()) else {
            continue;
        };
        let mut text = shown_by(shot, &shot.alts[place]).text;
        if text.as_mut().is_some_and(|text| recolor(text, &fill)) {
            shot.alts[place].text = text;
        }
    }
}

/// True when the words had another color.
fn recolor(text: &mut BoardText, fill: &str) -> bool {
    let BoardText::Spec(text) = text else {
        return false;
    };
    let old = std::mem::replace(&mut text.fill, fill.to_string());
    for line in text.more.iter_mut().flatten() {
        if line.fill == old {
            line.fill = fill.to_string();
        }
    }
    old != fill
}

/// The storyboard with its shots in version B, then in C: all of them in one video each, as shots
/// do not share time. Only the shots with words that `asked` names.
async fn other_versions(
    svc: &AgentService,
    doc: &Document,
    state: &AgentState,
    board: &Board,
    asked: impl Fn(usize, char) -> bool,
) -> Vec<Shown> {
    let mut found = Vec::new();
    for (place, &letter) in LETTERS[1..].iter().enumerate() {
        let has_words = |index: &usize| {
            let shot = &board.shots[*index];
            let alt = shot.alts.get(place).map(|alt| shown_by(shot, alt));
            asked(*index, letter)
                && (alt.and_then(|alt| alt.text)).is_some_and(|text| !words_of(&text).is_empty())
        };
        let shots: Vec<usize> = (0..board.shots.len()).filter(has_words).collect();
        if let Some(all) = with_letter(svc, doc, state, board, &shots, letter).await {
            found.push(all);
            continue;
        }
        // One that cannot be shown takes only itself out.
        for index in shots {
            found.extend(with_letter(svc, doc, state, board, &[index], letter).await);
        }
    }
    found
}

async fn with_letter(
    svc: &AgentService,
    doc: &Document,
    state: &AgentState,
    board: &Board,
    shots: &[usize],
    letter: char,
) -> Option<Shown> {
    if shots.is_empty() {
        return None;
    }
    let mut other = board.clone();
    for &index in shots {
        let id = &board.shots[index].id;
        other = with_version(&other, id, letter).ok()?;
        fit_clip(svc, &mut other, id).ok()?;
    }
    let film = Box::pin(crate::board_op::film(svc, doc, state, &other)).await;
    Some(Shown {
        letter,
        shots: shots.to_vec(),
        document: Arc::new(film.ok()?.reached.document),
    })
}

/// Reads each of `shown` on its own frames, away from the threads that answer calls.
async fn on_frames<T: Send + 'static>(
    svc: &AgentService,
    shown: Vec<Shown>,
    read: impl Fn(&Frames<'_>) -> Vec<T> + Send + Sync + 'static,
) -> Vec<T> {
    let media = Arc::new(StageMedia::new(svc.media()));
    let fonts = svc.base_fonts();
    let all = tokio::task::spawn_blocking(move || {
        crate::shot_fix_ops::on_big_stack(|| {
            let mut found = Vec::new();
            for shown in &shown {
                let Some(scene) = shown.document.scenes.iter().find(|s| !s.is_component) else {
                    continue;
                };
                let Ok(compositor) = media.compositor(&shown.document) else {
                    break;
                };
                let document = (*shown.document).clone();
                let provider = GpuFrameProvider::with_compositor(document, compositor)
                    .with_external(Arc::clone(&media) as _);
                let mut fonts = fonts.clone();
                media.register_fonts(&mut fonts, &shown.document);
                let frames = Frames {
                    shown,
                    scene,
                    provider,
                    fonts,
                };
                found.extend(read(&frames));
            }
            found
        })
    });
    all.await.unwrap_or_default()
}

struct Frames<'a> {
    shown: &'a Shown,
    scene: &'a Scene,
    provider: GpuFrameProvider,
    fonts: cecil_text::FontRegistry,
}

/// One text layer of a shot. `line`: which of the shot's texts it is; none for a text the shot's
/// own ops made or changed.
struct Words<'a> {
    index: usize,
    layer: &'a Layer,
    line: Option<usize>,
}

impl Frames<'_> {
    /// The text layers of the shots that are read here, by layer id.
    fn words<'a>(&'a self, board: &Board) -> BTreeMap<&'a str, Words<'a>> {
        let words = |layer: &'a Layer| {
            let (index, rest) = shot_of_layer(Some(board), &layer.name)?;
            let index = index.filter(|index| self.shown.shots.contains(index))?;
            let line = match rest.strip_prefix("text").unwrap_or(rest) {
                "" => Some(0),
                rest => (rest.strip_prefix('-').unwrap_or(rest).parse::<usize>().ok())
                    .and_then(|n| n.checked_sub(1)),
            };
            Some((layer.id.as_str(), Words { index, layer, line }))
        };
        (self.scene.layers.iter())
            .filter(|layer| layer.layer_type == LayerType::Text)
            .filter_map(words)
            .collect()
    }

    fn context<'c>(&'c self, layers: &'c HashSet<String>) -> CheckContext<'c> {
        CheckContext {
            fonts: Some(&self.fonts),
            frame_provider: Some(&self.provider),
            storyboard_words: Some(layers),
            ..CheckContext::new()
        }
    }

    /// The color each shot's words get: `(shot, version, color)`.
    fn colors(&self, board: &Board) -> Vec<(usize, char, String)> {
        let words = self.words(board);
        let lines = words.iter().filter(|(_, words)| words.line.is_some());
        let layers: HashSet<String> = lines.map(|(id, _)| id.to_string()).collect();
        let options = CheckViewOptions {
            fonts: Some(&self.fonts),
            ..CheckViewOptions::default()
        };
        let Ok(view) = create_check_view(&self.shown.document, &self.scene.id, &options) else {
            return Vec::new();
        };
        let frames = cecil_quality::CachedFrameProvider::new(&self.provider);
        let both = [LIGHT_WORDS, DARK_WORDS];
        // The lowest share of the contrast it needs, of light words and of dark ones.
        let mut shots: BTreeMap<usize, [f64; 2]> = BTreeMap::new();
        for read in words_in_colors(&view, &self.context(&layers), &frames, &both) {
            let Some(words) = words.get(read.layer.as_str()) else {
                continue;
            };
            let lowest = shots.entry(words.index).or_insert([f64::INFINITY; 2]);
            for (lowest, ratio) in lowest.iter_mut().zip(&read.ratios) {
                *lowest = lowest.min(ratio / read.required);
            }
        }
        let pick = |(index, [light, dark]): (usize, [f64; 2])| {
            let now = spec_of(board, index, self.shown.letter)?.fill;
            let (own, other, turned) = if now == DARK_WORDS {
                (dark, light, LIGHT_WORDS)
            } else {
                (light, dark, DARK_WORDS)
            };
            let keeps = own >= 1.0 || own >= other;
            let fill = if keeps { now } else { turned.to_string() };
            Some((index, self.shown.letter, fill))
        };
        shots.into_iter().filter_map(pick).collect()
    }

    fn unreadable(&self, board: &Board) -> Vec<Unreadable> {
        let words = self.words(board);
        let layers: HashSet<String> = words.keys().map(|id| id.to_string()).collect();
        if layers.is_empty() {
            return Vec::new();
        }
        let options = CheckOptions {
            codes: Some(vec!["contrast".to_string()]),
            ..CheckOptions::full()
        };
        let context = self.context(&layers);
        let report = check_scene(&self.shown.document, self.scene, &options, &context);
        let findings = report.map(|report| report.findings).unwrap_or_default();
        (findings.iter())
            .filter(|finding| finding.severity == Severity::Error)
            .filter_map(|finding| {
                let words = words.get(finding.item_id.as_deref()?)?;
                Some(self.told(board, words, finding))
            })
            .collect()
    }

    fn told(&self, board: &Board, words: &Words<'_>, finding: &Finding) -> Unreadable {
        let (index, letter) = (words.index, self.shown.letter);
        let shot = &board.shots[index];
        let version = match letter {
            'A' => String::new(),
            letter => format!(", version {letter}"),
        };
        let line = format!(
            "{} \"{}\" ({}){version}: {}",
            index + 1,
            shot.plain_name(index + 1),
            shot.id,
            finding.message
        );
        let mut repair = Repair::default();
        if let Some(fix) = &finding.fix {
            self.repair(fix, words, &mut repair);
        }
        let spec = spec_of(board, index, letter);
        let own = words.line.is_none_or(|line| {
            let said = spec.as_ref().and_then(|spec| match line {
                0 => Some(&spec.fill),
                line => spec.more.as_ref()?.get(line - 1).map(|more| &more.fill),
            });
            let has = |fill: &String| matches!(&words.layer.fill, Paint::Solid(color) if color.eq_ignore_ascii_case(fill));
            !said.is_some_and(has)
        });
        let (how, op) = repair.told(&shot.id, letter, words.line.filter(|_| !own));
        Unreadable {
            shot: shot.id.clone(),
            line,
            how,
            op,
        }
    }

    /// What `fix` says about the layers of the build, as fields of the storyboard.
    fn repair(&self, fix: &FixSpec, words: &Words<'_>, repair: &mut Repair) {
        match fix {
            FixSpec::Item { properties, .. } => {
                repair.fill = (properties.get("fill").and_then(Value::as_str)).map(str::to_string);
            }
            FixSpec::Move { dy, .. } => {
                let middle = words.layer.y + dy + words.layer.height / 2.0;
                repair.y = Some(round(middle / self.scene.height * 100.0, 1));
            }
            FixSpec::Darken { shots, .. } => {
                for shot in shots {
                    let layer = self.scene.layers.iter().find(|l| l.id == shot.item_id);
                    let Some(layer) = layer else { continue };
                    repair.darker.extend(darker_effects(shot).into_iter().map(
                        |effect| json!({ "op": "add_animation", "layer": layer.name, "animation": effect }),
                    ));
                }
            }
            FixSpec::Group { changes, .. } => {
                for change in changes {
                    self.repair(change, words, repair);
                }
            }
            FixSpec::Hint { text, .. } => {
                // The moment of the clip is the shot's `in` here.
                repair.by_hand = text.replace("(mediaOffset)", "(in)");
            }
            _ => {}
        }
    }
}

/// The words of a shot in one of its versions.
fn spec_of(board: &Board, index: usize, letter: char) -> Option<BoardTextSpec> {
    let shot = board.shots.get(index)?;
    let place = LETTERS[1..].iter().position(|own| *own == letter);
    let text = match place {
        Some(place) => shown_by(shot, shot.alts.get(place)?).text?,
        None => shot.text.clone(),
    };
    match text {
        BoardText::Spec(spec) => Some(spec),
        BoardText::None(_) => None,
    }
}

/// What makes a text readable: another color, another place, a darker shot.
#[derive(Default)]
struct Repair {
    fill: Option<String>,
    y: Option<f64>,
    darker: Vec<Value>,
    /// What to do when nothing cecil can send makes the words readable.
    by_hand: String,
}

impl Repair {
    /// The repair in words, and the op that makes it. `line`: which of the shot's own texts it is
    /// about; none for a text its ops made, which only they can change.
    fn told(self, shot: &str, letter: char, line: Option<usize>) -> (String, Option<Value>) {
        let color = self.fill.as_deref();
        let how = match (color, self.y, self.darker.is_empty()) {
            (color, _, false) => {
                let color = color.map_or(String::new(), |fill| format!(" and words in {fill}"));
                format!(
                    "Neither light nor dark words read anywhere on this picture: a darker shot behind them{color} does it."
                )
            }
            (Some(fill), None, _) => format!("In {fill} they read where they are."),
            (color, Some(y), _) => {
                let color = color.map_or(String::new(), |fill| format!(" in {fill}"));
                format!("Neither light nor dark words read there: at y {y}{color} they do.")
            }
            (None, None, _) => return (self.by_hand, None),
        };
        let mut op = json!({ "op": "board", "shot": shot });
        if letter != 'A' {
            op["version"] = json!(letter.to_string());
        }
        let mut text = Map::new();
        if let Some(fill) = &self.fill {
            text.insert("fill".into(), json!(fill));
        }
        if let Some(y) = self.y {
            text.insert("y".into(), json!(y));
        }
        if !text.is_empty() {
            let Some(line) = line else {
                let how = format!("{how} The shot's ops make this text: change it there.");
                return (how, None);
            };
            if line > 0 {
                text.insert("line".into(), json!(line + 1));
            }
            op["text"] = Value::Object(text);
        }
        if !self.darker.is_empty() {
            op["addOps"] = json!(self.darker);
        }
        (how, Some(op))
    }
}
