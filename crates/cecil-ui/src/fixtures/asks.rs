//! The Export panel, the question before an undo, and the quick questions of a new video.

use super::{ask, fixture, say};
use crate::state::{AnsweredQuestion, AppState, DecisionKind, OverlayState, QuickAsk};
use crate::undo_ask::UndoQuestion;

/// A new video whose first questions were answered: `quick-who`, `quick-look`,
/// `quick-several` or `quick-material`.
fn quick(name: &str) -> Option<AppState> {
    let mut s = fixture("empty").ok()?;
    s.project.title = "cecil trailer".into();
    (s.scenes.iter_mut()).for_each(|scene| scene.empty = true);
    say(&mut s, true, "make me a cecil trailer");
    let first = "I'll ask three quick questions, then start on the video.";
    say(&mut s, false, first);
    let answered = |s: &mut AppState, question: &str, answer: &str| {
        say(s, true, answer);
        let last = s.chat_messages.last_mut();
        if let Some(message) = last {
            message.answers = Some(AnsweredQuestion {
                id: message.id.clone(),
                question: question.into(),
                can_change: true,
            });
        }
    };
    let kind = DecisionKind::TryQuestion;
    if name == "quick-who" {
        let people = [
            ("People who build apps", ""),
            ("People who post videos", ""),
        ];
        ask(&mut s, kind, "Who is this video for?", &people);
        return Some(s);
    }
    answered(&mut s, "Who is this video for?", "People who build apps");
    let how = "How should the video feel?";
    if name == "quick-material" {
        answered(&mut s, how, "Loud and fast");
        let ways = [
            (cecil_agent::needs::HAVE_IT, ""),
            (
                "No, use the website cecil.run",
                "You won't see the app in the video.",
            ),
        ];
        let asks = "Do you have a screen recording of someone using cecil?";
        ask(&mut s, DecisionKind::Material, asks, &ways);
        let options = s.decision.iter_mut().flat_map(|asked| &mut asked.options);
        options.for_each(|option| option.recommended = false);
        return Some(s);
    }
    if name == "quick-look" {
        let feels = [
            ("Calm and slow", ""),
            ("Loud and fast", ""),
            ("A bit weird", ""),
        ];
        ask(&mut s, kind, how, &feels);
    } else if name == "quick-one" {
        let answers = [
            (
                "Yes, like this",
                "Every shot of the ride gets drawn this well.",
            ),
            ("No, change it", "Type what still looks wrong."),
        ];
        ask(
            &mut s,
            kind,
            "Should the whole ride be drawn like this?",
            &answers,
        );
    } else {
        answered(&mut s, how, "Loud and fast");
        let shown = [
            ("Someone typing one line", ""),
            ("The app asking questions", ""),
            ("The finished video", ""),
        ];
        ask(&mut s, kind, "What should the video show?", &shown);
    }
    let decision = s.decision.as_mut()?;
    let several = name == "quick-several";
    decision.quick = QuickAsk {
        several,
        picked: if several { vec![0, 1] } else { Vec::new() },
        clips: !several,
        one_picture: name == "quick-one",
        wrote: None,
    };
    for (index, option) in decision.options.iter_mut().enumerate() {
        option.recommended = !several && index == usize::from(name != "quick-one");
    }
    decision.watched_index = 1;
    Some(s)
}

pub(super) fn moment(name: &str) -> Option<AppState> {
    if matches!(
        name,
        "quick-who" | "quick-look" | "quick-one" | "quick-several" | "quick-material"
    ) {
        return quick(name);
    }
    let mut s = fixture("finished").ok()?;
    match name {
        "export" => s.overlay = OverlayState::RenderMenu { others: false },
        "export-others" => s.overlay = OverlayState::RenderMenu { others: true },
        "undo-question" => {
            s.voice.inline_confirm_prompt = Some(UndoQuestion {
                words: "Should I undo the bigger title?".into(),
                turn_id: Some("T3".into()),
            });
        }
        _ => return None,
    }
    Some(s)
}
