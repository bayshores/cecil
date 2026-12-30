//! The big picture goes with the one agent at work: to what it looks at, and to what it changed,
//! where the old shot turns into the new one.

use std::sync::Arc;
use std::time::Duration;

use cecil_schema::Document;
use gpui::{Context, RenderImage, Task};

use super::CecilWorkspaceView;
use crate::stage_film::Leaves;
use crate::stage_follow::{FollowMove, follow_move};

/// How long the old shot stands before the new one comes.
const OLD_STANDS: Duration = Duration::from_millis(700);

/// A move of the big picture that is under way.
pub(super) struct Following {
    scene_index: usize,
    time_secs: f64,
    step: Step,
    /// Ends the time the old shot stands.
    _wait: Option<Task<()>>,
}

enum Step {
    /// The old shot is drawn: its version and the scene's place in it.
    Old(Arc<Document>, usize),
    /// The old shot stands on the stage.
    Stands,
    /// The new shot is drawn and comes this way.
    New(Leaves),
}

impl CecilWorkspaceView {
    /// Takes the big picture to what the agent did. `before` is the version shown until now.
    pub(super) fn follow_agent(&mut self, before: Option<Arc<Document>>) {
        let doc = self.shown.document.clone();
        if let Some(doc) = doc.filter(|_| self.state.board.is_none()) {
            let writes = !self.chat_draft.trim().is_empty();
            let target = follow_move(&mut self.state, before.as_deref(), &doc, writes);
            if let Some(target) = target {
                self.go_after_agent(target, before);
            }
        }
        // The picture was the person's while this work lasted.
        if self.state.own_look && !self.state.playing && !self.state.any_agent_working() {
            self.state.own_look = false;
        }
    }

    fn go_after_agent(&mut self, target: FollowMove, before: Option<Arc<Document>>) {
        let scenes = self.state.scenes.len();
        if target.scene_index != self.state.active_scene_index && target.scene_index < scenes {
            self.state.active_scene_index = target.scene_index;
            self.project_active_scene();
            self.document_count += 1;
        }
        self.move_playhead(target.time_secs);
        if target.layer_id.is_some() {
            for layer in &mut self.state.layers {
                layer.selected = target.layer_id.as_ref() == Some(&layer.id);
            }
        }
        let step = match before.zip(target.was) {
            Some((before, was)) => Step::Old(before, was),
            None => Step::New(Leaves::Dissolves),
        };
        self.shown.last_ask = None;
        self.shown.following = Some(Following {
            scene_index: self.state.active_scene_index,
            time_secs: self.state.playhead_secs,
            step,
            _wait: None,
        });
    }

    /// The version and scene the stage draws, when it is not the newest: the old shot of a move.
    pub(super) fn old_shot(&mut self) -> Option<(Arc<Document>, usize)> {
        let state = &self.state;
        let here = |to: &mut Following| {
            to.scene_index == state.active_scene_index
                && to.time_secs == state.playhead_secs
                && !state.playing
        };
        if self.shown.following.as_mut().is_some_and(|to| !here(to)) {
            // The person took the picture.
            self.shown.following = None;
            self.shown.last_ask = None;
        }
        match &self.shown.following.as_ref()?.step {
            Step::Old(document, scene) => Some((Arc::clone(document), *scene)),
            _ => None,
        }
    }

    /// True while the old shot stands: no frame is asked for.
    pub(super) fn old_shot_stands(&self) -> bool {
        let following = self.shown.following.as_ref();
        following.is_some_and(|to| matches!(to.step, Step::Stands))
    }

    /// Puts a frame of the video on the stage, the way the move under way wants it.
    pub(super) fn show_film_frame(
        &mut self,
        image: Arc<RenderImage>,
        (document, time_secs): (&Arc<Document>, f64),
        cx: &mut Context<Self>,
    ) {
        if let Some(to) = &self.shown.following {
            // Closer than a frame of a slow video.
            let same_time = (to.time_secs - time_secs).abs() < 0.05;
            match &to.step {
                Step::Old(old, _) if Arc::ptr_eq(old, document) && same_time => {
                    self.leave_stage(Leaves::Dissolves);
                    let wait = cx.spawn(async move |view, cx| {
                        cx.background_executor().timer(OLD_STANDS).await;
                        let _ = view.update(cx, |view, cx| {
                            if let Some(to) = &mut view.shown.following {
                                to.step = Step::New(Leaves::Wipes);
                                view.shown.last_ask = None;
                                cx.notify();
                            }
                        });
                    });
                    if let Some(to) = &mut self.shown.following {
                        (to.step, to._wait) = (Step::Stands, Some(wait));
                    }
                }
                Step::New(how) if same_time => {
                    self.leave_stage(*how);
                    self.shown.following = None;
                }
                // A frame that was asked for before the move.
                _ => return,
            }
        }
        self.shown.picture = Some(image);
    }
}
