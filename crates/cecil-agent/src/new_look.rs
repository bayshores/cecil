//! A look the approved storyboard did not have. After a person approved the storyboard, an agent's
//! edit that adds a box behind words, an effect, another font, new words and the like is saved, and
//! one question waits in cecil: keep it, leave it out, or try another. The question is a round of
//! kind `look` in `state.stops`. Edits go on while it waits; a final render does not.
//!
//! The first edit after the approval builds the storyboard's film once and keeps what it looks like
//! on the approval (`FrozenBoard::look`). Every later edit only compares with that (`seen.rs`).

use cecil_schema::{BoardShot, DashboardSettings, Document};
use cecil_store::AgentState;
use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::AgentService;
use crate::board::FrozenBoard;
use crate::numbers::clock;
use crate::refusal::Refusal;
use crate::stops::{NO_PERSON_STATUS, StopStatus};
use crate::types::{AgentError, CallerContext, ToolResponse};

mod seen;
mod shapes;
mod take_out;

use seen::{FilmLook, Look, Part, Seen};
use take_out::Undo;

/// The kind of the question's round in `state.stops`.
pub const KIND: &str = "look";
/// New words are named one by one up to this many.
const WORDS_NAMED: usize = 2;
/// The question names this many things, then counts the rest.
const NAMED: usize = 5;

/// What the film of an approved storyboard looks like.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ApprovedLook {
    Known(FilmLook),
    /// The film could not be built, and why: nothing is compared.
    NotBuilt(String),
    /// The person changed the storyboard after their yes: all they approved up to then. The next
    /// edit adds the film as it is now.
    Before(Vec<Look>),
}

impl ApprovedLook {
    /// After the person's own change of the storyboard: what was approved stays approved.
    pub(crate) fn outdate(look: &mut Option<Self>) {
        *look = match look.take() {
            Some(Self::Known(look)) => Some(Self::Before(look.all().cloned().collect())),
            Some(Self::NotBuilt(_)) => None,
            other => other,
        };
    }
}

/// The person's answer to the question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookAnswer {
    /// It joins the approved look.
    Keep,
    /// cecil takes it out again.
    LeaveOut,
    /// The same, and the agent makes something else.
    TryAnother,
}

impl LookAnswer {
    const fn read_as(self) -> &'static str {
        match self {
            Self::Keep => "keep",
            Self::LeaveOut => "leave out",
            Self::TryAnother => "try another",
        }
    }

    /// How an agent read a chat reply, also in the words of the other stops.
    fn of_reply(read_as: &str) -> Option<Self> {
        match read_as {
            "keep" | "approve" | "approve with notes" => Some(Self::Keep),
            "leave out" | "leave it out" => Some(Self::LeaveOut),
            "try another" | "redo" => Some(Self::TryAnother),
            _ => None,
        }
    }

    /// The same from the buttons every stop has.
    pub(crate) fn of_decision(decision: crate::stops::StopDecision, words: &str) -> Self {
        match decision {
            crate::stops::StopDecision::Reject if words.trim().is_empty() => Self::LeaveOut,
            crate::stops::StopDecision::Reject => Self::TryAnother,
            _ => Self::Keep,
        }
    }
}

/// The question that waits for the person, if one does.
pub fn waiting(state: &AgentState) -> Option<&Value> {
    let mut rounds = state.stops.iter().rev();
    rounds.find(|round| round["kind"] == KIND && crate::stops::is_waiting(round))
}

/// The approval a person gave the storyboard, while it stands: its place in `state.boards`.
fn standing(state: &AgentState) -> Option<usize> {
    let index = crate::board::active_approval(state)?;
    let entry = &state.boards[index];
    let by_person = matches!(entry["by"].as_str(), Some("chat" | "dashboard"))
        && entry["read_as"] != crate::stop_answer::NO_PERSON;
    (by_person && entry["lapsed"].is_null()).then_some(index)
}

/// True when the person changed the storyboard since the look was read off it.
fn outdated(entry: &Value) -> bool {
    entry["look"].get("before").is_some()
}

/// The look of the standing approval, and its place in `state.boards`.
fn approved(state: &AgentState) -> Option<(usize, FilmLook)> {
    let index = standing(state)?;
    let look = ApprovedLook::deserialize(&state.boards[index]["look"]).ok()?;
    match look {
        ApprovedLook::Known(look) => Some((index, look)),
        ApprovedLook::Before(kept) => Some((index, FilmLook { film: vec![], kept })),
        ApprovedLook::NotBuilt(_) => None,
    }
}

/// True while a new look has to be asked about: the storyboard itself would be.
fn asks(state: &AgentState, settings: &DashboardSettings) -> bool {
    !crate::stops::stop_rule(state, settings, "board").1
}

/// What the film of the storyboard a person approved looks like, with that approval's stop, when no
/// edit kept it yet. `doc` is the video before the edit. It is built here once for each approval.
pub(crate) async fn film_of_approval(
    svc: &AgentService,
    state: &AgentState,
    doc: &Document,
) -> Option<(String, ApprovedLook)> {
    let index = standing(state)?;
    let entry = &state.boards[index];
    if !entry["look"].is_null() && !outdated(entry) {
        return None;
    }
    let frozen: FrozenBoard = serde_json::from_value(entry.clone()).ok()?;
    // The film is built into the video as it is: what they never approved there is not part of it.
    let mut never = Vec::new();
    let kept = if let Some(ApprovedLook::Before(kept)) = frozen.look {
        let look = FilmLook { film: vec![], kept };
        never.extend(look.news(doc).into_iter().map(|seen| seen.look));
        look.kept
    } else {
        // What they kept under an earlier approval of this video stays kept.
        let mut earlier = state.boards[..index].iter().rev();
        let look = earlier.find_map(|entry| match ApprovedLook::deserialize(&entry["look"]) {
            Ok(ApprovedLook::Known(look)) => Some(look.kept),
            Ok(ApprovedLook::Before(kept)) => Some(kept),
            _ => None,
        });
        look.unwrap_or_default()
    };
    let look = match Box::pin(crate::board_film::film_document(
        svc,
        doc,
        state,
        &frozen.copy,
    ))
    .await
    {
        Ok(film) => {
            let mut look = FilmLook::of(&film, kept);
            look.film.retain(|own| !never.contains(own));
            ApprovedLook::Known(look)
        }
        Err(why) => ApprovedLook::NotBuilt(why),
    };
    Some((frozen.stop, look))
}

/// Keeps the film's look on its approval.
pub(crate) fn remember_film(state: &mut AgentState, film: Option<(String, ApprovedLook)>) {
    let Some((stop, look)) = film else { return };
    let mut entries = state.boards.iter_mut().rev();
    if let Some(entry) = entries.find(|entry| entry["stop"] == stop.as_str()) {
        entry["look"] = json!(look);
    }
}

fn keep(state: &mut AgentState, (index, mut look): (usize, FilmLook), seen: Vec<Seen>) {
    if !seen.is_empty() {
        look.keep(seen);
        let entry = &mut state.boards[index];
        entry["look"] = json!(if outdated(entry) {
            ApprovedLook::Before(look.all().cloned().collect())
        } else {
            ApprovedLook::Known(look)
        });
    }
}

/// A change to the video, as it was saved.
pub(crate) struct Change<'a> {
    pub before: &'a Document,
    pub after: &'a Document,
    pub rev: u64,
    /// The person's own change, or a fix cecil makes itself: what it adds needs no question.
    pub trusted: bool,
}

/// After a change was saved: asks about a look the approved film does not have, adds it to the
/// question that waits, or closes that question when nothing of it is left. Returns the question
/// when this change asked it or changed it.
pub(crate) fn settle(
    state: &mut AgentState,
    settings: &DashboardSettings,
    change: &Change<'_>,
) -> Option<Value> {
    let open = |round: &Value| round["kind"] == KIND && crate::stops::is_waiting(round);
    let round = state.stops.iter().rposition(open);
    let Some((index, mut look)) = approved(state) else {
        if let Some(round) = round {
            close(&mut state.stops[round], StopStatus::Lapsed);
        }
        return None;
    };
    let mut news = look.news(change.after);
    if change.trusted && !news.is_empty() {
        let had = look.news(change.before);
        // A shape is still the agent's one after the person moved it.
        let same = |own: &Seen, seen: &Seen| {
            own.look == seen.look
                || ((&own.scene, &own.layer, &own.part) == (&seen.scene, &seen.layer, &seen.part)
                    && own.look.shape().is_some()
                    && seen.look.shape().is_some())
        };
        let (old, added): (Vec<Seen>, Vec<Seen>) =
            (news.into_iter()).partition(|seen| had.iter().any(|own| same(own, seen)));
        keep(state, (index, look.clone()), added.clone());
        look.keep(added);
        news = old;
        // Nothing to ask of a person about their own change.
        round?;
    }
    if news.is_empty() {
        if let Some(round) = round {
            close(&mut state.stops[round], StopStatus::Lapsed);
        }
        return None;
    }
    let shots = shots_of(&state.boards[index]);
    // The person sees every shot's final take in the rough cut.
    let mut stops = crate::order::open_stops(state, settings, change.after).into_iter();
    if stops.any(|(kind, _)| kind == "rough") {
        news.retain(|seen| !final_take(seen, &shots, change.after));
        if news.is_empty() {
            if let Some(round) = round {
                close(&mut state.stops[round], StopStatus::Lapsed);
            }
            return None;
        }
    }
    // The next edit builds the film again: until then nothing new is asked.
    if outdated(&state.boards[index]) {
        return None;
    }
    if !asks(state, settings) {
        if let Some(round) = round {
            close(&mut state.stops[round], StopStatus::Allowed);
        }
        keep(state, (index, look), news);
        return None;
    }
    let undos = undos(&news, change, &look, round.map(|round| &state.stops[round]));
    let items = items(&news, &shots);
    if let Some(round) = round {
        let stored = &mut state.stops[round];
        stored["undo"] = json!(undos);
        if stored["items"] == json!(items) {
            return None;
        }
    }
    let at = now_iso();
    let ask = question(&items);
    let index_of_round = round.unwrap_or_else(|| {
        let id = format!("C{}", state.next_stop.max(1));
        crate::stops::push_round(
            state,
            json!({ "id": id, "kind": KIND, "status": StopStatus::Waiting, "undo": undos }),
        )
    });
    let stored = &mut state.stops[index_of_round];
    stored["items"] = json!(items);
    stored["ask"] = json!(ask);
    stored["askedAt"] = json!(at);
    stored["rev"] = json!(change.rev);
    let mut asked = json!({ "id": stored["id"], "ask": ask, "items": items });
    // Nobody can answer this job: it goes on, on record as not seen.
    if crate::nobody::words(state).is_some() {
        pass_unseen(state, change.after);
        asked["status"] = json!(NO_PERSON_STATUS);
    } else {
        asked["status"] = json!("waiting_for_you");
    }
    Some(asked)
}

fn shots_of(entry: &Value) -> Vec<BoardShot> {
    serde_json::from_value(entry["copy"]["shots"].clone()).unwrap_or_default()
}

/// The approved shot a moment of the video is in.
fn shot_at(shots: &[BoardShot], at: f64) -> Option<&BoardShot> {
    let mut shots = shots.iter();
    shots.find(|shot| (shot.cue..shot.cue + shot.dur).contains(&at))
}

/// A picture, a clip or a drawing where an approved shot was, whose own picture is gone: that shot
/// as it was finally filmed or drawn.
fn final_take(seen: &Seen, shots: &[BoardShot], doc: &Document) -> bool {
    let picture = match seen.look {
        Look::Media(_) => true,
        Look::Program(_) => seen.part == Part::Layer,
        _ => false,
    };
    let Some(shot) = shot_at(shots, (seen.from + seen.to) / 2.0).filter(|_| picture) else {
        return false;
    };
    let own = |other: &Seen| {
        matches!(&other.look, Look::Media(file) if *file == shot.media)
            && other.from < seen.to
            && other.to > seen.from
    };
    shot.media != "none" && !seen::looks(doc).iter().any(own)
}

/// A later stop is asked: it shows all there is in the video, so the question that waits is over.
pub(crate) fn seen_in_stop(state: &mut AgentState) {
    let open = |round: &&mut Value| round["kind"] == KIND && crate::stops::is_waiting(round);
    if let Some(round) = state.stops.iter_mut().rev().find(open) {
        close(round, StopStatus::Lapsed);
    }
}

fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn close(round: &mut Value, status: StopStatus) {
    round["status"] = json!(status);
    let at = now_iso();
    match status {
        StopStatus::Lapsed => round["lapsedAt"] = json!(at),
        StopStatus::Allowed => {
            round["allowedBy"] = json!(crate::stops::BY_SWITCH);
            round["allowedAt"] = json!(at);
        }
        _ => round["answeredAt"] = json!(at),
    }
    if let Some(round) = round.as_object_mut() {
        round.remove("undo");
    }
}

/// How each new look goes out again. One the waiting question already has keeps the way out it was
/// asked with: the video before a later edit already had it.
fn undos(news: &[Seen], change: &Change<'_>, look: &FilmLook, round: Option<&Value>) -> Vec<Undo> {
    let kept: Vec<Undo> = round
        .and_then(|round| serde_json::from_value(round["undo"].clone()).ok())
        .unwrap_or_default();
    let mut undos: Vec<Undo> = Vec::new();
    for seen in news {
        let same = |undo: &&Undo| {
            undo.scene == seen.scene && undo.layer == seen.layer && undo.part == seen.part
        };
        if undos.iter().any(|undo| same(&undo)) {
            continue;
        }
        let known = kept.iter().find(same).cloned();
        undos
            .push(known.unwrap_or_else(|| take_out::undo(seen, change.before, change.after, look)));
    }
    undos
}

/// One line of the question.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    layer_ids: Vec<String>,
    name: String,
    /// The approved shot it is first seen in, as the storyboard calls it.
    #[serde(skip_serializing_if = "Option::is_none")]
    shot: Option<String>,
    from: f64,
    to: f64,
}

/// The new looks as a person reads them: the same thing in several places is one line, and what
/// comes with new words or with a transition is not named on its own.
fn items(news: &[Seen], shots: &[BoardShot]) -> Vec<Item> {
    let owns = |layer: &str, of: fn(&Look) -> bool| {
        (news.iter()).any(|seen| seen.layer == layer && of(&seen.look))
    };
    let words = |look: &Look| matches!(look, Look::Words { .. });
    // New words, a new picture or clip and a change between shots say it all by themselves.
    let whole = |look: &Look| {
        matches!(
            look,
            Look::Words { .. } | Look::Media(_) | Look::Transition(_)
        )
    };
    let mut named: Vec<&Seen> = (news.iter())
        .filter(|seen| match seen.look {
            Look::Words { .. } | Look::Media(_) | Look::Transition(_) => true,
            Look::Shape(_) | Look::Ground(_) | Look::Font(_) | Look::Color(_) => {
                !owns(&seen.layer, words)
            }
            _ => !owns(&seen.layer, whole),
        })
        .collect();
    named.sort_by(|a, b| a.from.total_cmp(&b.from));
    let texts: Vec<&&Seen> = named.iter().filter(|seen| words(&seen.look)).collect();
    let many_words = (texts.len() > WORDS_NAMED).then(|| {
        let first = texts[0].name.trim_start_matches("the words ").to_string();
        format!("{} new texts, the first one {first}", texts.len())
    });
    let mut items: Vec<Item> = Vec::new();
    for seen in named {
        let name = match &many_words {
            Some(all) if words(&seen.look) => all,
            _ => &seen.name,
        };
        let (from, to) = (tenths(seen.from), tenths(seen.to));
        let at = items.iter().position(|item| item.name == *name);
        let item = match at {
            Some(at) => &mut items[at],
            None => {
                items.push(Item {
                    layer_ids: Vec::new(),
                    name: name.clone(),
                    shot: shot_at(shots, seen.from).and_then(|shot| shot.name.clone()),
                    from,
                    to,
                });
                items.last_mut().expect("just added")
            }
        };
        (item.from, item.to) = (item.from.min(from), item.to.max(to));
        if !item.layer_ids.contains(&seen.layer) {
            item.layer_ids.push(seen.layer.clone());
        }
    }
    items
}

fn tenths(seconds: f64) -> f64 {
    crate::numbers::round(seconds, 1)
}

/// "a light that spreads out at 0:24 in "The door" and a box behind the words (13 times, the first at 0:03)".
fn listed(items: &[Value]) -> String {
    let mut lines: Vec<String> = (items.iter().take(NAMED))
        .map(|item| {
            let name = item["name"].as_str().unwrap_or("");
            let mut at = clock(item["from"].as_f64().unwrap_or(0.0));
            if let Some(shot) = item["shot"].as_str() {
                at = format!("{at} in \"{shot}\"");
            }
            let texts = name.ends_with('"') && name.contains(" new texts, ");
            match item["layerIds"].as_array().map_or(0, Vec::len) {
                0 | 1 => format!("{name} at {at}"),
                _ if texts => format!("{name} at {at}"),
                many => format!("{name} ({many} times, the first at {at})"),
            }
        })
        .collect();
    if items.len() > NAMED {
        let more = items.len() - NAMED;
        lines.push(format!(
            "{more} more thing{}",
            if more == 1 { "" } else { "s" }
        ));
    }
    match lines.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

fn question(items: &[Item]) -> String {
    let values: Vec<Value> = items.iter().map(|item| json!(item)).collect();
    let it = if items.len() == 1 { "it" } else { "them" };
    format!(
        "The video now has something the storyboard you approved did not: {}. Keep {it}, leave {it} out, or try something else?",
        listed(&values)
    )
}

fn listed_of(round: &Value) -> String {
    listed(round["items"].as_array().map_or(&[][..], Vec::as_slice))
}

/// The agent's line about a question its edit asked or changed.
pub(crate) fn receipt(asked: &Value) -> String {
    let id = asked["id"].as_str().unwrap_or("");
    let ask = asked["ask"].as_str().unwrap_or("");
    if asked["status"] == NO_PERSON_STATUS {
        return format!(
            "{id} look: this was not in the approved storyboard, and nobody can answer: {}, never approved. {ask}",
            crate::stops::UNSEEN
        );
    }
    format!(
        "{id} waits for the person in cecil: {ask} You can go on editing; a final render waits. Tell them in one line, or take it out yourself if you do not need it. Their answer: notes {{\"action\":\"wait\",\"id\":\"{id}\"}}"
    )
}

/// The status line of a question that waits.
pub(crate) fn status_line(state: &AgentState) -> Option<String> {
    let round = waiting(state)?;
    Some(format!(
        "{} (new look) waits for the person: {} Edits go on; a final render waits.",
        round["id"].as_str().unwrap_or(""),
        round["ask"].as_str().unwrap_or("")
    ))
}

/// What the video shows now joins the approved look, without a question: the person saw all of it
/// (they passed a later stop on it).
pub(crate) fn keep_all(state: &mut AgentState, doc: &Document) {
    if let Some((index, look)) = approved(state) {
        let news = look.news(doc);
        keep(state, (index, look), news);
    }
}

/// The same for what a change outside of `edit` added: cecil's own fix, or a version the person
/// picked. Writes nothing when it added no look.
pub(crate) async fn keep_added(
    svc: &AgentService,
    project_id: &str,
    before: &Document,
    after: &Document,
    rev: u64,
) -> Result<(), cecil_store::StoreError> {
    let mut state = svc.agent_state().read(project_id).await?;
    if approved(&state).is_none() {
        return Ok(());
    }
    let settings = svc.dashboard_state().settings();
    let change = Change {
        before,
        after,
        rev,
        trusted: true,
    };
    let (boards, stops) = (state.boards.clone(), state.stops.clone());
    settle(&mut state, &settings, &change);
    if state.boards == boards && state.stops == stops {
        return Ok(());
    }
    (svc.agent_state())
        .update(project_id, |state| {
            settle(state, &settings, &change);
        })
        .await
}

/// The question goes on with nobody there to answer it: kept as not seen, never as approved.
pub(crate) fn pass_unseen(state: &mut AgentState, doc: &Document) -> Option<String> {
    let round = state
        .stops
        .iter_mut()
        .rev()
        .find(|round| round["kind"] == KIND && crate::stops::is_waiting(round))?;
    close(round, StopStatus::NoPerson);
    let id = round["id"].as_str().unwrap_or("").to_string();
    keep_all(state, doc);
    Some(format!(
        "{id} look: {}, never approved.",
        crate::stops::UNSEEN
    ))
}

/// The person turned the three stops off: the question that waits goes on. Returns its id.
pub(crate) fn release(
    state: &mut AgentState,
    settings: &DashboardSettings,
    doc: &Document,
) -> Option<String> {
    if asks(state, settings) {
        return None;
    }
    let mut rounds = state.stops.iter_mut().rev();
    let round = rounds.find(|round| round["kind"] == KIND && crate::stops::is_waiting(round))?;
    close(round, StopStatus::Allowed);
    let id = round["id"].as_str().unwrap_or("").to_string();
    keep_all(state, doc);
    let text = format!(
        "{id} look goes on: the person turned the three stops off and did not look at it. Go on."
    );
    tell(state, &id, text);
    Some(id)
}

fn tell(state: &mut AgentState, id: &str, text: String) {
    let mut told = crate::notes::inbox_entry("stop", text);
    told["stopId"] = json!(id);
    state.inbox.push(told);
}

/// The person's answer in the app, with what they typed (`note`). An agent's call never gets here:
/// what was said in the chat is recorded by `answer_from_chat`. The error says in plain words why
/// the answer was not recorded.
pub async fn answer_look(
    svc: &AgentService,
    project_id: &str,
    round_id: &str,
    answer: LookAnswer,
    note: Option<&str>,
) -> Result<(), AgentError> {
    let reply = Reply {
        answer,
        words: note.unwrap_or("").trim(),
        via: "desktop",
        client: None,
    };
    let done =
        (record(svc, project_id, round_id, &reply).await).map_err(AgentError::InvalidInput)?;
    (svc.agent_state())
        .update(project_id, |state| {
            tell(state, &round_id.to_uppercase(), done);
            state.turn_break = Some(true);
        })
        .await?;
    let passed = answer == LookAnswer::Keep;
    crate::stop_record::tell_answered(svc, project_id, round_id, passed);
    Ok(())
}

struct Reply<'a> {
    answer: LookAnswer,
    words: &'a str,
    via: &'static str,
    client: Option<&'a str>,
}

/// What of `undos` the video still shows after cecil took them out, in words, also kept on the round
/// as `left`.
async fn still_in(
    svc: &AgentService,
    project_id: &str,
    id: &str,
    undos: &[Undo],
) -> Result<Option<String>, cecil_store::StoreError> {
    let Some(entry) = svc.store().get_project_readonly(project_id).await? else {
        return Ok(None);
    };
    let state = svc.agent_state().read(project_id).await?;
    let (mut news, shots) = match approved(&state) {
        Some((index, look)) => (look.news(&entry.document), shots_of(&state.boards[index])),
        None => return Ok(None),
    };
    news.retain(|seen| {
        (undos.iter()).any(|undo| undo.scene == seen.scene && undo.layer == seen.layer)
    });
    if news.is_empty() {
        return Ok(None);
    }
    let left: Vec<Value> = items(&news, &shots)
        .iter()
        .map(|item| json!(item))
        .collect();
    let words = listed(&left);
    (svc.agent_state())
        .update(project_id, |state| {
            let mut rounds = state.stops.iter_mut();
            let own = |round: &&mut Value| {
                (round["id"].as_str()).is_some_and(|own| own.eq_ignore_ascii_case(id))
            };
            if let Some(round) = rounds.find(own) {
                round["left"] = json!(words);
            }
        })
        .await?;
    Ok(Some(words))
}

/// Records an answer and does what it says. Returns the line the agent reads.
async fn record(
    svc: &AgentService,
    project_id: &str,
    id: &str,
    reply: &Reply<'_>,
) -> Result<String, String> {
    let failed = |why: cecil_store::StoreError| format!("The answer could not be saved: {why}");
    let entry = (svc.store().get_project_readonly(project_id).await)
        .map_err(failed)?
        .ok_or("This video is no longer there.")?;
    let doc = entry.document.as_ref();
    let (round, undos, out) = (svc.agent_state())
        .update(project_id, |state| {
            let own = |round: &&mut Value| {
                round["kind"] == KIND
                    && round["id"]
                        .as_str()
                        .is_some_and(|own| own.eq_ignore_ascii_case(id))
            };
            let round = (state.stops.iter_mut().find(own))
                .ok_or_else(|| format!("cecil never asked {id} in this video."))?;
            if !crate::stops::is_waiting(round) {
                return Err(format!("{id} no longer waits for an answer."));
            }
            let asked = round.clone();
            close(
                round,
                match reply.answer {
                    LookAnswer::Keep => StopStatus::Approved,
                    LookAnswer::LeaveOut | LookAnswer::TryAnother => StopStatus::Rejected,
                },
            );
            round["readAs"] = json!(reply.answer.read_as());
            round["via"] = json!(reply.via);
            round["client"] = json!(reply.client);
            if !reply.words.is_empty() {
                round["answer"] = json!(reply.words);
            }
            crate::nobody::person_is_here(state);
            // What cecil takes out is an edit of its own to undo.
            state.turn_break = Some(true);
            let undos: Vec<Undo> =
                serde_json::from_value(asked["undo"].clone()).unwrap_or_default();
            let out = match (reply.answer, approved(state)) {
                (LookAnswer::Keep, _) => {
                    keep_all(state, doc);
                    Vec::new()
                }
                (_, Some((_, look))) => take_out::ops(&undos, doc, &look),
                (_, None) => Vec::new(),
            };
            Ok((asked, undos, out))
        })
        .await
        .map_err(failed)??;
    let what = listed_of(&round);
    let said = if reply.words.is_empty() {
        String::new()
    } else {
        format!(" Their words: \"{}\".", reply.words)
    };
    if reply.answer == LookAnswer::Keep {
        return Ok(format!(
            "{id} look: the person keeps {what}.{said} It counts as approved now. Go on."
        ));
    }
    let mut rev = entry.revision;
    if !out.is_empty() {
        let edit = json!({ "project": project_id, "ops": out });
        // The person's own edit: no gate of the agent's order of work stands before it.
        let person = CallerContext::for_channel("desktop");
        let made = Box::pin(crate::edit::handle_edit(svc, &edit, &person)).await;
        let problem = match made {
            Ok(made) if made.ok => {
                rev = made.data["rev"].as_u64().unwrap_or(rev);
                None
            }
            Ok(refused) => Some(refused.text),
            Err(why) => Some(why.to_string()),
        };
        if let Some(problem) = problem {
            // Nothing came out, so the question still stands.
            (svc.agent_state())
                .update(project_id, |state| {
                    let mut rounds = state.stops.iter_mut();
                    if let Some(own) = rounds.find(|own| own["id"] == round["id"]) {
                        *own = round.clone();
                    }
                })
                .await
                .map_err(failed)?;
            let first = problem.lines().next().unwrap_or("").to_string();
            return Err(format!("cecil could not take it out: {first}"));
        }
    }
    let left = still_in(svc, project_id, id, &undos)
        .await
        .map_err(failed)?;
    if let Some(left) = left {
        return Ok(format!(
            "{id} look: the person does not want {what}.{said} cecil could not take all of it out: {left} is still in the video (rev {rev}). Take it out yourself now."
        ));
    }
    Ok(match reply.answer {
        LookAnswer::TryAnother => format!(
            "{id} look: the person wants something else than {what}.{said} cecil took it out (rev {rev}). Make another one; cecil asks them again when it is in."
        ),
        _ => format!(
            "{id} look: the person does not want {what}.{said} cecil took it out (rev {rev}). Do not add it again. Go on."
        ),
    })
}

/// `notes {action:"answer", id:"C4"}` for a question about a new look: what the person said in the
/// chat, as the agent reports it. `None` when `id` names no such question.
pub(crate) async fn answer_from_chat(
    svc: &AgentService,
    project_id: &str,
    input: &Value,
    caller: &CallerContext,
) -> Result<Option<ToolResponse>, AgentError> {
    let asked = input["id"].as_str().map_or("", str::trim);
    let state = svc.agent_state().read(project_id).await?;
    let named = |round: &&Value| {
        round["kind"] == KIND
            && [&round["id"], &round["kind"]]
                .iter()
                .any(|name| (name.as_str()).is_some_and(|name| name.eq_ignore_ascii_case(asked)))
    };
    let Some(round) = state.stops.iter().rev().find(named) else {
        return Ok(None);
    };
    let id = round["id"].as_str().unwrap_or("").to_string();
    let read_as = crate::stop_answer::read_as_words(&input["read_as"]);
    let words = input["words"].as_str().map_or("", str::trim);
    if let Some(refused) = refuse_reply(&state, round, input, &read_as) {
        return Ok(Some(crate::notes::refusal_response(refused)));
    }
    let nobody = read_as == crate::stop_answer::NO_PERSON || crate::nobody::words(&state).is_some();
    let text = if nobody {
        let entry = svc.store().get_project_readonly(project_id).await?;
        let line = (svc.agent_state())
            .update(project_id, |state| {
                crate::nobody::remember(state, words, &id);
                entry.and_then(|entry| pass_unseen(state, &entry.document))
            })
            .await?;
        format!("{} Go on.", line.unwrap_or_default())
    } else {
        let Some(answer) = LookAnswer::of_reply(&read_as) else {
            return Ok(None);
        };
        let reply = Reply {
            answer,
            words,
            via: "chat",
            client: caller.client.as_deref(),
        };
        match record(svc, project_id, &id, &reply).await {
            Ok(text) => text,
            Err(why) => return Ok(Some(ToolResponse::error("not_recorded", why))),
        }
    };
    let passed = nobody || LookAnswer::of_reply(&read_as) == Some(LookAnswer::Keep);
    let event = crate::stop_record::tell_answered(svc, project_id, &id, passed && !nobody);
    let data = json!({ "id": id, "kind": KIND, "read_as": read_as, "passed": passed });
    Ok(Some(ToolResponse::ok(data, text).with_events(vec![event])))
}

/// Why a chat reply cannot be recorded for the question, or `None`.
fn refuse_reply(
    state: &AgentState,
    round: &Value,
    input: &Value,
    read_as: &str,
) -> Option<Refusal> {
    let id = round["id"].as_str().unwrap_or("");
    let bad = |why: String| Some(Refusal::new("bad_input", why));
    if !crate::stops::is_waiting(round) {
        let how = crate::stop_answer::how_passed(round);
        return Some(Refusal::new(
            "answered",
            format!("{id} no longer waits ({how})."),
        ));
    }
    let words = input["words"].as_str().map_or("", str::trim);
    let limit = crate::stop_answer::WORDS_LIMIT;
    if words.is_empty() || words.chars().count() > limit {
        return bad(format!(
            "words is the person's reply to {id}, word for word (1 to {limit} characters)."
        ));
    }
    if read_as == crate::stop_answer::NO_PERSON {
        return crate::stop_answer::refuse_no_person(state, words);
    }
    if LookAnswer::of_reply(read_as).is_none() {
        return bad(format!(
            "read_as for {id} is keep, leave out or try another (how you read their reply), or no_person when your task says nobody can answer."
        ));
    }
    if input["rev"].as_u64() != round["rev"].as_u64() {
        let rev = &round["rev"];
        return Some(Refusal::new(
            "stale_rev",
            format!(
                "{id} asks about rev {rev} now: {} Tell them that, then record their reply with rev:{rev}.",
                round["ask"].as_str().unwrap_or("")
            ),
        ));
    }
    let waited = crate::stop_record::waited_ms(round, Utc::now())?;
    (waited < crate::stop_answer::ANSWER_GAP_MS).then(|| {
        Refusal::new(
            "too_fast",
            format!(
                "{id} was asked {} s ago: nobody reads it that fast. Tell them, and record the reply they send.",
                waited.max(0) / 1000
            ),
        )
    })
}

#[cfg(test)]
mod call_tests;
