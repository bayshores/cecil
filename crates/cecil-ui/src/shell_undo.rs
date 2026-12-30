//! Asking before an undo, and what the answer does.

use super::*;
use crate::undo_ask::UndoQuestion;

impl CecilWorkspaceView {
    /// Asks before an undo. The engine knows what it would take back, and answers with the question
    /// (`LiveEvent::AskUndo`).
    pub(super) fn ask_undo(&mut self) {
        if self.live_bridge.is_some() {
            self.send_bridge_cmd(UiCommand::AskUndo);
        } else {
            self.state.voice.inline_confirm_prompt = Some(UndoQuestion::plain());
        }
    }

    /// Takes back the edit the person was asked about, never a newer one.
    pub(super) fn undo_asked_edit(&mut self) {
        let asked = self.state.voice.inline_confirm_prompt.take();
        self.state.status_flash = Some("Reverted the last edit.".to_string());
        self.send_bridge_cmd(match asked.and_then(|question| question.turn_id) {
            Some(turn_id) => UiCommand::RevertTurn { turn_id },
            None => UiCommand::UndoLastEdit,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export_menu::ExportChoice;
    use crate::fixtures::fixture;
    use crate::shell::tests::TestEngine;

    #[gpui::test]
    fn an_undo_takes_back_the_edit_it_asked_about_or_opens_older_moments(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_engine, bridge, mut sent) = TestEngine::start("cecil-ask-undo");
        let (view, cx) = cx.add_window_view(|_, cx| {
            let state = fixture("finished").expect("the fixture");
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        view.update(cx, |v, cx| {
            v.live_bridge = Some(bridge.clone());
            v.state.voice.can_undo = true;
            v.handle_stage_event(StageEvent::Undo, cx);
            assert!(matches!(sent.try_recv(), Ok(UiCommand::AskUndo)));
            let question = UndoQuestion {
                words: "Should I undo the bigger title?".into(),
                turn_id: Some("T3".into()),
            };
            let project_id = v.state.project.id.clone();
            bridge.tell(LiveEvent::AskUndo {
                project_id: "another".into(),
                question: UndoQuestion::plain(),
            });
            v.drain_live_events(cx);
            assert_eq!(v.state.voice.inline_confirm_prompt, None);
            bridge.tell(LiveEvent::AskUndo {
                project_id,
                question: question.clone(),
            });
            v.drain_live_events(cx);
            assert_eq!(v.state.voice.inline_confirm_prompt, Some(question.clone()));

            while sent.try_recv().is_ok() {}
            v.handle_stage_event(StageEvent::ConfirmUndo, cx);
            assert_eq!(v.state.voice.inline_confirm_prompt, None);
            assert!(matches!(
                sent.try_recv(),
                Ok(UiCommand::RevertTurn { turn_id }) if turn_id == "T3"
            ));

            v.state.voice.inline_confirm_prompt = Some(question);
            v.handle_stage_event(StageEvent::GoBackFurther, cx);
            assert_eq!(v.state.voice.inline_confirm_prompt, None);
            assert!(matches!(v.state.overlay, OverlayState::Rewind { .. }));
            assert!(sent.try_recv().is_err(), "nothing is undone yet");
        });
    }

    /// Tab goes to each way to save (backwards it comes to them first), and Enter picks it.
    #[gpui::test]
    fn every_way_to_save_is_reached_with_the_keyboard(cx: &mut gpui::TestAppContext) {
        let (_engine, bridge, mut sent) = TestEngine::start("cecil-export-keys");
        cx.update(register_workspace_keybindings);
        let (mut opened, mut saved) = (false, Vec::new());
        for others in [false, true] {
            let name = if others { "export-others" } else { "export" };
            for back in 1..8 {
                // A new window each time: no panel of the press before is still on its way out.
                let (view, cx) = cx.add_window_view(|_, cx| {
                    let state = fixture(name).expect("the fixture");
                    CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
                });
                cx.simulate_resize(gpui::size(px(1280.0), px(800.0)));
                view.update_in(cx, |v, window, cx| {
                    v.live_bridge = Some(bridge.clone());
                    window.focus(&v.focus_handle, cx);
                });
                cx.run_until_parked();
                // The panel is over the rest of the window, so its controls come last.
                cx.simulate_keystrokes(&"shift-tab ".repeat(back));
                cx.simulate_keystrokes("enter");
                // A button acts when the key comes up again.
                cx.simulate_event(gpui::KeyUpEvent {
                    keystroke: gpui::Keystroke::parse("enter").expect("enter"),
                });
                let open = OverlayState::RenderMenu { others: true };
                opened |= !others && view.read_with(cx, |v, _| v.state.overlay == open);
                while let Ok(command) = sent.try_recv() {
                    if let UiCommand::StartRender { choice, .. } = command {
                        saved.push(choice);
                    }
                }
            }
        }
        assert!(opened, "Other formats opens");
        for choice in [ExportChoice::Video]
            .into_iter()
            .chain(ExportChoice::OTHERS)
        {
            assert!(saved.contains(&choice), "{choice:?} in {saved:?}");
        }
    }
    /// The button for changes nobody looked at yet stands in the row with Play, whole and on
    /// nothing else.
    #[gpui::test]
    fn the_button_for_new_changes_covers_nothing(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut state = AppState::demo_populated();
            state.settings.reduce_motion = true;
            for agent in &mut state.crew {
                agent.working = false;
            }
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        for (w, h) in [(1280.0, 800.0), (900.0, 700.0), (640.0, 520.0)] {
            cx.simulate_resize(gpui::size(px(w), px(h)));
            view.update(cx, |view, cx| {
                view.state.unread_changes_count = 2;
                cx.notify();
            });
            cx.run_until_parked();
            let new = cx.debug_bounds("stage-mark-seen").expect("the button");
            let play = cx.debug_bounds("stage-play").expect("Play");
            let (row, middle) = (play.center().y, new.center().y);
            assert!(
                (row - middle).abs() < px(3.0),
                "{w}: {new:?} beside {play:?}"
            );
            assert!(new.left() > play.right(), "{w}: {new:?} {play:?}");
            if let Some(lock) = cx.debug_bounds("stage-lock-beat") {
                assert!(new.right() <= lock.left(), "{w}: {new:?} {lock:?}");
            }
            if let Some(full) = cx.debug_bounds("stage-full-screen") {
                assert!(full.right() <= px(w), "{w}: {full:?}");
            }
        }
        cx.simulate_resize(gpui::size(px(1280.0), px(800.0)));
        cx.run_until_parked();
        let new = cx.debug_bounds("stage-mark-seen").expect("the button");
        cx.simulate_click(new.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        view.read_with(cx, |view, _| assert_eq!(view.state.unread_changes_count, 0));
    }
}
