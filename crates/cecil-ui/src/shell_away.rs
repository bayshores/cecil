//! The window's part of coming back to a video (`away.rs`): who is here, the pictures, and the way
//! back to the video.

use cecil_agent::change_pictures::ChangeShown;

use super::*;
use crate::change_view::{ChangeAsk, ChangePair};

impl CecilWorkspaceView {
    /// Follows whether the person has the video in front of them. Called on every draw.
    pub(super) fn aim_away(&mut self, cx: &mut Context<Self>) {
        let here = self.window_active && self.video_on_screen() && !self.state.video_empty();
        let video = (here && !self.state.project.id.is_empty() && !self.films_here())
            .then(|| self.state.project.id.clone());
        let now = i64::try_from(crate::live_bridge::now_epoch_ms()).unwrap_or(i64::MAX);
        let shown = self.away.pairs().to_vec();
        let step = self.away.look(&mut self.state, video.as_deref(), now);
        if self.away.pairs().is_empty() {
            free(shown, cx);
        } else if film::film_grown(&self.state) {
            // The video was asked for, over the whole window.
            self.leave_away(cx);
        }
        if let Some((video, seen)) = step.keep {
            self.send_bridge_cmd(UiCommand::KeepSeen(video, seen));
        }
        if let Some(ask) = step.ask {
            crate::turn_review::refresh_marks(&mut self.state);
            if let Some(bridge) = &self.live_bridge {
                bridge.request_change_pictures(ask, ChangeShown::AFew);
            }
        }
    }

    /// The pictures of what changed while the person was gone.
    pub(super) fn take_away_pictures(
        &mut self,
        ask: &ChangeAsk,
        pairs: Vec<ChangePair>,
        cx: &mut Context<Self>,
    ) {
        let at = (self.state.active_scene_index, self.state.playhead_secs);
        if !pairs.is_empty() {
            self.dissolve_stage();
        }
        free(self.away.keep(ask, pairs, at), cx);
    }

    /// Gives the video back. False when it was there already.
    pub(super) fn leave_away(&mut self, cx: &mut Context<Self>) -> bool {
        let shown = self.away.pairs().to_vec();
        let left = self.away.close();
        free(shown, cx);
        left
    }
}

fn free(pairs: Vec<ChangePair>, cx: &mut Context<CecilWorkspaceView>) {
    for pair in pairs {
        cx.drop_image(pair.before, None);
        cx.drop_image(pair.after, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::away::SeenVersion;
    use cecil_agent::change_pictures::ChangedMoment;

    #[gpui::test]
    fn what_changed_has_the_picture_until_it_is_played_picked_or_closed(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(register_workspace_keybindings);
        let mut state = AppState::demo_populated();
        (state.crew, state.decision, state.board) = (Vec::new(), None, None);
        state.voice = Default::default();
        state.playing = false;
        state.project.rev = 9;
        let id = state.project.id.clone();
        let (view, cx) = cx.add_window_view(|_, cx| {
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        cx.focus(&view);
        cx.update(|window, _| window.activate_window());
        let ask = ChangeAsk {
            project_id: id.clone(),
            before_rev: 4,
            after_rev: 9,
        };
        let come_back = |cx: &mut gpui::VisualTestContext| {
            view.update(cx, |v, cx| {
                v.away = Default::default();
                v.state.playing = false;
                let seen = SeenVersion { rev: 4, at_ms: 1 };
                v.state.seen_versions.insert(id.clone(), seen);
                cx.notify();
            });
            cx.run_until_parked();
            view.update(cx, |v, cx| {
                let picture = || rgba_to_render_image(1, 1, &[0; 4]).expect("a picture");
                let pair = |time_secs| ChangePair {
                    moment: ChangedMoment {
                        scene_index: 0,
                        time_secs,
                    },
                    before: picture(),
                    after: picture(),
                };
                v.take_away_pictures(&ask, vec![pair(0.5), pair(2.0)], cx);
                cx.notify();
            });
            cx.run_until_parked();
            assert!(cx.debug_bounds("away-1").is_some(), "both are there");
        };

        come_back(cx);
        cx.simulate_keystrokes("escape");
        assert!(cx.debug_bounds("away-0").is_none());
        assert!(!view.read_with(cx, |v, _| v.state.playing));

        come_back(cx);
        let second = cx.debug_bounds("away-1").expect("a part").center();
        cx.simulate_click(second, gpui::Modifiers::default());
        assert!(cx.debug_bounds("away-0").is_none());
        view.read_with(cx, |v, _| {
            assert!(v.state.playing);
            assert!((v.state.playhead_secs - 1.0).abs() < 0.3);
        });

        come_back(cx);
        cx.simulate_keystrokes("space");
        assert!(cx.debug_bounds("away-0").is_none(), "Play gives it back");
    }
}
