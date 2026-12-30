//! Quick questions: after a short request the agent asks up to three things in one call
//! (`notes {action:"ask", questions:[...]}`), and the person answers them one after another with a
//! tap. Each is a question round (tries.rs). An answer goes in the brief as their words, and they
//! can change it until the video has begun.

use cecil_schema::Document;
use cecil_store::AgentState;
use serde_json::{Map, Value, json};

use crate::AgentService;
use crate::order::Step;
use crate::try_clips::{PreparedRound, mark_rendering, spawn_render};
use crate::types::{AgentError, ToolResponse};

/// Questions one call may ask.
const AT_ONCE: usize = 4;
/// A request of more words says enough: nothing is asked by itself.
const SHORT_REQUEST_WORDS: usize = 30;
/// The brief's lines a question can fill, in the order they are asked.
const LINES: [&str; 3] = ["message", "look_sound", "key_moment"];
/// The longest text of a brief line.
const LINE_CHARS: usize = 120;
/// Seconds of a feel's clip.
const FEEL_SECONDS: f64 = 3.0;
/// Letters of the word a feel is shown on.
const FEEL_LETTERS: usize = 14;

/// A way a video can feel, shown on a word: its program, font and weight, the width of a letter in
/// ems, the ground and the ink.
struct Feel {
    name: &'static str,
    code: &'static str,
    font: (&'static str, u32, f64),
    ground: &'static str,
    ink: &'static str,
}

const FEELS: [Feel; 6] = [
    Feel {
        name: "calm",
        code: include_str!("feels/calm.wgsl"),
        font: ("Bodoni Moda", 500, 0.62),
        ground: "#16202c",
        ink: "#ffffff",
    },
    Feel {
        name: "loud",
        code: include_str!("feels/loud.wgsl"),
        font: ("Anton", 400, 0.52),
        ground: "#ff4520",
        ink: "#080808",
    },
    Feel {
        name: "odd",
        code: include_str!("feels/odd.wgsl"),
        font: ("Syne", 800, 0.92),
        ground: "#0d1a16",
        ink: "#ffffff",
    },
    Feel {
        name: "warm",
        code: include_str!("feels/warm.wgsl"),
        font: ("Young Serif", 400, 0.64),
        ground: "#efe4cf",
        ink: "#9e2b1c",
    },
    Feel {
        name: "sharp",
        code: include_str!("feels/sharp.wgsl"),
        font: ("Archivo", 600, 0.64),
        ground: "#eef1f4",
        ink: "#0d1a8c",
    },
    Feel {
        name: "playful",
        code: include_str!("feels/playful.wgsl"),
        font: ("Baloo 2", 800, 0.62),
        ground: "#f7b7cf",
        ink: "#1b2a6b",
    },
];

impl Feel {
    fn named(name: &str) -> Result<&'static Self, AgentError> {
        let names = FEELS.map(|feel| feel.name).join(", ");
        (FEELS.iter().find(|feel| feel.name == name.trim())).ok_or_else(|| {
            AgentError::InvalidInput(format!("feel \"{name}\" is not one of: {names}."))
        })
    }

    /// The edit ops that show it on `word`, over a whole scene of `size`.
    fn ops(&self, word: &str, (w, h): (f64, f64)) -> Value {
        let (family, weight, em) = self.font;
        let letters = word.chars().count().max(1) as f64;
        let font_size = (h * 0.44).min(w * 0.8 / (letters * em)).floor();
        let (box_w, box_h) = ((w * 0.9).round(), (font_size * 1.4).round());
        json!([
            { "op": "add_layer", "layerType": "rectangle", "name": "feel-ground",
                "properties": { "x": 0, "y": 0, "width": w, "height": h, "fill": self.ground } },
            { "op": "add_layer", "layerType": "text", "name": "feel-word", "properties": {
                "text": word, "x": ((w - box_w) / 2.0).round(), "y": ((h - box_h) / 2.0).round(),
                "width": box_w, "height": box_h, "fontSize": font_size, "fontFamily": family,
                "fontWeight": weight, "fill": self.ink, "textAlign": "center",
                "verticalAlign": "middle" } },
            { "op": "add_animation", "layer": "feel-word", "effect": "program",
                "name": "feel", "code": self.code },
        ])
    }
}

/// The word a feel is shown on: what the agent named, cut to a word that fits.
fn feel_word(asked: &Value) -> String {
    let word = asked["word"].as_str().map_or("", str::trim);
    let fits = |word: &str| (1..=FEEL_LETTERS).contains(&word.chars().count());
    if fits(word) {
        return word.to_string();
    }
    let first = word.split_whitespace().next().unwrap_or("");
    if fits(first) { first } else { "hello" }.to_string()
}

fn rounds(state: &AgentState) -> &[Value] {
    let kept = state.extra.get("tries").and_then(Value::as_array);
    kept.map_or(&[], Vec::as_slice)
}

/// The rounds asked in one call with `round`, itself too.
fn asked_together<'a>(state: &'a AgentState, round: &'a Value) -> Vec<&'a Value> {
    if round["group"].is_null() {
        return vec![round];
    }
    let group = &round["group"];
    let all = rounds(state).iter();
    all.filter(|other| other["group"] == *group).collect()
}

/// One of the questions asked with `round` still waits for the person.
pub(crate) fn still_waits(state: &AgentState, round: &Value) -> bool {
    let asked = asked_together(state, round);
    asked.into_iter().any(crate::ideas_stop::waits)
}

/// The round the person answers now: the newest that waits, or the first of those asked with it.
pub fn open_round(state: &AgentState) -> Option<&Value> {
    let ready = |round: &&Value| {
        // Its answers can be read while their clips are drawn.
        let drawn = round["kind"] != "question" && round["status"] == "rendering";
        crate::ideas_stop::waits(round) && !drawn
    };
    let newest = rounds(state).iter().rfind(ready)?;
    asked_together(state, newest).into_iter().find(ready)
}

/// How the questions asked with `round` were answered, a line each.
pub(crate) fn outcomes(state: &AgentState, round: &Value) -> String {
    let asked = asked_together(state, round);
    let lines: Vec<String> = (asked.into_iter())
        .map(crate::tries::outcome_words)
        .collect();
    lines.join("\n")
}

/// The first step of a new video whose request was short: ask what it left open, or wait for the
/// answers. `ideas_open`: the person still picks an idea, so they take part.
pub(crate) fn step(state: &AgentState, ideas_open: bool, most: usize) -> Option<Step> {
    let asked: Vec<&Value> = (rounds(state).iter())
        .filter(|round| round["kind"] == "question" && !round["group"].is_null())
        .collect();
    if let Some(open) = asked.iter().rfind(|round| crate::ideas_stop::waits(round)) {
        let id = open["id"].as_str().unwrap_or("");
        return Some(Step::new(
            format!("wait for the person's answers in cecil ({id})"),
            "notes",
            json!({ "action": "wait", "id": id }),
        ));
    }
    let brief = state.brief.as_ref()?;
    let request: Vec<&str> = (brief["fields"]["ask"].as_array().into_iter().flatten())
        .filter_map(|ask| ask["text"].as_str())
        .collect();
    let words: usize = (request.iter())
        .map(|text| text.split_whitespace().count())
        .sum();
    if !ideas_open
        || !asked.is_empty()
        || !(1..=SHORT_REQUEST_WORDS).contains(&words)
        || !brief["noPlayback"].is_null()
    {
        return None;
    }
    let open: Vec<Value> = (LINES.iter())
        .filter(|line| brief["fields"][**line]["by"] != "you")
        .take(most)
        .map(|line| example(line))
        .collect();
    (!open.is_empty()).then(|| {
        Step::new(
            "ask the person what their request leaves open, now: the first question belongs on their screen within a minute (one short look at their app or files is fine). Leave out what they already said",
            "notes",
            json!({ "action": "ask", "questions": open }),
        )
    })
}

/// A question the agent fills in for one line of the brief.
fn example(line: &str) -> Value {
    match line {
        "message" => json!({ "for": line, "question": "Who is this video for?",
            "options": ["<people it could be for>", "<others>", "<others>"] }),
        "look_sound" => json!({ "for": line, "question": "How should the video feel?",
            "word": "<its subject, one word>", "recommend": "B", "options": [
                { "name": "Calm and slow", "feel": "calm" },
                { "name": "Loud and fast", "feel": "loud" },
                { "name": "A bit weird", "feel": "odd" }] }),
        _ => json!({ "for": line, "question": "What should the video show?", "several": true,
            "options": ["<a real thing it can show>", "<another>", "<another>"] }),
    }
}

/// `notes {action:"ask", questions:[...]}`: all of them are saved, or none.
pub(crate) async fn ask(
    svc: &AgentService,
    project_id: &str,
    questions: &[Value],
) -> Result<ToolResponse, AgentError> {
    if questions.is_empty() || questions.len() > AT_ONCE {
        return Err(AgentError::InvalidInput(format!(
            "questions takes 1 to {AT_ONCE} questions, got {}.",
            questions.len()
        )));
    }
    let entry = svc.store().get_project_readonly(project_id).await?;
    let first = entry
        .as_ref()
        .and_then(|entry| entry.document.scenes.first());
    let size = first.map_or((1920.0, 1080.0), |scene| (scene.width, scene.height));
    let mut made: Vec<(Value, Option<PreparedRound>)> = Vec::with_capacity(questions.len());
    for question in questions {
        let input = read(question, size)?;
        let mut sketch = input.clone();
        sketch["kind"] = json!("sketch");
        (sketch["from"], sketch["to"]) = (json!(0.0), json!(FEEL_SECONDS));
        let shown = |option: &Value| option["ops"].is_array();
        let clips = input["options"]
            .as_array()
            .is_some_and(|o| o.iter().any(shown));
        let prepared = if clips {
            Box::pin(crate::try_clips::prepare_round(svc, project_id, &sketch)).await?
        } else {
            None
        };
        made.push((input, prepared));
    }
    let asked = svc
        .agent_state()
        .update(project_id, |state| {
            let asked = save(state, &made);
            crate::who_asked::note(svc, state);
            asked
        })
        .await??;
    let ids: Vec<&str> = asked
        .iter()
        .filter_map(|round| round["id"].as_str())
        .collect();
    let last = ids.last().copied().unwrap_or("T1").to_string();
    let text = format!(
        "Asked {} in cecil: {}. The person answers them one after another there. Tell them in one line, then wait.",
        if ids.len() == 1 {
            "a question"
        } else {
            "the questions"
        },
        ids.join(", ")
    );
    let mut events = Vec::with_capacity(asked.len());
    for (round, (_, prepared)) in asked.iter().zip(made) {
        if let Some(prepared) = prepared {
            let id = round["id"].as_str().unwrap_or_default().to_string();
            spawn_render(svc, project_id.to_string(), id, prepared);
        }
        let event = json!({ "type": "try_created", "projectId": project_id, "round": round });
        events.push(crate::notes::emit_project_event(svc, project_id, event).await);
    }
    Ok(
        ToolResponse::ok(json!({ "projectId": project_id, "rounds": asked }), text)
            .with_next(format!("notes {}", json!({ "action": "wait", "id": last })))
            .with_events(events),
    )
}

/// One sent question as a round's input: its feels become ops.
fn read(question: &Value, size: (f64, f64)) -> Result<Value, AgentError> {
    if let Some(line) = question["for"].as_str()
        && !LINES.contains(&line)
    {
        return Err(AgentError::InvalidInput(format!(
            "for is the line of the brief an answer fills: {}. \"{line}\" is none of them.",
            LINES.join(", ")
        )));
    }
    let mut input = question.clone();
    let Some(fields) = input.as_object_mut() else {
        return Err(AgentError::InvalidInput(
            "each of questions is an object: {question, options}.".to_string(),
        ));
    };
    fields.insert("kind".to_string(), json!("question"));
    let word = feel_word(question);
    for option in (fields.get_mut("options").and_then(Value::as_array_mut))
        .into_iter()
        .flatten()
    {
        if let Some(feel) = option["feel"].as_str() {
            let ops = Feel::named(feel)?.ops(&word, size);
            option["ops"] = ops;
        }
    }
    Ok(input)
}

fn save(
    state: &mut AgentState,
    made: &[(Value, Option<PreparedRound>)],
) -> Result<Vec<Value>, AgentError> {
    // A refused question leaves nothing of the ones before it.
    let before = state.extra.clone();
    let mut asked: Vec<Value> = Vec::with_capacity(made.len());
    let mut group = Value::Null;
    for (input, prepared) in made {
        let mut round = match crate::tries::create_try_round(state, input) {
            Ok(round) => round,
            Err(refused) => {
                state.extra = before;
                return Err(refused);
            }
        };
        if group.is_null() {
            group = round["id"].clone();
        }
        round["group"] = group.clone();
        if input["for"].is_string() {
            round["for"] = input["for"].clone();
        }
        if let Some(prepared) = prepared {
            mark_rendering(&mut round, prepared);
        }
        crate::tries::keep(state, &round);
        asked.push(round);
    }
    Ok(asked)
}

/// The picked letters of a round that takes several answers, in order: `"A, C"`, `"AC"` or
/// `["A","C"]`.
pub(crate) fn picked_letters(round: &Value, pick: &Value) -> Option<String> {
    if round["several"] != true {
        return None;
    }
    let sent = match pick {
        Value::Array(list) => list.iter().filter_map(Value::as_str).collect(),
        other => other.as_str().unwrap_or("").to_string(),
    };
    let known: Vec<&str> = (round["options"].as_array().into_iter().flatten())
        .filter_map(|option| option["letter"].as_str())
        .collect();
    let mut picked: Vec<char> = Vec::new();
    for letter in sent.to_ascii_uppercase().chars() {
        if letter == ',' || letter.is_whitespace() {
            continue;
        }
        if !known.iter().any(|own| own.chars().eq([letter])) {
            return None;
        }
        if !picked.contains(&letter) {
            picked.push(letter);
        }
    }
    picked.sort_unstable();
    let words: Vec<String> = picked.iter().map(char::to_string).collect();
    (!words.is_empty()).then(|| words.join(", "))
}

/// The names of what was picked in a round, one or several.
fn picked_names(round: &Value) -> Vec<&str> {
    let pick = round["pick"].as_str().unwrap_or("");
    let letters: Vec<&str> = pick.split(", ").collect();
    (round["options"].as_array().into_iter().flatten())
        .filter(|option| {
            option["letter"]
                .as_str()
                .is_some_and(|l| letters.contains(&l))
        })
        .filter_map(|option| option["name"].as_str())
        .collect()
}

/// The person's answer in words, as the app shows it: the names, or what they wrote.
fn answer_words(round: &Value) -> Option<String> {
    match round["pick"].as_str()? {
        "yours" => Some("You decide".to_string()),
        "other" => round["words"].as_str().map(str::to_string),
        _ => Some(picked_names(round).join(", ")).filter(|names| !names.is_empty()),
    }
}

/// Puts the person's answer in the brief as their words, so nobody asks it again. "You decide"
/// leaves the line the agent's guess.
pub(crate) fn save_answer(state: &mut AgentState, id: &Value) {
    let Some(round) = rounds(state).iter().find(|round| round["id"] == *id) else {
        return;
    };
    let Some(line) = round["for"].as_str().filter(|line| LINES.contains(line)) else {
        return;
    };
    let line = line.to_string();
    let theirs = answer_words(round).filter(|_| round["pick"] != "yours");
    let had = &state
        .brief
        .as_ref()
        .map_or(Value::Null, |b| b["fields"][&line].clone());
    let Some(brief) = state.brief.as_mut() else {
        return;
    };
    let rev = brief["rev"].as_u64().unwrap_or(0) + 1;
    match theirs {
        Some(words) => {
            let text: String = words.chars().take(LINE_CHARS).collect();
            brief["fields"][&line] = json!({ "text": text, "by": "you", "quote": text,
                "asked": id, "rev": rev, "at": chrono::Utc::now().to_rfc3339() });
        }
        // They took back what they said before.
        None if had["asked"] == *id => brief["fields"][&line]["by"] = json!("guessed"),
        None => return,
    }
    brief["rev"] = json!(rev);
}

/// What the person said by answering questions, for the check of quotes.
pub(crate) fn said(state: &AgentState) -> impl Iterator<Item = String> + '_ {
    let answered = rounds(state)
        .iter()
        .filter(|round| round["byPerson"] == true);
    answered.filter_map(answer_words)
}

/// A quick question and the person's answer to it, as the chat shows both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub id: String,
    pub question: String,
    /// `None` while it waits, and when nobody answered it.
    pub answer: Option<String>,
}

impl Asked {
    /// The answer as a message in the chat, which reads well on its own too.
    pub fn as_said(&self) -> Option<String> {
        let answer = self.answer.as_ref()?;
        Some(format!("{} {answer}", self.question))
    }

    /// Whether `text` is a message that answered this question, now or before it was changed.
    pub fn is_answered_by(&self, text: &str) -> bool {
        let rest = text.strip_prefix(self.question.as_str());
        rest.is_some_and(|rest| rest.starts_with(' '))
    }
}

/// The quick questions of this video in the order they were asked, then those about material.
pub fn asked(state: &AgentState) -> Vec<Asked> {
    let text = |value: &Value| value.as_str().unwrap_or("").to_string();
    (rounds(state).iter())
        .filter(|round| !round["group"].is_null())
        .map(|round| Asked {
            id: text(&round["id"]),
            question: text(&round["question"]),
            answer: answer_words(round)
                .filter(|_| round["byPerson"] == true && !crate::ideas_stop::waits(round)),
        })
        .chain(crate::needs::asked(state))
        .collect()
}

/// An answer can change until the ideas made from it are on the screen, or the video has begun.
pub fn can_change(state: &AgentState, doc: &Document) -> bool {
    crate::ideas_stop::latest(state).is_none() && !crate::ideas_stop::begun(doc)
}

/// `notes {action:"tries", id:"T1", again:true}`: the person changes an answer, so the question
/// waits once more. Only they can.
pub(crate) async fn ask_again(
    svc: &AgentService,
    project_id: &str,
    id: &str,
    person: bool,
) -> Result<ToolResponse, AgentError> {
    let entry = svc.store().get_project_readonly(project_id).await?;
    let round = svc
        .agent_state()
        .update(project_id, |state| {
            let open = person
                && entry
                    .as_ref()
                    .is_some_and(|e| can_change(state, &e.document));
            let kept = state.extra.get_mut("tries").and_then(Value::as_array_mut);
            let mut kept = kept.into_iter().flatten();
            let round = kept.find(|round| round["id"] == id && !round["group"].is_null())?;
            if !open || crate::ideas_stop::waits(round) {
                return None;
            }
            round["was"] = json!(crate::tries::question_answer(round));
            round["status"] = json!("waiting");
            let fields: Option<&mut Map<String, Value>> = round.as_object_mut();
            fields.map(|fields| (fields.remove("pick"), fields.remove("words")));
            Some(round.clone())
        })
        .await?;
    let Some(round) = round else {
        return Ok(ToolResponse::error(
            "too_late",
            format!(
                "{id} can no longer change: only the person does it, before the ideas are shown."
            ),
        ));
    };
    let event = json!({ "type": "try_created", "projectId": project_id, "round": round });
    let event = crate::notes::emit_project_event(svc, project_id, event).await;
    Ok(ToolResponse::ok(
        json!({ "projectId": project_id, "round": round }),
        format!("{id} asks again."),
    )
    .with_events(vec![event]))
}

#[cfg(test)]
mod tests;
