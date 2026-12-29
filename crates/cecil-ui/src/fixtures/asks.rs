//! The Export panel and the question before an undo, over the finished video.

use super::fixture;
use crate::state::{AppState, OverlayState};
use crate::undo_ask::UndoQuestion;

pub(super) fn moment(name: &str) -> Option<AppState> {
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
