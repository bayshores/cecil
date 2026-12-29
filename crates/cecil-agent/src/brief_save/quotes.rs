//! The person's own words: is a quote really something they said?

use chrono::DateTime;

use super::*;
use crate::chat::{ChatManager, ChatRole};
use crate::ideas_stop::Stand;
use crate::stops::StopStatus;
use crate::types::CallerContext;

/// The words of a text, lowercase, apostrophes kept inside a word ("don't").
pub(super) fn words_of(text: &str) -> Vec<String> {
    let text = text.to_lowercase().replace(['\u{2018}', '\u{2019}'], "'");
    let chars: Vec<char> = text.chars().collect();
    let mut words = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_alphanumeric() {
            i += 1;
            continue;
        }
        let start = i;
        loop {
            while i < chars.len() && chars[i].is_alphanumeric() {
                i += 1;
            }
            if i + 1 < chars.len() && chars[i] == '\'' && chars[i + 1].is_alphanumeric() {
                i += 1;
                continue;
            }
            break;
        }
        words.push(chars[start..i].iter().collect());
    }
    words
}

/// Scripts written without spaces between words.
pub(super) fn unspaced(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(c as u32,
            0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x3040..=0x309F | 0x30A0..=0x30FF
            | 0x0E00..=0x0E7F | 0x0E80..=0x0EFF | 0x1780..=0x17FF | 0x1000..=0x109F)
    })
}

pub(super) fn squash(text: &str) -> String {
    text.to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// True when the quote is in one of the texts: whole words, any case (the original's isSaid).
pub(crate) fn is_said(quote: &str, texts: &[String]) -> bool {
    let need = words_of(quote).join(" ");
    if !need.is_empty() && !unspaced(quote) {
        return texts
            .iter()
            .any(|text| format!(" {} ", words_of(text).join(" ")).contains(&format!(" {need} ")));
    }
    let plain = squash(quote);
    !plain.is_empty() && texts.iter().any(|text| squash(text).contains(&plain))
}

pub(super) fn sentences(text: &str) -> Vec<String> {
    static SPLIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[.!?]\s+|\n+").unwrap());
    let mut out = Vec::new();
    let mut last = 0;
    for found in SPLIT.find_iter(text) {
        // Keep each sentence's own terminal punctuation mark.
        let end = if found.as_str().starts_with('\n') {
            found.start()
        } else {
            found.start() + 1
        };
        out.push(text[last..end].trim().to_string());
        last = found.end();
    }
    out.push(text[last..].trim().to_string());
    out.into_iter().filter(|s| !s.is_empty()).collect()
}

/// The sentence of the texts that shares the most words with the quote, cut to 160 characters.
pub(super) fn closest_sentence(quote: &str, texts: &[String]) -> String {
    let want: std::collections::HashSet<String> = words_of(quote).into_iter().collect();
    let mut best: (i64, String) = (-1, String::new());
    for text in texts {
        for sentence in sentences(text) {
            let shared: std::collections::HashSet<String> = words_of(&sentence)
                .into_iter()
                .filter(|w| want.contains(w))
                .collect();
            if shared.len() as i64 > best.0 {
                best = (shared.len() as i64, sentence);
            }
        }
    }
    best.1.chars().take(160).collect()
}

/// What the person said outside the brief's messages: their stop answers and the notes they typed.
pub(crate) fn said_elsewhere(state: &AgentState) -> Vec<String> {
    // A stop no person saw holds the task's words, not a person's answer.
    let answered = state.stops.iter().filter(|round| !unseen(round));
    let stops = answered.filter_map(|round| {
        let answer = &round["answer"];
        answer
            .as_str()
            .or_else(|| answer["words"].as_str())
            .map(String::from)
    });
    let notes = state
        .notes
        .iter()
        .filter_map(crate::note::Note::read)
        .filter(|note| note.is_from_person() || note.extra.get("typed") == Some(&Value::Bool(true)))
        .map(|note| note.text);
    stops
        .chain(notes)
        .chain(crate::quick_questions::said(state))
        .filter(|w| !w.trim().is_empty())
        .collect()
}

/// A stop that went on without a person.
pub(super) fn unseen(round: &Value) -> bool {
    StopStatus::of(round) == Some(StopStatus::NoPerson)
}

/// What the person is known to have said, for the quote check.
pub(super) struct Said {
    texts: Vec<String>,
    logged: Vec<String>,
    missing: bool,
    pub(super) none: bool,
}

pub(super) fn said_by(
    current: &Value,
    sent_asks: &[String],
    sent_none: bool,
    entries: &[Value],
    extra: &[String],
) -> Said {
    let mut asks = asks_of(Some(current));
    asks.extend(sent_asks.iter().cloned());
    let answers = |list: &[Value]| -> Vec<String> {
        list.iter()
            .filter(|e| e.is_object() && e["kind"] != "rejected")
            .filter_map(|e| e["a"].as_str())
            .filter(|a| !a.trim().is_empty())
            .map(String::from)
            .collect()
    };
    let mut texts = asks.clone();
    texts.extend(extra.iter().filter(|t| !t.trim().is_empty()).cloned());
    let mut logged = answers(
        current["log"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default(),
    );
    logged.extend(answers(entries));
    let none = asks.is_empty() && (sent_none || asks_none(Some(current)));
    Said {
        texts,
        logged,
        missing: asks.is_empty() && !none,
        none,
    }
}

pub(super) fn not_said(place: &str, quote: &str, said: &Said) -> Refusal {
    let mut refused = not_said_about(place, quote, said);
    if place == "treatments.quote" {
        refused.message.push_str(" For a pick, by:\"guessed\" is not a field (a pick takes pick, quote and why): send your own pick {pick:\"A\", why:\"<why a viewer would retell it, 1 to 80 characters>\"}. If they said \"your call\", record it first: notes {action:\"answer\", id:\"treatments\", words:\"<their words>\", read_as:\"your call\"}.");
    }
    refused
}

pub(super) fn not_said_about(place: &str, quote: &str, said: &Said) -> Refusal {
    if !said.logged.is_empty() && is_said(quote, &said.logged) {
        let line = place.strip_suffix(".quote").unwrap_or(place);
        return Refusal::new("quote_not_said", format!("Send fields.ask:\"<their message, pasted whole>\" with this line if they typed these words, or {line} by:\"guessed\" (no quote) if not: {place} is only in a log reply, and a log reply is your note of what they said, not their words (a stored ask, a stop answer or a note they typed is)."))
            .with("closest", Value::Null)
            .with("logged", json!(true));
    }
    if said.missing {
        return Refusal::new("quote_not_said", format!("{place} is their words, but no message of theirs is stored to check it against: store it first (ask:\"<their message, pasted whole>\"; ask:\"none\" when no person is giving one), then send this again. If they did not say it, send by:\"guessed\"."))
            .with("closest", Value::Null);
    }
    let near = closest_sentence(quote, &said.texts);
    let near_value = if near.is_empty() {
        Value::Null
    } else {
        json!(near)
    };
    if said.none {
        return Refusal::new("quote_not_said", format!("{place} is not in a stop answer or a note they typed. ask is \"none\", so nothing else can check it: send by:\"guessed\"."))
            .with("closest", near_value);
    }
    let shown = if near.is_empty() {
        String::new()
    } else {
        format!(" (closest: \"{near}\")")
    };
    Refusal::new("quote_not_said", format!("{place} is not in anything they said{shown}. Copy their exact words from their message; if they did not say it, send by:\"guessed\"."))
        .with("closest", near_value)
}

pub(super) fn quote_problem(place: &str, quote: &str, said: &Said) -> Option<Refusal> {
    (said.missing || !is_said(quote, &said.texts)).then(|| not_said(place, quote, said))
}

/// Whose word it is that the person said something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Word {
    /// It is in a message of theirs that cecil has.
    Person,
    /// Only the agent says so: it talks with them where cecil does not see it.
    Agent,
}

impl Word {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Person => "person",
            Self::Agent => "agent",
        }
    }
}

/// What the person wrote in the chat cecil keeps for this video.
#[derive(Default)]
pub(crate) struct Chat {
    /// Their messages, each with its time.
    messages: Vec<(String, String)>,
    /// This call comes from the agent of that chat, so whatever they told it is in there.
    inside: bool,
}

impl Chat {
    pub(crate) fn of(state: &AgentState, chats: &ChatManager, caller: &CallerContext) -> Self {
        let Some(id) = state.extra.get("chat").and_then(|chat| chat["id"].as_str()) else {
            return Self::default();
        };
        // The chat's agent runs in the chat's own folder (`agent/chat/<id>/work`).
        let folder = std::path::Path::new(caller.cwd.as_deref().unwrap_or(""));
        let thread = chats.load_thread(id).ok().flatten();
        let messages = thread.into_iter().flat_map(|thread| thread.messages);
        Self {
            messages: messages
                .filter(|message| message.role == ChatRole::User)
                .map(|message| (message.text, message.at))
                .collect(),
            inside: folder.iter().any(|part| part == id),
        }
    }

    /// True when this agent gives a reply the person did not write in the chat since `round`.
    pub(crate) fn never_replied(&self, quote: &str, round: &Value) -> bool {
        let time = |at: &str| DateTime::parse_from_rfc3339(at).ok();
        let shown = round["createdAt"].as_str().and_then(time);
        let since = self.messages.iter().filter(|(_, at)| time(at) >= shown);
        let texts: Vec<String> = since.map(|(text, _)| text.clone()).collect();
        self.inside && !is_said(quote, &texts)
    }
}

/// The person's words a "just start" rests on: what follows it, or "just start" itself. None for
/// any other reason to skip the playback.
pub(crate) fn start_quote(reason: &str) -> Option<&str> {
    static START: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)just start").unwrap());
    let start = START.find(reason)?;
    let after = reason[start.end()..].trim_matches(|c: char| !c.is_alphanumeric());
    Some(if after.is_empty() {
        start.as_str()
    } else {
        after
    })
}

/// Whose word an agent's "just start" is, or None when the call sends none. Refused when the
/// quote is under two words, or when cecil has the agent's chat and the person never wrote it.
pub(crate) fn start_word(
    state: &AgentState,
    settings: &cecil_schema::DashboardSettings,
    doc: Option<&cecil_schema::Document>,
    input: &Value,
    chats: &ChatManager,
    caller: &CallerContext,
) -> Result<Option<Word>, Refusal> {
    let Some(quote) = input["no_playback"].as_str().and_then(start_quote) else {
        return Ok(None);
    };
    let chat = Chat::of(state, chats, caller);
    let mut said = said_elsewhere(state);
    let asks = state.brief.as_ref().map(|b| &b["fields"]["ask"]);
    let asks = asks.and_then(Value::as_array).into_iter().flatten();
    let typed = asks.filter(|ask| ask["typed"] == true);
    said.extend(typed.filter_map(|ask| ask["text"].as_str().map(String::from)));
    said.extend(chat.messages.iter().map(|(text, _)| text.clone()));
    let long_enough = words_of(quote).len() >= 2 || (unspaced(quote) && length(quote) >= 2);
    if crate::notes::by_person(caller) || (long_enough && is_said(quote, &said)) {
        return Ok(Some(Word::Person));
    }
    if long_enough && !chat.inside {
        return Ok(Some(Word::Agent));
    }
    let why = if long_enough {
        let near = closest_sentence(quote, &said);
        let near = Some(near).filter(|near| !near.is_empty());
        let near = near.map_or_else(String::new, |near| format!(" (closest: \"{near}\")"));
        format!("the person never wrote \"{quote}\"{near}")
    } else {
        format!("\"{quote}\" is under two words, too few to know they said it")
    };
    let open = doc.filter(|doc| crate::ideas_stop::stand(state, settings, doc) == Stand::Open);
    let call = open.map_or_else(
        || json!({ "tool": "notes", "input": { "action": "brief" } }),
        |_| crate::ideas_stop::step(state).next_call(),
    );
    Err(Refusal::new(
        "quote_not_said",
        format!("Nothing was saved: {why}. Only their own words, copied from their message, skip the ideas. Send the rest of this call again without no_playback, then show them the ideas."),
    )
    .with("nextCall", call))
}

/// What every answer about the video says while only the agent reports that the person wanted to
/// start at once.
pub(crate) fn agents_word(state: &AgentState) -> Option<String> {
    let start = &state.brief.as_ref()?["noPlayback"];
    let quote = start_quote(start["reason"].as_str()?)?;
    (start["word"] == Word::Agent.as_str()).then(|| {
        format!("no pick of an idea needed: the person said \"{quote}\" (the agent's word for it, cecil has no such message)")
    })
}
