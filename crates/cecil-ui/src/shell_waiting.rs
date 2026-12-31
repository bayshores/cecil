//! Editing and moving the messages that wait for the agent's turn to end.

use super::*;
use crate::state::EditingQueued;

/// What the app wrote in front of the person's words: the clips they had picked, or the drawing.
const PICKED: [&str; 2] = ["[Selected on timeline: ", "[About the drawing "];

impl CecilWorkspaceView {
    /// Puts a waiting message in the message box. None is sent while it is edited.
    pub(super) fn edit_queued(&mut self, id: &str) {
        if self.engine_off() {
            return;
        }
        self.cancel_queued_edit();
        let Some(item) = self.state.queued_messages.iter().find(|q| q.id == id) else {
            return;
        };
        let (picked, words) = match item.text.split_once("]\n") {
            Some((picked, words)) if PICKED.iter().any(|tag| picked.starts_with(tag)) => {
                (format!("{picked}]\n"), words)
            }
            _ => (String::new(), item.text.as_str()),
        };
        let words = words.to_string();
        self.state.editing_queued = Some(EditingQueued {
            id: id.to_string(),
            picked,
            draft: std::mem::replace(&mut self.chat_draft, words.clone()),
        });
        self.show_draft(words);
        self.send_bridge_cmd(UiCommand::HoldQueuedChat {
            queued_id: id.to_string(),
        });
    }

    /// Edits the newest waiting message.
    pub(super) fn edit_newest_queued(&mut self) -> bool {
        let newest = self.state.queued_messages.last().map(|q| q.id.clone());
        if let Some(id) = &newest {
            self.edit_queued(id);
        }
        newest.is_some()
    }

    /// Saves the edited words in the message's place in the line. False when none is edited.
    pub(super) fn save_queued_edit(&mut self) -> bool {
        if self.state.editing_queued.is_none() {
            return false;
        }
        let words = self.chat_draft.trim().to_string();
        if words.is_empty() {
            // Nothing to send: the message stays as it was.
            return self.cancel_queued_edit();
        }
        if let Some(edit) = self.state.editing_queued.take() {
            let text = format!("{}{words}", edit.picked);
            for item in &mut self.state.queued_messages {
                if item.id == edit.id {
                    item.text.clone_from(&text);
                }
            }
            self.chat_draft = edit.draft;
            self.send_bridge_cmd(UiCommand::ReleaseQueuedChat { text: Some(text) });
        }
        true
    }

    /// Leaves the edited message as it was. False when none is edited.
    pub(super) fn cancel_queued_edit(&mut self) -> bool {
        let Some(edit) = self.state.editing_queued.take() else {
            return false;
        };
        self.chat_draft = edit.draft;
        self.send_bridge_cmd(UiCommand::ReleaseQueuedChat { text: None });
        true
    }

    /// After news from the engine: an edit ends when the window shows another video, or when its
    /// message is gone. Then the words stay in the message box.
    pub(super) fn keep_queued_edit(&mut self, edit: Option<EditingQueued>, same_video: bool) {
        let Some(edit) = edit else {
            return;
        };
        if !same_video {
            self.state.editing_queued = Some(edit);
            self.cancel_queued_edit();
        } else if !self.state.queued_messages.iter().any(|q| q.id == edit.id) {
            self.state.editing_queued = None;
        }
    }

    pub(super) fn move_queued(&mut self, id: String, to: usize) {
        let queued = &mut self.state.queued_messages;
        let Some(from) = queued.iter().position(|q| q.id == id) else {
            return;
        };
        let to = to.min(queued.len() - 1);
        if from == to {
            return;
        }
        let item = queued.remove(from);
        queued.insert(to, item);
        self.send_bridge_cmd(UiCommand::MoveQueuedChat { queued_id: id, to });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::tests::TestEngine;

    /// Edit puts the words in the message box and gives the half-typed note back after it. Escape
    /// leaves the message as it was, and the agent goes on.
    #[gpui::test]
    fn a_waiting_message_is_edited_in_the_note_box_and_moved(cx: &mut gpui::TestAppContext) {
        let (_engine, bridge, mut sent) = TestEngine::start("cecil-edit-waiting");
        let (view, cx) = cx.add_window_view(|_, cx| {
            let state = crate::fixtures::fixture("up-next").expect("the fixture");
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        let order = |v: &CecilWorkspaceView| {
            let ids = v.state.queued_messages.iter().map(|q| q.id.clone());
            ids.collect::<Vec<_>>()
        };
        view.update_in(cx, |v, window, cx| {
            v.live_bridge = Some(bridge);
            v.state.editing_queued = None;
            v.state.queued_messages[1].text =
                format!("{}\"Logo\" (layer:l1)]\nuse blue", PICKED[0]);
            v.chat_draft = "half a thought".into();
            v.handle_drawer_event(DrawerEvent::EditQueued("q2".into()), window, cx);
            assert_eq!(v.chat_draft, "use blue");
            v.chat_draft = "use red".into();
            v.handle_drawer_event(DrawerEvent::SendChat, window, cx);
            assert_eq!(v.chat_draft, "half a thought");
            assert!(
                v.state.queued_messages[1]
                    .text
                    .ends_with("(layer:l1)]\nuse red")
            );
            v.handle_drawer_event(
                DrawerEvent::MoveQueued {
                    id: "q2".into(),
                    to: 0,
                },
                window,
                cx,
            );
            assert_eq!(order(v), ["q2", "q1"]);
            v.chat_draft.clear();
            v.focus_text_field(ActiveTextField::ChatComposer, window, cx);
        });
        cx.simulate_keystrokes("alt-up");
        view.read_with(cx, |v, _| assert_eq!(v.chat_draft, "make the logo smaller"));
        cx.simulate_keystrokes("escape");
        view.read_with(cx, |v, _| {
            assert_eq!(v.chat_draft, "");
            assert!(v.state.editing_queued.is_none() && v.state.any_agent_working());
        });
        let hold = |id: &str| UiCommand::HoldQueuedChat {
            queued_id: id.into(),
        };
        let release = |text: Option<&str>| UiCommand::ReleaseQueuedChat {
            text: text.map(str::to_string),
        };
        let moved = UiCommand::MoveQueuedChat {
            queued_id: "q2".into(),
            to: 0,
        };
        let red = "[Selected on timeline: \"Logo\" (layer:l1)]\nuse red";
        for wanted in [
            hold("q2"),
            release(Some(red)),
            moved,
            hold("q1"),
            release(None),
        ] {
            assert_eq!(sent.try_recv().ok(), Some(wanted));
        }
    }
}
