//! The workspace in a narrow window (`w < 720px`): the film, the timeline and the side panel under
//! each other, all in the window at once. In a low window the conversation gives its room up
//! first, then the lanes under the shots, then the picture; the message box never does.

use gpui::{AnyElement, Context, Window, canvas, div, prelude::*, px};

use super::side::PanelRoom;
use super::{CecilWorkspaceView, PanelGlide, PanelResizeKind};
use crate::drawer::{COMPOSER_INSET, MESSAGE_AREA_PLACE};
use crate::motion::place_on_screen;
use crate::stage::{
    FILM_SIDE, FILM_TOP, StageOptions, TRANSPORT_BELOW_H, render_stage_with_options, transport_row,
};
use crate::state::{DecisionKind, OverlayState, PLAN_STEPS_ID};
use crate::theme::{CecilTheme, Geometry};
use crate::topbar::PanelIs;

/// What stands over and under the picture: the title's row and the transport row.
const AROUND_FILM_H: f32 = FILM_TOP + TRANSPORT_BELOW_H;
/// The least height of the picture, while the panel needs the room.
const PICTURE_LOW: f32 = 96.0;
/// The timeline leaves before the picture gets lower than this.
const PICTURE_KEEPS: f32 = 140.0;
/// The timeline in a low window: the ruler and the shots.
const SHOTS_H: f32 = 86.0;
/// The least height of a timeline with its lanes too, so that none is cut through.
const LANES_H: f32 = 176.0;
/// The timeline folded into its strip.
const STRIP_H: f32 = super::SHOT_STRIP_TOTAL_H;
/// What the ideas to pick from, the versions of a shot, and the pictures of a film being saved want
/// under the row.
const PICK_H: f32 = 186.0;
/// The message box as it stands empty, and the room over it.
const MESSAGE_H: f32 = 72.0;
const OVER_MESSAGE_H: f32 = 8.0;
/// The question under the film with its answers on one line, until it was drawn once.
const QUESTION_H: f32 = 98.0;
const QUESTION_PLACE: &str = "question-under-film";
/// The panel with its conversation, Pause and Stop in it.
const TALK_H: f32 = 348.0;
/// Less than this is no conversation: the room goes to the picture instead.
const TALK_LOW: f32 = 160.0;
/// In a window this high the panel asks for the pick, over the conversation.
const PICK_IN_PANEL_H: f32 = 900.0;
/// In a window this high the question under the film also says what it is about.
const ABOUT_FITS_H: f32 = 660.0;

/// What the panel has to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PanelHas {
    Nothing,
    /// The message box; the conversation where there is room.
    Message,
    /// A question, the edit history or something else that has to be read there.
    Talk,
}

/// What stands under the transport row.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Under {
    Nothing,
    Strip,
    /// The open timeline, this high when there is room.
    Timeline(f32),
    /// Something that has the timeline's place and cannot do with less than the picture leaves.
    Held(f32),
}

/// What the parts of the window ask for.
#[derive(Clone, Copy, Debug)]
struct Wants {
    panel: PanelHas,
    message_h: f32,
    /// The question between the transport row and the timeline; 0 without one.
    question_h: f32,
    /// The most the picture takes.
    picture_h: f32,
    under: Under,
    /// Where the person dragged the edges of the panel and of the timeline.
    panel_asked: Option<f32>,
    timeline_asked: Option<f32>,
}

/// How the height of the window is shared.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shares {
    /// The picture with the title's row over it and the transport row under it.
    stage: f32,
    timeline: f32,
    panel: f32,
}

impl Shares {
    fn of(window_h: f32, wants: Wants) -> Self {
        let room = window_h - AROUND_FILM_H - wants.question_h;
        let most_panel = (room - PICTURE_LOW).max(0.0);
        let message_h = wants.message_h.min(most_panel);
        let mut panel = match wants.panel {
            PanelHas::Nothing => 0.0,
            PanelHas::Message => message_h,
            PanelHas::Talk => TALK_H.min(most_panel).max(message_h),
        };
        let asked = wants.panel_asked.filter(|_| panel > 0.0);
        if let Some(asked) = asked.filter(|asked| *asked >= message_h + TALK_LOW * 0.5) {
            panel = asked.max(message_h + TALK_LOW).min(most_panel).max(panel);
        }
        let left = room - panel;
        let (mut timeline, most) = match wants.under {
            Under::Nothing => (0.0, 0.0),
            Under::Strip => (STRIP_H, STRIP_H),
            Under::Timeline(open) => (SHOTS_H, open),
            Under::Held(h) => {
                let h = h.min((left - PICTURE_LOW).max(0.0));
                (h, h)
            }
        };
        if !matches!(wants.under, Under::Held(_)) && left - timeline < PICTURE_KEEPS {
            timeline = 0.0;
        }
        let picture = (left - timeline).min(wants.picture_h);
        let grown = most.min(left - picture);
        if timeline > 0.0 && grown >= LANES_H {
            timeline = grown;
        }
        let dragged = wants.timeline_asked.filter(|_| timeline > STRIP_H);
        if let (Some(asked), Under::Timeline(_)) = (dragged, wants.under)
            && left - PICTURE_KEEPS >= Geometry::TIMELINE_MIN_H
        {
            timeline = asked.clamp(Geometry::TIMELINE_MIN_H, left - PICTURE_KEEPS);
        }
        let picture = (left - timeline).min(wants.picture_h);
        let spare = left - timeline - picture;
        let talks = panel > message_h || (panel > 0.0 && spare >= TALK_LOW);
        if talks {
            panel += spare;
        }
        Self {
            stage: window_h - wants.question_h - timeline - panel,
            timeline,
            panel,
        }
    }

    /// The panel has no room for more than the message box and what is asked: Pause and Stop stand
    /// at the top of the window.
    fn panel_is_low(self) -> bool {
        self.panel < TALK_H
    }
}

/// What the shares follow with a glide. A new window size is followed at once.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shape {
    panel: PanelHas,
    message_h: f32,
    question_h: f32,
    under: std::mem::Discriminant<Under>,
}

/// What a narrow window keeps between two frames.
pub(super) struct NarrowView {
    stage: PanelGlide<Option<Shape>>,
    timeline: PanelGlide<Option<Shape>>,
    panel: PanelGlide<Option<Shape>>,
    /// Frames drawn since a video opened: what is measured in the first ones is no change.
    drawn: u8,
}

impl NarrowView {
    pub(super) fn new() -> Self {
        let glide = || PanelGlide::new(None, 0.0);
        Self {
            stage: glide(),
            timeline: glide(),
            panel: glide(),
            drawn: 0,
        }
    }

    /// The next frame stands at its sizes at once.
    pub(super) fn arrive(&mut self) {
        self.drawn = 0;
    }

    fn step(
        &mut self,
        shape: Shape,
        to: Shares,
        held: bool,
        reduce_motion: bool,
        window: &mut Window,
    ) -> Shares {
        let held = held || self.drawn < 3;
        self.drawn = self.drawn.saturating_add(1);
        let mut step = |glide: &mut PanelGlide<Option<Shape>>, to: f32| {
            glide.step((Some(shape), to), held, reduce_motion, window)
        };
        Shares {
            stage: step(&mut self.stage, to.stage),
            timeline: step(&mut self.timeline, to.timeline),
            panel: step(&mut self.panel, to.panel),
        }
    }
}

/// How high the message box is with the room around it, and the question under the film.
fn drawn_heights() -> (f32, f32) {
    let height = |place| place_on_screen(place).map(|at| f32::from(at.size.height).round());
    let note = height(MESSAGE_AREA_PLACE).map(|h| h + OVER_MESSAGE_H + COMPOSER_INSET);
    (
        note.unwrap_or(MESSAGE_H).max(MESSAGE_H),
        height(QUESTION_PLACE).unwrap_or(QUESTION_H),
    )
}

impl CecilWorkspaceView {
    /// The question that stands right under the film it is about, over the message box. While the
    /// versions of a shot are open they have its place.
    fn asks_under_film(&self) -> bool {
        let asks = self.state.decision.is_some() && self.state.asks_over_message_box();
        asks && !self.versions_open()
    }

    fn versions_open(&self) -> bool {
        (self.state.board.as_ref()).is_some_and(|board| board.open.is_some())
    }

    /// Something in the panel has to be read or answered there.
    fn panel_has(&self, window_h: f32) -> PanelHas {
        let state = &self.state;
        if !state.drawer_open {
            return PanelHas::Nothing;
        }
        let asks = state.decision.is_some()
            && !state.asks_over_message_box()
            && (!state.picks_on_film() || window_h >= PICK_IN_PANEL_H);
        let plan = (state.plan_progress.as_ref()).is_some_and(|plan| plan.awaiting_approval)
            || state.open_steps.contains(PLAN_STEPS_ID);
        let waits = !state.notes_view.stopped.is_empty()
            || !state.queued_messages.is_empty()
            || state.needs_beside_question().next().is_some()
            || crate::panel_problem::problem_of(state).is_some();
        let rewinds = matches!(state.overlay, OverlayState::Rewind { .. });
        let side = state.side_view.open;
        if asks || plan || waits || rewinds || side || crate::chat_edits::looks_at_edits(state) {
            PanelHas::Talk
        } else {
            PanelHas::Message
        }
    }

    fn under_row(&self, window_h: f32) -> Under {
        let state = &self.state;
        if state.films_on_stage() {
            Under::Held(crate::shoot_strips::UNDER_H - TRANSPORT_BELOW_H)
        } else if state.picks_on_film()
            || self.drawings_on_stage()
            || self.saving_render().is_some()
            || (state.timeline_open && self.versions_open())
        {
            Under::Held(PICK_H)
        } else if !state.timeline_ready() {
            Under::Nothing
        } else if state.timeline_open {
            Under::Timeline(Geometry::timeline_height_for_window(window_h).min(240.0))
        } else {
            Under::Strip
        }
    }

    /// The question under the film, `shown` (0 to 1) while a film grows over it. In a low window
    /// it goes without the line on what it is about.
    fn question_under_film(
        &self,
        theme: &CecilTheme,
        (h, window_h): (f32, f32),
        shown: f32,
    ) -> Option<impl IntoElement + use<>> {
        let asked = self.state.decision.as_ref();
        let mut asked = asked
            .filter(|_| shown > 0.01 && self.asks_under_film())?
            .clone();
        if window_h < ABOUT_FITS_H && asked.kind != DecisionKind::NewLook {
            asked.context_detail = None;
        }
        let question =
            crate::decision::board_question(&asked, theme, true, &self.stage_event_handler());
        Some(
            div()
                .id(QUESTION_PLACE)
                .w_full()
                .h(px(h))
                .flex_shrink_0()
                // A long question scrolls, so every answer can be reached.
                .overflow_y_scroll()
                .opacity(shown)
                .child(
                    div()
                        .relative()
                        .w_full()
                        .px(px(FILM_SIDE))
                        .pb(px(6.0))
                        .child(crate::motion::remember_place(QUESTION_PLACE))
                        .child(question),
                ),
        )
    }

    /// Draws once more when the message box or the question turned out higher or lower than the frame
    /// was laid out for.
    fn follow_heights(laid_out: (f32, f32), asks: bool) -> impl IntoElement {
        canvas(
            move |_, window, _| {
                let drawn = drawn_heights();
                let off = |a: f32, b: f32| (a - b).abs() > 0.5;
                if off(drawn.0, laid_out.0) || (asks && off(drawn.1, laid_out.1)) {
                    window.request_animation_frame();
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_0()
    }

    /// The film, the question about it, the timeline and the side panel under each other. The
    /// title, Export and in a low window Pause and Stop are at the top.
    pub(super) fn render_narrow_stage(
        &mut self,
        theme: &CecilTheme,
        viewport_w: f32,
        viewport_h: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let reduce_motion = self.state.settings.reduce_motion;
        self.stage_origin = (0.0, 0.0);
        let asks = self.asks_under_film();
        let drawn = drawn_heights();
        let most_question = viewport_h - AROUND_FILM_H - MESSAGE_H - PICTURE_LOW;
        let project = &self.state.project;
        let natural_h = (viewport_w - 2.0 * FILM_SIDE) * project.height.max(1) as f32
            / project.width.max(1) as f32;
        let wants = Wants {
            panel: self.panel_has(viewport_h),
            message_h: drawn.0,
            question_h: if asks {
                drawn.1.min(most_question)
            } else {
                0.0
            },
            picture_h: natural_h.min((viewport_h * 0.44).max(200.0)),
            under: self.under_row(viewport_h),
            panel_asked: self.state.panel_sizes.stacked_drawer_height,
            timeline_asked: self.state.panel_sizes.timeline_height,
        };
        let to = Shares::of(viewport_h, wants);
        let shape = Shape {
            panel: wants.panel,
            message_h: wants.message_h,
            question_h: wants.question_h,
            under: std::mem::discriminant(&wants.under),
        };
        let held = self.active_resize.is_some();
        let now = (self.narrow).step(shape, to, held, reduce_motion, window);

        // A film that plays grows over the timeline and the panel; `keep` is what is left of them.
        let keep = 1.0
            - self
                .stage_max_anim
                .sample(window, reduce_motion)
                .clamp(0.0, 1.0);
        let shown = (keep * 2.0 - 1.0).clamp(0.0, 1.0);
        let stage_h = now.stage + (viewport_h - now.stage) * (1.0 - keep);
        let low = to.panel_is_low();

        self.redo_popover_anim.animate_popover(
            self.state.redo_popover_open,
            crate::motion::now(),
            reduce_motion,
        );
        let redo_popover_t = self.redo_popover_anim.sample(window, reduce_motion);

        self.toast_stage_box = Some((0.0, 0.0, 84.0));
        let picture = self.stage_picture();
        // The song covers the picture, and the row under it stays.
        let row_apart = self.song_shown() > 0.0;
        let options = StageOptions {
            compact_under_stage: true,
            row_apart,
            show_voice_caption: !self.state.drawer_open
                && keep > 0.5
                && (self.state.voice.working || self.state.held),
            film_alone: self.state.decision.is_some() && to.timeline <= 0.0,
            desk_top: FILM_TOP,
            ..self.stage_options(viewport_w, redo_popover_t)
        };
        let row = row_apart
            .then(|| transport_row(&self.state, theme, viewport_w, &options))
            .flatten();
        let stage_el = render_stage_with_options(
            &self.state,
            theme,
            &self.fonts,
            viewport_w,
            stage_h,
            picture,
            options,
        );
        let column = div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                self.stage_or_page(theme, (viewport_w, stage_h), stage_el)
                    .children(row),
            )
            .children(self.question_under_film(theme, (wants.question_h, viewport_h), shown))
            .children(self.narrow_timeline(theme, viewport_w, (now, to), keep, window, cx))
            .children(self.narrow_panel(
                theme,
                (viewport_w, viewport_h),
                (now, to),
                keep,
                window,
                cx,
            ));

        let panel = if !self.state.drawer_open && !asks {
            PanelIs::Shut
        } else if low {
            PanelIs::Low
        } else {
            PanelIs::Here
        };
        div()
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .child(column)
            .when(shown > 0.01, |el| {
                let head = self.floating_head(theme, 0.0, viewport_w, panel, cx);
                el.child(head.when(shown < 1.0, |el| el.opacity(shown)))
            })
            .children(self.title_pill(&theme.over_picture(), (viewport_w, viewport_w), shown, cx))
            .children(self.film_overlay(theme, (viewport_w, viewport_h), window, cx))
            .child(Self::follow_heights(drawn, asks))
            .into_any_element()
    }

    /// The timeline, and over it and the transport row what takes their place.
    fn narrow_timeline(
        &mut self,
        theme: &CecilTheme,
        w: f32,
        (now, to): (Shares, Shares),
        keep: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let h = now.timeline * keep;
        if h < 1.0 {
            return None;
        }
        let row_gone = self.timeline_gone();
        // Where only the shots fit, the lanes and the whole film under them are cut off.
        let open_h = if to.timeline < Geometry::TIMELINE_MIN_H {
            SHOTS_H + crate::timeline::FOOT_H
        } else {
            to.timeline
        };
        let timeline = self.render_timeline_interactive(theme, w, open_h, window, cx);
        let resizes =
            self.timeline_resizes() && keep >= 0.99 && to.timeline >= Geometry::TIMELINE_MIN_H;
        let splitter = resizes.then(|| {
            self.render_panel_splitter(
                "narrow-timeline-splitter",
                PanelResizeKind::TimelineHeight,
                to.timeline,
                false,
                theme,
                cx,
            )
            .absolute()
            .left_0()
            .right_0()
            .top_0()
            .h(px(Geometry::SPLITTER_HIT_PX * 0.5))
        });
        let under_film = (w, h + TRANSPORT_BELOW_H);
        let ask_here = to.panel_is_low();
        Some(
            div()
                .relative()
                .w(px(w))
                .h(px(h))
                .flex_shrink_0()
                .child(
                    div()
                        .size_full()
                        .overflow_hidden()
                        .when(row_gone > 0.0, |el| el.opacity(1.0 - row_gone))
                        .child(timeline),
                )
                .children(splitter)
                .child(self.film_saving(theme, under_film))
                .child(self.film_choices(theme, under_film, ask_here))
                .child(self.drawings_row(theme, (w, h)))
                .children(self.film_shoot(theme, under_film)),
        )
    }

    /// The side panel at the foot of the window. In a low window only its message box shows.
    fn narrow_panel(
        &mut self,
        theme: &CecilTheme,
        (w, window_h): (f32, f32),
        (now, to): (Shares, Shares),
        keep: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let h = now.panel * keep;
        if !self.state.drawer_open || h < 1.0 {
            return None;
        }
        let (message_h, _) = drawn_heights();
        let low = to.panel_is_low();
        // The conversation keeps its own room over the edge, so the message box stands at the foot.
        // Under a timeline what is read in the panel starts a little lower.
        let laid_out_h = if to.panel < message_h + TALK_LOW * 0.5 {
            to.panel + TALK_H
        } else if to.timeline > 0.0 {
            to.panel - OVER_MESSAGE_H
        } else {
            to.panel
        };
        let reduce_motion = self.state.settings.reduce_motion;
        let reveal = self.drawer_reveal.sample(window, reduce_motion);
        let panel = self.render_drawer_interactive(
            theme,
            w,
            PanelRoom {
                height: laid_out_h,
                head: false,
                message_h: Some(message_h),
                controls: !low,
                question: !(self.state.asks_over_message_box()
                    || (low && self.state.picks_on_film())),
            },
            reveal,
            (w, window_h),
            cx,
        );
        let splitter = (keep >= 0.99).then(|| {
            self.render_panel_splitter(
                "narrow-drawer-splitter",
                PanelResizeKind::StackedDrawerHeight,
                to.panel,
                false,
                theme,
                cx,
            )
            .absolute()
            .left_0()
            .right_0()
            .top_0()
            .h(px(OVER_MESSAGE_H))
        });
        Some(
            div()
                .relative()
                .w(px(w))
                .h(px(h))
                .flex_shrink_0()
                .overflow_hidden()
                .opacity((keep * 2.0 - 1.0).clamp(0.0, 1.0))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .bottom_0()
                        .w(px(w))
                        .h(px(laid_out_h))
                        .child(panel),
                )
                .children(splitter),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Bounds, Pixels, px, size};

    use super::super::CecilWorkspaceView;
    use super::{
        AROUND_FILM_H, MESSAGE_H, PICTURE_LOW, PanelHas, QUESTION_H, SHOTS_H, Shares, Under, Wants,
    };
    use crate::fixtures::fixture;
    use crate::motion::place_on_screen;
    use crate::slash_menu::MESSAGE_BOX_PLACE;
    use crate::theme::BundledFonts;

    /// The windows from the smallest one up: all of one column, and the first with two.
    const WINDOWS: [(f32, f32); 6] = [
        (640.0, 520.0),
        (700.0, 600.0),
        (640.0, 760.0),
        (719.0, 1000.0),
        (720.0, 520.0),
        (1024.0, 640.0),
    ];

    /// While the agent works, Stop and the message box are in view; while it asks, so are the
    /// question's answers and the message box, and nothing lies over anything else.
    #[gpui::test]
    fn stop_the_answers_and_the_note_box_are_in_every_window(cx: &mut gpui::TestAppContext) {
        let working = ["topbar-hold", "topbar-stop", "chat-send"];
        let cases: [(&str, &[&str]); 9] = [
            ("agent-working", &working),
            ("cutting", &working),
            ("team", &working),
            ("finished", &["chat-send"]),
            (
                "storyboard",
                &["board-answer-0", "board-answer-1", "chat-send"],
            ),
            (
                "storyboard-new-look",
                &["board-answer-0", "board-answer-1", "chat-send"],
            ),
            ("waiting", &["chat-send"]),
            (
                "rough-question",
                &["board-answer-0", "board-answer-2", "chat-send"],
            ),
            (
                "pick",
                &["decision-pick-0", "decision-your-call", "chat-send"],
            ),
        ];
        for (name, buttons) in cases {
            let (_, cx) = cx.add_window_view(|_, cx| {
                let mut state = fixture(name).expect("fixture");
                state.settings.reduce_motion = true;
                CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
            });
            for (w, h) in WINDOWS {
                cx.simulate_resize(size(px(w), px(h)));
                cx.run_until_parked();
                let whole = |place: &Bounds<Pixels>| {
                    place.top() >= px(0.0) && place.bottom() <= px(h) && place.right() <= px(w)
                };
                let mut seen: Vec<(&str, Bounds<Pixels>)> = Vec::new();
                for id in ["topbar-render", "stage-play"].iter().chain(buttons) {
                    let Some(place) = cx.debug_bounds(id) else {
                        assert!(!buttons.contains(id), "{name} at {w}x{h}: no {id}");
                        continue;
                    };
                    assert!(whole(&place), "{name} at {w}x{h}: {id} at {place:?}");
                    for (other, there) in &seen {
                        assert!(
                            !place.intersects(there),
                            "{name} at {w}x{h}: {id} lies over {other}"
                        );
                    }
                    seen.push((id, place));
                }
            }
        }
    }
    /// A question with long answers scrolls inside the panel of the smallest window.
    #[gpui::test]
    fn every_answer_can_be_reached_in_the_smallest_window(cx: &mut gpui::TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, cx| {
            let mut state = fixture("waiting").expect("fixture");
            state.settings.reduce_motion = true;
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        cx.simulate_resize(size(px(640.0), px(520.0)));
        cx.run_until_parked();
        let send = cx.debug_bounds("chat-send").expect("Send");
        assert!(
            cx.debug_bounds("topbar-stop").is_none(),
            "it waits for an answer"
        );
        cx.simulate_event(gpui::ScrollEvent {
            position: gpui::point(px(320.0), send.top() - px(130.0)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-900.0))),
            ..Default::default()
        });
        cx.run_until_parked();
        let last = cx
            .debug_bounds("decision-your-call")
            .expect("the last answer");
        let note = place_on_screen(MESSAGE_BOX_PLACE).expect("the message box");
        assert!(last.bottom() <= note.top(), "{last:?} over {note:?}");
    }

    /// The window makes room for a message of many lines as it is typed.
    #[gpui::test]
    fn a_long_note_stays_whole_in_the_smallest_window(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut state = fixture("cutting").expect("fixture");
            state.settings.reduce_motion = true;
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        cx.simulate_resize(size(px(640.0), px(520.0)));
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            view.chat_draft = "one\ntwo\nthree\nfour\nfive".into();
            cx.notify();
        });
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
        let play = cx.debug_bounds("stage-play").expect("Play");
        let note = place_on_screen(MESSAGE_BOX_PLACE).expect("the message box");
        assert!(note.size.height > px(130.0), "{note:?}");
        assert!(
            note.top() >= play.bottom() && note.bottom() <= px(520.0),
            "{note:?} under {play:?}"
        );
        let send = cx.debug_bounds("chat-steer").expect("Send");
        assert!(send.bottom() <= note.bottom(), "{send:?} in {note:?}");
        assert!(cx.debug_bounds("topbar-stop").is_some());
        // Something else that waits for the person does not take Stop away.
        view.update(cx, |view, cx| {
            view.state.needs_items = vec![crate::state::NeedsItem {
                id: "T1".into(),
                label: "Which song?".into(),
                detail: String::new(),
                kind: "try".into(),
                project_id: view.state.project.id.clone(),
                elsewhere: false,
                options: Vec::new(),
            }];
            cx.notify();
        });
        cx.run_until_parked();
        let stop = cx.debug_bounds("topbar-stop").expect("Stop");
        assert!(
            stop.top() >= px(0.0) && stop.bottom() <= px(60.0),
            "{stop:?}"
        );
    }

    /// The message box keeps its room in every window; the conversation goes first, then the lanes
    /// under the shots, then the timeline.
    #[test]
    fn a_low_window_gives_up_the_conversation_then_the_lanes() {
        let wants = |panel, question_h| Wants {
            panel,
            message_h: MESSAGE_H,
            question_h,
            picture_h: 342.0,
            under: Under::Timeline(240.0),
            panel_asked: None,
            timeline_asked: None,
        };
        let small = Shares::of(520.0, wants(PanelHas::Message, 0.0));
        assert_eq!((small.timeline, small.panel), (SHOTS_H, MESSAGE_H));
        let asks = Shares::of(520.0, wants(PanelHas::Message, QUESTION_H));
        assert_eq!((asks.timeline, asks.panel), (0.0, MESSAGE_H));
        let high = Shares::of(1100.0, wants(PanelHas::Message, 0.0));
        assert!(high.timeline == 240.0 && !high.panel_is_low());
        for h in 520..1200 {
            for panel in [PanelHas::Nothing, PanelHas::Message, PanelHas::Talk] {
                for question_h in [0.0, QUESTION_H] {
                    let window_h = h as f32;
                    let shares = Shares::of(window_h, wants(panel, question_h));
                    let all = shares.stage + question_h + shares.timeline + shares.panel;
                    assert!((all - window_h).abs() < 0.01, "{h} {panel:?}: {shares:?}");
                    assert!(shares.stage >= AROUND_FILM_H + PICTURE_LOW - 0.01);
                    assert!(panel == PanelHas::Nothing || shares.panel >= MESSAGE_H);
                }
            }
        }
    }
}
