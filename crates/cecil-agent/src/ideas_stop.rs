//! The first of a new video's three stops: the person sees 2 to 4 sketched ideas and picks one,
//! before the storyboard is saved or anything is built. The ask and its answers are a sketch round
//! (`notes {action:"tries", ideas}`, tries.rs), so there is one kind of question; here is when a
//! video still owes that round, and what lets it go on without one: a pick, "you decide", their own
//! words, "just start" (they already said what to make), nobody to answer, or the person's switch.

use cecil_schema::{DashboardSettings, Document};
use cecil_store::AgentState;
use serde_json::{Value, json};

use crate::brief_save::Chat;
use crate::order::Step;
use crate::refusal::Refusal;
use crate::stops::NO_PERSON_STATUS;
use crate::types::{CallerContext, ToolResponse};

/// This stop's name in the settings (`checkpoint-ideas`) and in `next:`.
pub(crate) const KIND: &str = "ideas";
/// Clips that did not appear in this time never will: the app closed while it drew them.
const DRAWN_WITHIN_MS: i64 = 10 * 60 * 1000;

/// How a video stands with its ideas stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stand {
    /// No such stop: no brief, a short video, one already begun, or the person answered.
    Clear,
    /// The person has not picked yet.
    Open,
    /// It goes on without them: who allowed it, as `stops::stop_rule` names it.
    Allowed(&'static str),
    /// The task says nobody can answer.
    Nobody,
}

/// A round that shows two or more sketched ideas.
pub(crate) fn shows_ideas(round: &Value) -> bool {
    let options = round["options"].as_array().map_or(&[][..], Vec::as_slice);
    let drawn = |option: &&Value| option["ops"].as_array().is_some_and(|ops| !ops.is_empty());
    round["kind"] == "sketch" && options.iter().filter(drawn).count() >= 2
}

fn rounds(state: &AgentState) -> &[Value] {
    let kept = state.extra.get("tries").and_then(Value::as_array);
    kept.map_or(&[], Vec::as_slice)
}

/// The newest round of ideas the person could see.
pub(crate) fn latest(state: &AgentState) -> Option<&Value> {
    rounds(state)
        .iter()
        .rev()
        .find(|round| shows_ideas(round) && round["status"] != "failed" && !never_drawn(round))
}

fn never_drawn(round: &Value) -> bool {
    round["status"] == "rendering"
        && crate::stop_record::waited_ms(round, chrono::Utc::now())
            .is_some_and(|waited| waited > DRAWN_WITHIN_MS)
}

/// True while a round of versions is on its way to the person or waits for their pick.
pub(crate) fn waits(round: &Value) -> bool {
    matches!(round["status"].as_str(), Some("waiting" | "rendering"))
}

/// The person answered the newest ideas with anything but "none of these", or it went on.
fn settled(state: &AgentState) -> bool {
    latest(state).is_some_and(|round| !waits(round) && round["status"] != "none")
}

/// The video's length. While the scene still has the length every new one has, it is the brief's;
/// with none there either, nobody chose one, and no video counts as short by accident.
pub(crate) fn seconds(state: &AgentState, doc: &Document) -> f64 {
    let scene = crate::order::seconds_of(doc);
    if Some(scene) != state.default_length {
        return scene;
    }
    let asked = state
        .brief
        .as_ref()
        .and_then(|b| b["length"]["seconds"].as_f64());
    asked.unwrap_or(f64::INFINITY)
}

/// Work on the video itself began: a storyboard, a designed layer, an animation or a cut.
pub(crate) fn begun(doc: &Document) -> bool {
    doc.board.is_some() || !crate::order::built_ids(doc).is_empty() || crate::order::cuts_video(doc)
}

pub(crate) fn stand(state: &AgentState, settings: &DashboardSettings, doc: &Document) -> Stand {
    if begun(doc) {
        Stand::Clear
    } else {
        owed(state, settings, doc)
    }
}

/// The same, whether or not work on the video began.
fn owed(state: &AgentState, settings: &DashboardSettings, doc: &Document) -> Stand {
    let (skip_under, allowed, by) = crate::stops::stop_rule(state, settings, KIND);
    let start = state.brief.as_ref().is_some_and(crate::stops::just_start);
    if !crate::order::brief_saved(state)
        || start
        || seconds(state, doc) < skip_under.unwrap_or(0) as f64
        || crate::order::board_passed_once(state)
        || settled(state)
    {
        Stand::Clear
    } else if allowed {
        Stand::Allowed(by)
    } else if crate::nobody::words(state).is_some() {
        Stand::Nobody
    } else {
        Stand::Open
    }
}

/// The next stop of the video for the agent: its ideas, else the first open checkpoint.
pub(crate) fn next_stop(
    state: &AgentState,
    settings: &DashboardSettings,
    caller: &CallerContext,
    doc: &Document,
) -> Option<&'static str> {
    if crate::order::by_person(caller) {
        return None;
    }
    if stand(state, settings, doc) == Stand::Open {
        return Some(KIND);
    }
    let open = crate::order::open_stops(state, settings, doc);
    // A new look is asked by the edit that brought it, never by the agent.
    let mut kinds = open.iter().map(|(kind, _)| *kind);
    kinds.find(|kind| *kind != crate::new_look::KIND)
}

/// What the person is shown next of a new video, while their three stops are on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ShowsNext {
    Ideas,
    Storyboard,
    RoughCut,
}

/// The next of the three stops this video still has. `None` before the brief is saved, while one
/// waits, and when none is left.
pub fn shows_next(
    state: &AgentState,
    settings: &DashboardSettings,
    doc: &Document,
) -> Option<ShowsNext> {
    let asked = |kind: &str| state.stops.iter().rev().find(|round| round["kind"] == kind);
    if !crate::order::brief_saved(state)
        || state.stops.iter().any(crate::stops::is_waiting)
        || rounds(state).iter().any(waits)
    {
        return None;
    }
    if stand(state, settings, doc) == Stand::Open {
        return Some(ShowsNext::Ideas);
    }
    let left = |kind: &str| {
        let (skip_under, ..) = crate::stops::stop_rule(state, settings, kind);
        let passed = asked(kind).and_then(crate::stops::StopStatus::of);
        seconds(state, doc) >= skip_under.unwrap_or(0) as f64
            && !passed.is_some_and(crate::stops::StopStatus::is_passing)
            && !crate::stops::goes_on_alone(state, settings, kind)
    };
    // After the rough cut nothing before it is shown again.
    let rough = left("rough") && !crate::order::stop_asking_on(state);
    match asked("rough") {
        None if left("board") => Some(ShowsNext::Storyboard),
        _ => rough.then_some(ShowsNext::RoughCut),
    }
}

/// What the agent does while its ideas wait: sketch some, show them, or wait for the pick.
pub(crate) fn step(state: &AgentState) -> Step {
    if let Some(round) = latest(state).filter(|round| waits(round)) {
        return Step::new(
            format!(
                "wait for the person to pick an idea in cecil ({})",
                round["id"].as_str().unwrap_or("")
            ),
            "notes",
            json!({ "action": "wait", "id": round["id"] }),
        );
    }
    // One idea is nothing to pick from: a new sheet comes first.
    let show = crate::idea_sheet::show_call(state).filter(|call| call["tool"] == "notes");
    match show {
        Some(call) => Step::new(
            "show the ideas worth building to the person as clips, for them to pick in cecil",
            "notes",
            call["input"].clone(),
        ),
        None => Step::new(
            "sketch ideas for the person to pick from (library {topic:\"guide\", name:\"ideas\"})",
            "look",
            crate::idea_sheet::sketch_call(crate::idea_story::wanted(state, None))["input"].clone(),
        ),
    }
}

/// An agent's edit that begins the video (its storyboard, its first designed layer or its first
/// cut) before the person picked an idea: `ideas_needed`.
pub(crate) fn refuse_before_ideas(
    state: &AgentState,
    settings: &DashboardSettings,
    caller: &CallerContext,
    before: &Document,
    after: &Document,
) -> Option<ToolResponse> {
    if crate::order::by_person(caller)
        || begun(before)
        || !begun(after)
        || owed(state, settings, after) != Stand::Open
    {
        return None;
    }
    let step = step(state);
    Some(crate::order::refusal(
        "ideas_needed",
        format!(
            "Nothing was built: the person first picks from 2 to 4 sketched ideas. Next: {}.",
            step.step
        ),
        "Importing media, library, look, notes and inspect work now. They already said exactly what to make: notes {\"action\":\"brief\",\"no_playback\":\"just start: <their words>\"}. Your task says nobody can answer: show the ideas, then notes {\"action\":\"answer\",\"id\":\"<T1>\",\"words\":\"<that line>\",\"read_as\":\"no_person\"}."
            .to_string(),
        &step,
    ))
}

/// The person picks, not the agent: while the ideas wait, an agent's pick needs the reply they
/// wrote in the chat (cecil looks it up in its own chat), and time for them to have written it.
pub(crate) fn refuse_own_pick(
    state: &AgentState,
    settings: &DashboardSettings,
    doc: &Document,
    input: &Value,
    chat: &Chat,
) -> Option<Refusal> {
    let named = input["id"].as_str().or_else(|| input["roundId"].as_str());
    let round = rounds(state).iter().rev().find(|round| {
        named.is_none_or(|id| {
            round["id"]
                .as_str()
                .is_some_and(|own| own.eq_ignore_ascii_case(id.trim()))
        })
    })?;
    if !shows_ideas(round) || stand(state, settings, doc) != Stand::Open {
        return None;
    }
    let id = round["id"].as_str().unwrap_or("");
    let words = ["words", "note", "reason"]
        .iter()
        .find_map(|key| input[*key].as_str());
    let words = words.unwrap_or("").trim();
    let made_up = !words.is_empty() && chat.never_replied(words, round);
    if words.is_empty() || made_up {
        let why = if made_up {
            format!("They wrote no \"{words}\" in the chat since {id} was shown. ")
        } else {
            String::new()
        };
        return Some(Refusal::new(
            "their_pick",
            format!(
                "{why}The person picks the idea: notes {{\"action\":\"wait\",\"id\":\"{id}\"}}. They answered in the chat: notes {{\"action\":\"tries\",\"id\":\"{id}\",\"pick\":\"<A, none, other or yours>\",\"words\":\"<their reply, word for word>\"}}."
            ),
        ));
    }
    let waited = crate::stop_record::waited_ms(round, chrono::Utc::now())?;
    (waited < crate::stop_answer::ANSWER_GAP_MS).then(|| {
        Refusal::new(
            "too_fast",
            format!(
                "{id} was shown {} s ago: nobody looks at ideas that fast. Tell them it waits, and send the reply they write.",
                waited.max(0) / 1000
            ),
        )
    })
}

/// Marks a round that goes on without the person's pick: allowed (`by`), or seen by nobody.
/// False when it has to be shown to them.
pub(crate) fn pass(round: &mut Value, stand: Stand) -> bool {
    let at = chrono::Utc::now().to_rfc3339();
    match stand {
        Stand::Allowed(by) => {
            round["status"] = json!("allowed");
            round["allowedBy"] = json!(by);
            round["allowedAt"] = json!(at);
        }
        Stand::Nobody => {
            round["status"] = json!(NO_PERSON_STATUS);
            round["answeredAt"] = json!(at);
        }
        Stand::Clear | Stand::Open => return false,
    }
    true
}

/// The person turned the three stops off: the ideas that wait go on. Returns the round's id.
pub(crate) fn release(
    state: &mut AgentState,
    settings: &DashboardSettings,
    doc: &Document,
) -> Option<String> {
    let stand = stand(state, settings, doc);
    let id = latest(state).filter(|round| waits(round))?["id"].clone();
    let kept = state.extra.get_mut("tries")?.as_array_mut()?;
    let round = kept.iter_mut().find(|round| round["id"] == id)?;
    if !pass(round, stand) {
        return None;
    }
    let text = crate::tries::outcome_words(round);
    state.inbox.push(crate::notes::inbox_entry("try", text));
    id.as_str().map(str::to_string)
}

/// `notes {action:"answer", id:"T1", read_as:"no_person"}`: nobody can answer this job, so its
/// round goes on as not seen. A pick is recorded with `notes {action:"tries", id, pick}`.
pub(crate) fn answer(state: &mut AgentState, input: &Value) -> Result<Value, Refusal> {
    let id = input["id"].as_str().unwrap_or("").trim().to_uppercase();
    let words = input["words"].as_str().unwrap_or("").trim();
    let Some(index) = rounds(state)
        .iter()
        .position(|round| round["id"] == id.as_str())
    else {
        return Err(Refusal::new(
            "not_found",
            format!("cecil never showed {id} in this project."),
        ));
    };
    if crate::stop_answer::read_as_words(&input["read_as"]) != crate::stop_answer::NO_PERSON {
        return Err(Refusal::new(
            "bad_input",
            format!(
                "{id} is a pick: notes {{\"action\":\"tries\",\"id\":\"{id}\",\"pick\":\"<A, none, other or yours>\",\"words\":\"<their reply>\"}}. Only a job nobody can answer takes read_as:\"no_person\" here."
            ),
        ));
    }
    if !waits(&rounds(state)[index]) {
        let how = crate::tries::outcome_words(&rounds(state)[index]);
        return Err(Refusal::new(
            "answered",
            format!("{how} It no longer waits."),
        ));
    }
    if let Some(refused) = crate::stop_answer::refuse_no_person(state, words) {
        return Err(refused);
    }
    crate::nobody::remember(state, words, &id);
    let round = state
        .extra
        .get_mut("tries")
        .and_then(|kept| kept.get_mut(index));
    let round = round.ok_or_else(|| Refusal::new("not_found", format!("{id} is gone.")))?;
    pass(round, Stand::Nobody);
    Ok(round.clone())
}

/// True once the picked idea's own layers are in the video and no storyboard is saved: whatever is
/// built on top of them still waits for the storyboard.
pub(crate) fn only_the_idea(state: &AgentState, doc: &Document) -> bool {
    doc.board.is_none() && latest(state).is_some_and(|round| round["applied"] == true)
}
