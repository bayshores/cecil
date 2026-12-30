//! The question before an undo: what it takes back in plain words, "Undo", "Keep it" and the way to
//! an older moment. The words come from the edit itself (`live_bridge::undo_words`).

use gpui::{App, Div, FontWeight, ParentElement, Styled, Window, div, prelude::*, px};
use serde::{Deserialize, Serialize};

use crate::cinema::{Button, ButtonSize, button, ink};
use crate::stage::{StageEvent, StageEventHandler};
use crate::state::{AppState, UndoTurn};
use crate::theme::CecilTheme;

/// An undo the person is asked about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoQuestion {
    /// "Should I undo the bigger title?"
    pub words: String,
    /// The turn it takes back, so that "Undo" never takes back a newer edit than the one asked
    /// about; `None` when the edit has none.
    pub turn_id: Option<String>,
}

impl UndoQuestion {
    /// The question when nothing more is known about the last edit.
    pub fn plain() -> Self {
        Self {
            words: "Should I undo the last change?".to_string(),
            turn_id: None,
        }
    }
}

/// Undo, Keep it, and Go back further while there is an earlier note to go back to.
pub(crate) fn undo_answers(
    state: &AppState,
    size: ButtonSize,
    theme: &CecilTheme,
    on_event: Option<&StageEventHandler>,
) -> Div {
    let answer =
        |id: &'static str, label: &'static str, event: StageEvent| -> Button {
            let on_event = on_event.cloned();
            let undoes = matches!(event, StageEvent::ConfirmUndo);
            button(id, label, theme).size(size).on_click(
                move |_, window: &mut Window, cx: &mut App| match &on_event {
                    Some(handler) => handler(event.clone()),
                    // Without a handler (tests), undo goes out as an action.
                    None if undoes => window.dispatch_action(Box::new(UndoTurn), cx),
                    None => {}
                },
            )
        };
    let further = !crate::overlays::rewindable_messages(state).is_empty();
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(8.0))
        .child(
            answer("voice-confirm-undo", "Undo", StageEvent::ConfirmUndo)
                .glow(theme.err)
                .lit(0.5)
                .spoken("Undo this change"),
        )
        .child(answer(
            "voice-cancel-undo",
            "Keep it",
            StageEvent::CancelUndo,
        ))
        .when(further, |row| {
            row.child(answer(
                "voice-go-back-further",
                "Go back further",
                StageEvent::GoBackFurther,
            ))
        })
}

/// The question and its answers on the right of the row under the film. In a `tight` row the
/// question takes two lines before it is cut.
pub(crate) fn undo_row(
    question: &UndoQuestion,
    state: &AppState,
    tight: bool,
    theme: &CecilTheme,
    on_event: Option<&StageEventHandler>,
) -> Div {
    let size = if tight {
        ButtonSize::Small
    } else {
        ButtonSize::Medium
    };
    div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(if tight { 12.0 } else { 30.0 }))
        .child(
            div()
                .min_w_0()
                .text_size(px(if tight { 15.0 } else { 18.0 }))
                .line_height(gpui::relative(1.2))
                .line_clamp(2)
                .font_weight(FontWeight::MEDIUM)
                .text_color(ink(theme))
                .child(crate::reach::says(question.words.clone())),
        )
        .child(undo_answers(state, size, theme, on_event))
}
