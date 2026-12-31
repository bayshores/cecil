//! Picking one of a few versions the agent made: which clips are read, which one plays on the big
//! picture, and how one picture there dissolves into the next. How the choices look is in
//! `stage_choices.rs`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, IntoElement, RenderImage, Task, Window, div, prelude::*, px};

use super::CecilWorkspaceView;
use super::message::ToSend;
use crate::choice_clips::{ChoiceClips, ChoiceFrame};
use crate::live_bridge::{UiCommand, with_frame_tag};
use crate::mix_choices::{Heard, MixView};
use crate::motion::{MotionSpec, SoftValue, now};
use crate::stage_choices::ChoiceParts;
use crate::stage_film::Leaves;
use crate::stage_sound::ClipSound;
use crate::state::DecisionTarget;
use crate::theme::{CecilTheme, Geometry};

const DISSOLVE: Duration = Duration::from_millis(400);
const WIPE: Duration = Duration::from_millis(900);

/// What the window keeps while the agent asks for a pick.
pub(super) struct ChoiceView {
    round: Option<DecisionTarget>,
    clips: Option<ChoiceClips>,
    /// The file of each choice.
    files: Vec<PathBuf>,
    /// The person pressed a choice: it is heard when it starts.
    hears: bool,
    /// The sound output has a choice's sound, not the video's.
    has_sound: bool,
    task: Option<Task<()>>,
    /// One place per choice; the outer `None` is a choice that has no clip.
    pictures: Vec<Option<Option<Arc<RenderImage>>>>,
    /// The choice to play as soon as the window is in front.
    wants: Option<usize>,
    /// The choice that plays now.
    plays: Option<usize>,
    /// A choice is on the big picture, not the film.
    on_stage: bool,
    /// 1 = the choices stand where the row and the timeline were.
    shown: SoftValue,
    /// The two mixes of a song, once their clips were read.
    heard: Option<Arc<Heard>>,
    /// The second of the mixes that is heard, also after a switch.
    at: f64,
    /// The picture that leaves the stage, over the one that came.
    leaving: Option<(Arc<RenderImage>, SoftValue, Leaves)>,
    /// Brings a question back that nobody answered (`ask_again_later`).
    message_wait: Option<Task<()>>,
}

impl ChoiceView {
    pub fn new(picking: bool) -> Self {
        Self {
            round: None,
            clips: None,
            files: Vec::new(),
            hears: false,
            has_sound: false,
            task: None,
            pictures: Vec::new(),
            wants: None,
            plays: None,
            on_stage: false,
            shown: SoftValue::fade(if picking { 1.0 } else { 0.0 }, MotionSpec::REVEAL),
            heard: None,
            at: 0.0,
            leaving: None,
            message_wait: None,
        }
    }
}

/// The color of a picture's first pixel.
fn edge_color(picture: &RenderImage) -> Option<gpui::Hsla> {
    let bgra: [u8; 4] = picture.as_bytes(0)?.get(..4)?.try_into().ok()?;
    let part = |at: usize| f32::from(bgra[at]) / 255.0;
    let color = gpui::Rgba {
        r: part(2),
        g: part(1),
        b: part(0),
        a: 1.0,
    };
    Some(color.into())
}

/// How long a question steps back for what the person wrote, when no agent says a word.
const MESSAGE_WAIT: std::time::Duration = std::time::Duration::from_secs(3 * 60);

impl CecilWorkspaceView {
    /// The agent waits with a question open: a message goes to it now, whichever button sent it, and
    /// the agent works out whether it answers the question. False when the message goes the usual way.
    pub(super) fn write_to_question(&mut self, note: &ToSend) -> bool {
        let asked = self.state.decision.as_ref().map(|open| open.target.clone());
        let takes = self.state.words_go_to_question() && self.state.filming.is_none();
        let Some(question) = asked.filter(|_| takes) else {
            return false;
        };
        let quick = self.state.asks_quick();
        // A made version has no moment of the video to point at.
        let text = match self.state.picks_on_film() || quick {
            true => note.for_agent.clone(),
            false => with_frame_tag(&note.for_agent, note.frame_time, note.range),
        };
        self.show_as_said(note.text.clone(), None);
        if quick {
            // Its own words are one more answer to a quick question.
            let thanks = crate::decision::THANKS.to_string();
            self.answer_open_decision(None, Some(false), Some(text), thanks);
        } else {
            self.state.note_reading();
            self.send_bridge_cmd(UiCommand::WriteBack { question, text });
        }
        true
    }

    /// Nobody answered what the person wrote: the question stands there again.
    pub(super) fn ask_again_later(&mut self, cx: &mut Context<Self>) {
        let asked = self.state.decision.as_ref().map(|open| open.target.clone());
        self.choices.message_wait = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(MESSAGE_WAIT).await;
            let _ = weak.update(cx, |view, cx| {
                let open = view.state.video.decision.as_mut();
                if let Some(open) = open.filter(|open| Some(&open.target) == asked.as_ref()) {
                    open.quick.wrote = None;
                    cx.notify();
                }
            });
        }));
    }

    /// Starts and ends the reading of a round's clips. Called on every draw of the window.
    pub(super) fn aim_choices(
        &mut self,
        window: &mut Window,
        reduce_motion: bool,
        cx: &mut Context<Self>,
    ) {
        let picking = self.state.picks_on_film() && self.video_on_screen();
        let plays = self.state.plays_choices() && self.video_on_screen();
        let decision = self.state.decision.as_ref().filter(|_| plays);
        let round = decision.map(|decision| decision.target.clone());
        if round != self.choices.round {
            self.choices.clips = None;
            self.choices.task = None;
            self.choices.plays = None;
            let letters: Vec<char> = decision
                .map(|decision| decision.options.iter().map(|o| o.letter).collect())
                .unwrap_or_default();
            let by_ear = decision.is_some_and(|decision| !decision.mixes.is_empty());
            self.silence_choice();
            (self.choices.heard, self.choices.at) = (None, 0.0);
            self.choices.pictures.clear();
            if let (Some(round), Some(bridge)) = (&round, &self.live_bridge) {
                let folder = cecil_agent::try_clips::clips_dir(
                    &bridge.service().config().data_dir,
                    &round.project_id,
                );
                let files: Vec<_> = letters
                    .iter()
                    .map(|letter| {
                        folder.join(cecil_agent::try_clips::clip_name(
                            &round.item_id,
                            &letter.to_string(),
                        ))
                    })
                    .collect();
                self.choices.pictures = files.iter().map(|f| f.is_file().then_some(None)).collect();
                self.choices.files.clone_from(&files);
                if by_ear {
                    let clips = files.clone();
                    let read = cx.background_spawn(async move { Heard::read(&clips) });
                    let asked = Some(round.clone());
                    cx.spawn(async move |weak, cx| {
                        let heard = read.await;
                        let _ = weak.update(cx, |view, cx| {
                            if view.choices.round == asked {
                                view.choices.heard = Some(Arc::new(heard));
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }
                let (clips, mut frames) = ChoiceClips::start(files);
                self.choices.clips = Some(clips);
                self.choices.task = Some(cx.spawn(async move |weak, cx| {
                    while let Some(frame) = frames.recv().await {
                        let alive = weak.update(cx, |view, cx| {
                            view.take_choice_frame(frame);
                            cx.notify();
                        });
                        if alive.is_err() {
                            break;
                        }
                    }
                }));
            } else if round.is_some() {
                if by_ear {
                    self.choices.heard = Some(Arc::new(crate::fixtures::song::heard()));
                    self.choices.at = 7.6;
                }
                self.choices.pictures = (0..letters.len())
                    .map(|index| crate::fixtures::fixture_choice_picture(index).map(Some))
                    .collect();
            }
            if round.is_none() {
                // The film's own frame takes the big picture back.
                self.shown.last_ask = None;
            }
            self.choices.round = round;
            self.watch_first_choice();
        }
        if let Some(clips) = &self.choices.clips {
            if !self.window_active {
                // It waits while the window is at the back, and goes on in front, without sound.
                if let Some(index) = self.choices.plays.take() {
                    clips.stop();
                    if !self.by_ear() {
                        self.choices.wants.get_or_insert(index);
                    }
                    self.silence_choice();
                }
            } else if let Some(index) = self.choices.wants.take() {
                let heard = std::mem::take(&mut self.choices.hears);
                let file = self.choices.files.get(index).filter(|_| heard);
                let sound = (file.zip(self.sound.as_mut())).map(|(file, out)| out.set_clip(file));
                let sound = sound.map(|sound| Box::new(sound) as Box<dyn ClipSound>);
                self.choices.has_sound |= sound.is_some();
                let by_ear = self.by_ear();
                let once_from = by_ear.then_some(self.choices.at);
                clips.play(index, reduce_motion && !by_ear, sound, once_from);
                self.choices.plays = Some(index);
            }
        }
        if self.choices.has_sound
            && let Some(problem) = self
                .sound
                .as_ref()
                .and_then(|out| out.take_problems().pop())
        {
            self.state.status_flash = Some(problem);
        }
        self.choices
            .shown
            .set(if picking { 1.0 } else { 0.0 }, now());
        self.choices.shown.sample(window, reduce_motion);
        if let Some((_, share, _)) = &mut self.choices.leaving
            && share.sample(window, reduce_motion) <= 0.004
        {
            self.choices.leaving = None;
        }
    }

    /// Ends the sound of a choice and gives the sound output back to the video.
    fn silence_choice(&mut self) {
        self.choices.hears = false;
        if std::mem::take(&mut self.choices.has_sound) {
            if let Some(sound) = &self.sound {
                sound.pause();
            }
            // The video's sound is sent again before it plays.
            self.sound_document = 0;
        }
    }

    /// A new round begins on the choice the state names, or on the first one that has a clip.
    fn watch_first_choice(&mut self) {
        let named = self.state.decision.as_ref().map(|d| d.watched_index);
        let has_clip = |index: &usize| matches!(self.choices.pictures.get(*index), Some(Some(_)));
        let first = named
            .filter(has_clip)
            .or_else(|| (0..self.choices.pictures.len()).find(has_clip));
        if let Some(index) = first {
            self.watch_choice(index);
        }
    }

    /// The choices are mixes of one song.
    fn by_ear(&self) -> bool {
        (self.state.decision.as_ref()).is_some_and(|decision| !decision.mixes.is_empty())
    }

    /// Play and Pause while two mixes wait for a pick. False when there are none.
    pub(super) fn toggle_mix(&mut self) -> bool {
        if !self.by_ear() || !self.state.plays_choices() {
            return false;
        }
        if self.choices.plays.take().is_some() {
            if let Some(clips) = &self.choices.clips {
                clips.stop();
            }
            self.silence_choice();
        } else {
            let watched = self.state.decision.as_ref().map(|d| d.watched_index);
            self.hear_choice(watched.unwrap_or(0));
        }
        true
    }

    /// The person pressed the film over the mixes: they are heard from there on.
    pub(super) fn hear_mix_from(&mut self, share: f32) {
        let seconds = self.choices.heard.as_ref().map_or(0.0, |h| h.seconds);
        self.choices.at = f64::from(share) * seconds;
        let watched = self.state.decision.as_ref().map(|d| d.watched_index);
        self.hear_choice(watched.unwrap_or(0));
    }

    /// The person pressed a choice: it plays on the big picture with its sound, from its start, or
    /// from where the other mix was.
    pub(super) fn hear_choice(&mut self, index: usize) {
        self.choices.plays = None;
        self.choices.hears = true;
        self.watch_choice(index);
    }

    /// A choice plays on the big picture.
    fn watch_choice(&mut self, index: usize) {
        let Some(decision) = &mut self.state.decision else {
            return;
        };
        if index >= decision.options.len() {
            return;
        }
        decision.watched_index = index;
        // A mix only plays once it is pressed: it is there to be heard.
        let waits = self.by_ear() && !self.choices.hears;
        if self.choices.clips.is_some() && self.choices.plays != Some(index) && !waits {
            self.choices.wants = Some(index);
        }
        if let Some(Some(Some(picture))) = self.choices.pictures.get(index) {
            self.show_still_choice(picture.clone());
        }
    }

    /// The small picture of a choice stands on the stage until its clip plays, so the stage is
    /// never empty: not while the clip opens, and not in a window at the back.
    fn show_still_choice(&mut self, picture: Arc<RenderImage>) {
        if self.choices.plays.is_none() {
            self.dissolve_stage();
            self.show_stage_image(Some(picture));
            self.choices.on_stage = true;
        }
    }

    fn take_choice_frame(&mut self, frame: ChoiceFrame) {
        match frame {
            ChoiceFrame::Small(index, image) => {
                if let Some(place) = self.choices.pictures.get_mut(index) {
                    *place = Some(Some(image.clone()));
                }
                let watched = self.state.decision.as_ref().map(|d| d.watched_index);
                if watched == Some(index) && self.state.plays_choices() && !self.choices.on_stage {
                    self.show_still_choice(image);
                }
            }
            ChoiceFrame::Large {
                index,
                first,
                at,
                image,
            } => {
                let watched = self.state.decision.as_ref().map(|d| d.watched_index);
                if watched != Some(index) || !self.state.plays_choices() {
                    return;
                }
                self.choices.at = at;
                if first {
                    self.dissolve_stage();
                }
                self.choices.on_stage = true;
                self.show_stage_image(Some(image));
            }
            ChoiceFrame::Over(index) if self.choices.plays == Some(index) => {
                self.choices.plays = None;
                self.choices.at = 0.0;
                self.silence_choice();
            }
            ChoiceFrame::Over(_) => {}
        }
    }

    /// Keeps the picture on the stage for a moment, over the one that is shown next.
    pub(super) fn dissolve_stage(&mut self) {
        self.leave_stage(Leaves::Dissolves);
    }

    pub(super) fn leave_stage(&mut self, how: Leaves) {
        let Some(old) = self.stage_picture() else {
            return;
        };
        let mut share = match how {
            Leaves::Dissolves => SoftValue::fade(1.0, DISSOLVE),
            Leaves::Wipes => SoftValue::new(1.0, WIPE),
        };
        share.set(0.0, now());
        self.choices.leaving = Some((old, share, how));
    }

    /// The film's own frame was drawn; it takes the big picture back from a choice.
    pub(super) fn film_is_back(&mut self) {
        if std::mem::take(&mut self.choices.on_stage) {
            self.dissolve_stage();
        }
    }

    /// A choice has the big picture: the film's frame is not asked for.
    pub(super) fn choice_on_stage(&self) -> bool {
        self.choices.on_stage && self.choices.round.is_some()
    }

    /// The picture that leaves the stage and how much of it is left.
    pub(super) fn leaving_picture(&self) -> Option<(Arc<RenderImage>, f32, Leaves)> {
        self.choices
            .leaving
            .as_ref()
            .map(|(old, share, how)| (old.clone(), share.value_at(now()), *how))
    }

    /// While a question's clips play, the whole place of the film has the color at the edge of
    /// the clip. It dissolves with the clip.
    pub(super) fn choice_mat(&self, (w, h): (f32, f32)) -> Option<gpui::Div> {
        if !self.state.asks_quick() || !self.choice_on_stage() {
            return None;
        }
        let mat = |picture: &Arc<RenderImage>| {
            let color = edge_color(picture)?;
            Some(div().absolute().inset_0().rounded(px(8.0)).bg(color))
        };
        let new = self.stage_picture().as_ref().and_then(mat);
        let old = self.leaving_picture();
        let old = old.and_then(|(old, left, _)| Some(mat(&old)?.opacity(left)));
        let (top, side) = (62.0, crate::stage::FILM_SIDE);
        let place = div()
            .absolute()
            .top(px(top))
            .left(px(side))
            .w(px((w - 2.0 * side).max(0.0)))
            .h(px((h - top - Geometry::PANEL_PAD).max(0.0)));
        Some(place.children(new).children(old))
    }

    /// The small pictures of the choices, one place each.
    pub(super) fn choice_pictures(&self) -> &crate::quick_ask::Pictures {
        &self.choices.pictures
    }

    pub(super) fn choices_shown(&self) -> f32 {
        self.choices.shown.value_at(now())
    }

    /// The choices over the transport row's and the timeline's place. `ask_here`: the side panel
    /// is shut or too low to ask the question.
    pub(super) fn film_choices(
        &self,
        theme: &CecilTheme,
        (w, h): (f32, f32),
        ask_here: bool,
    ) -> impl IntoElement + use<> {
        let picking = self.choices.round.is_some() && self.state.picks_on_film();
        let parts = self
            .state
            .decision
            .clone()
            .filter(|_| picking)
            .map(|decision| ChoiceParts {
                decision,
                pictures: self.choices.pictures.clone(),
                mix: MixView {
                    heard: self.choices.heard.clone().unwrap_or_default(),
                    at: self.choices.at,
                    playing: self.choices.plays.is_some(),
                },
                ask_here,
            });
        let (theme, handler) = (*theme, self.stage_event_handler());
        crate::motion::presence_keep("film-choices", parts, move |parts, t| {
            let t = ((t - 0.4) / 0.6).max(0.0);
            crate::stage_choices::choices(&parts, &theme, (w, h), t, &handler)
        })
        .durations(MotionSpec::REVEAL, MotionSpec::LEAVE)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::TestEngine;
    use super::*;
    use crate::state::AppScreen;
    use crate::theme::BundledFonts;

    /// A round of ideas can be left to the agent.
    #[gpui::test]
    fn ideas_can_be_left_to_the_agent(cx: &mut gpui::TestAppContext) {
        let (_engine, bridge, mut commands) = TestEngine::start("cecil-ideas-yours");
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut state = crate::fixtures::fixture("pick").expect("fixture");
            state.settings.reduce_motion = true;
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        view.update(cx, |view, _| view.live_bridge = Some(bridge));
        cx.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(800.0)));
        cx.run_until_parked();
        let button = cx.debug_bounds("decision-your-call").expect("the button");
        cx.simulate_click(button.center(), gpui::Modifiers::default());
        let left = std::iter::from_fn(|| commands.try_recv().ok()).any(|cmd| {
            matches!(
                cmd,
                crate::UiCommand::AnswerDecision {
                    choice_index: None,
                    approved: None,
                    ..
                }
            )
        });
        assert!(left);
    }

    /// Quick questions: a press answers, "Use these" sends what is checked, typed words are an
    /// answer too, and "Change" asks again.
    #[gpui::test]
    fn quick_questions_are_answered_with_a_press(cx: &mut gpui::TestAppContext) {
        use crate::UiCommand;
        for (name, press) in [
            ("quick-who", &["decision-answer-1"][..]),
            ("quick-material", &["decision-answer-1"][..]),
            ("quick-look", &["decision-your-call"][..]),
            (
                "quick-several",
                &[
                    "decision-answer-0",
                    "decision-answer-2",
                    "decision-use-these",
                ][..],
            ),
            ("quick-several", &["chat-answer-change"][..]),
        ] {
            let (_engine, bridge, mut commands) = TestEngine::start("cecil-quick");
            let (view, cx) = cx.add_window_view(|_, cx| {
                let mut state = crate::fixtures::fixture(name).expect("fixture");
                state.settings.reduce_motion = true;
                CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
            });
            view.update(cx, |view, _| view.live_bridge = Some(bridge));
            cx.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(800.0)));
            cx.run_until_parked();
            for button in press {
                let at = cx
                    .debug_bounds(button)
                    .unwrap_or_else(|| panic!("{button}"));
                cx.simulate_click(at.center(), gpui::Modifiers::default());
                cx.run_until_parked();
            }
            let sent = std::iter::from_fn(|| commands.try_recv().ok()).find_map(|cmd| match cmd {
                UiCommand::AnswerDecision {
                    choice_index,
                    approved,
                    ..
                } => Some(format!("{choice_index:?} {approved:?}")),
                UiCommand::UseAnswers { picks, .. } => Some(format!("{picks:?}")),
                UiCommand::AskAgain(target) => Some(target.item_id),
                _ => None,
            });
            let expected = match press[0] {
                "decision-answer-1" => "Some(1) Some(true)",
                "decision-your-call" => "None None",
                // The first one was checked, so a press takes its check off.
                "decision-answer-0" => "[1, 2]",
                _ => "m-3",
            };
            assert_eq!(sent.as_deref(), Some(expected), "{name}");
        }
    }

    /// The answer under the pointer plays on the big picture, and no answer moves for it.
    #[gpui::test]
    fn an_answer_plays_under_the_pointer_and_nothing_moves(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut state = crate::fixtures::fixture("quick-look").expect("fixture");
            state.settings.reduce_motion = true;
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        cx.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(800.0)));
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            let image = || crate::shell::rgba_to_render_image(2, 2, &[9; 16]).expect("a picture");
            view.choices.pictures = (0..3).map(|_| Some(Some(image()))).collect();
            cx.notify();
        });
        cx.run_until_parked();
        let rows = |cx: &mut gpui::VisualTestContext| {
            [
                "decision-answer-0",
                "decision-answer-1",
                "decision-answer-2",
            ]
            .map(|row| cx.debug_bounds(row).expect("a row"))
        };
        let before = rows(cx);
        cx.simulate_mouse_move(before[2].center(), None, gpui::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(rows(cx), before);
        view.read_with(cx, |view, _| {
            let watched = view.state.decision.as_ref().map(|d| d.watched_index);
            assert_eq!(watched, Some(2));
            assert!(view.choice_on_stage() && view.choice_mat((900.0, 800.0)).is_some());
        });
    }

    /// Words typed while the ideas wait go to the agent at once and leave the ideas open: it works
    /// out whether they pick one or ask something. A message for after its turn would never be read.
    #[gpui::test]
    fn typed_words_leave_the_ideas_open(cx: &mut gpui::TestAppContext) {
        let (_engine, bridge, mut commands) = TestEngine::start("cecil-ideas-own");
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut state = crate::fixtures::fixture("pick").expect("fixture");
            state.settings.reduce_motion = true;
            state.voice.start("Waiting for you".to_string());
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        view.update(cx, |view, cx| {
            view.live_bridge = Some(bridge);
            view.chat_draft = "what is different about B?".to_string();
            view.submit_chat(super::super::ChatSendIntent::Queue, cx);
            assert!(view.state.decision.is_some() && view.state.queued_messages.is_empty());
            assert!(view.state.picks_on_film());
        });
        let note = std::iter::from_fn(|| commands.try_recv().ok()).find_map(|cmd| match cmd {
            crate::UiCommand::WriteBack { text, .. } => Some(text),
            _ => None,
        });
        assert_eq!(note.as_deref(), Some("what is different about B?"));
    }

    /// A message under the storyboard has one Send button, and its question steps back until the
    /// agent says something.
    #[gpui::test]
    fn a_question_steps_back_for_the_note_under_it(cx: &mut gpui::TestAppContext) {
        let (_engine, bridge, _commands) = TestEngine::start("cecil-board-note");
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut state = crate::fixtures::fixture("storyboard").expect("fixture");
            state.settings.reduce_motion = true;
            state.voice.start("Waiting for you".to_string());
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        cx.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(800.0)));
        view.update(cx, |view, cx| {
            view.live_bridge = Some(bridge);
            view.chat_draft = "the helmet looks like a ball".to_string();
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("chat-steer").is_none());
        let send = cx.debug_bounds("chat-send").expect("one Send button");
        cx.simulate_click(send.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("board-note-sent").is_some());
        assert!(cx.debug_bounds("board-answer-0").is_none());
        view.update(cx, |view, cx| {
            let mut said = view.state.chat_messages.last().expect("the note").clone();
            said.is_user = false;
            view.state.chat_messages.push(said);
            view.state.follow_reading();
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("board-answer-0").is_some());
    }

    /// Two mixes of a song are compared at the same moment: a switch goes on where the other was.
    #[gpui::test]
    fn a_switch_between_two_mixes_keeps_the_place(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let state = crate::fixtures::fixture("song-pick").expect("fixture");
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        cx.run_until_parked();
        view.update(cx, |view, _| {
            assert!(view.choices.wants.is_none(), "nothing plays by itself");
            view.hear_mix_from(0.5);
            assert_eq!(view.choices.at, 12.0);
            view.hear_choice(0);
            let watched = view.state.decision.as_ref().map(|d| d.watched_index);
            assert_eq!((watched, view.choices.at), (Some(0), 12.0));
            // Pause keeps it too, and the end goes back to the start.
            view.choices.plays = Some(0);
            assert!(view.toggle_mix() && view.choices.plays.is_none());
            assert_eq!(view.choices.at, 12.0);
            view.choices.plays = Some(0);
            view.take_choice_frame(ChoiceFrame::Over(0));
            assert_eq!((view.choices.plays, view.choices.at), (None, 0.0));
        });
    }

    /// The big picture shows an idea from the start, in a window at the back too, and another one
    /// only when it is pressed.
    #[gpui::test]
    fn the_big_picture_shows_the_idea_that_was_pressed(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut state = crate::fixtures::fixture("pick").expect("fixture");
            state.settings.reduce_motion = true;
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        cx.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(800.0)));
        cx.run_until_parked();
        let image = || crate::shell::rgba_to_render_image(2, 2, &[9; 16]).expect("a picture");
        view.update(cx, |view, cx| {
            // The first idea has no clip.
            view.choices.pictures = vec![None, Some(Some(image())), Some(Some(image()))];
            view.watch_first_choice();
            cx.notify();
        });
        cx.run_until_parked();
        let watched = |view: &CecilWorkspaceView| {
            assert!(view.choice_on_stage(), "the big picture has no idea on it");
            view.state.decision.as_ref().map(|d| d.watched_index)
        };
        view.read_with(cx, |view, _| assert_eq!(watched(view), Some(1)));
        let other = cx.debug_bounds("decision-watch-2").expect("the third");
        cx.simulate_mouse_move(other.center(), None, gpui::Modifiers::default());
        cx.run_until_parked();
        view.read_with(cx, |view, _| assert_eq!(watched(view), Some(1)));
        cx.simulate_click(other.center(), gpui::Modifiers::default());
        view.read_with(cx, |view, _| assert_eq!(watched(view), Some(2)));

        // The small picture of a clip stands in until the clip plays.
        view.update(cx, |view, _| {
            view.choices.on_stage = false;
            view.take_choice_frame(ChoiceFrame::Small(1, image()));
            assert!(!view.choice_on_stage());
            view.take_choice_frame(ChoiceFrame::Small(2, image()));
            assert!(view.choice_on_stage());
        });
    }

    /// A choice plays many large pictures while the film's own frame is not drawn: only the ones
    /// on screen may stay in memory.
    #[gpui::test]
    fn a_choice_that_plays_holds_only_the_pictures_on_screen(cx: &mut gpui::TestAppContext) {
        cx.update(super::super::register_workspace_keybindings);
        let mut state = crate::fixtures::fixture("pick").expect("fixture");
        state.settings.reduce_motion = true;
        assert!(state.screen == AppScreen::YourVideo && state.picks_on_film());
        let index = state.decision.as_ref().expect("a choice").watched_index;
        let (view, cx) = cx.add_window_view(|_, cx| {
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        let mut made = Vec::new();
        for frame in 0..30 {
            let image = crate::shell::rgba_to_render_image(2, 2, &[frame; 16]).expect("a picture");
            made.push(Arc::downgrade(&image));
            view.update(cx, |view, cx| {
                view.take_choice_frame(ChoiceFrame::Large {
                    index,
                    at: 0.0,
                    first: frame == 0,
                    image,
                });
                cx.notify();
            });
            cx.run_until_parked();
        }
        let held = made.iter().filter(|image| image.strong_count() > 0).count();
        assert!(held <= 2, "{held} of 30 pictures are still in memory");
    }
}
