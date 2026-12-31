//! The side panel in the workspace: how wide its box is and how it glides. What is
//! inside the panel lives in `drawer.rs`.

use gpui::{AnyElement, Context, PathPromptOptions, Window, div, prelude::*, px};

use super::{CecilWorkspaceView, PanelResizeKind};
use crate::decision::render_panel_question;
use crate::drawer::{
    DrawerInputState, PanelEvent, PanelParts, render_drawer_with, render_panel_problem,
    render_panel_team,
};
use crate::export_menu::ExportChoice;
use crate::input::ActiveTextField;
use crate::light_field::{Edge, soft_edge};
use crate::live_bridge::UiCommand;
use crate::motion::{MotionSpec, entrance};
use crate::stage::FILM_SIDE;
use crate::state::StageMode;
use crate::theme::{CecilTheme, Geometry};
use crate::tool_browser::{BrowserView, ToolClip};
use crate::topbar::{PanelIs, render_panel_head, render_title_pill, title_w};

/// How far the light of a button reaches under it.
const GLOW_ROOM: f32 = 30.0;
/// The row over the conversation where the filter for frame notes comes up.
const CHIPS_H: f32 = 38.0;
/// How far the foot of a question that goes on fades in a low window.
const MORE_H: f32 = 28.0;

thread_local! {
    /// Where the panel's question is scrolled to.
    static QUESTION_SCROLL: gpui::ScrollHandle = gpui::ScrollHandle::new();
}

/// How the side panel is drawn while its box is `shown_w` wide: the width to lay it out at
/// and its opacity. The panel keeps `full_w` and fades with how much of it shows.
pub(super) fn gliding_drawer_layout(shown_w: f32, full_w: f32) -> (f32, f32) {
    if full_w <= shown_w {
        (shown_w, 1.0)
    } else {
        (full_w, (shown_w / full_w).clamp(0.0, 1.0))
    }
}

/// A panel lower than this has room for the open video only.
pub(super) const LOW_PANEL: f32 = 420.0;

/// What the side panel holds and how high it is.
#[derive(Clone, Copy)]
pub(super) struct PanelRoom {
    pub(super) height: f32,
    /// Edits and Export are in it; else they float at the window's top right.
    pub(super) head: bool,
    /// The agent's state with Pause and Stop is in it; in a low window it is in the floating row.
    pub(super) controls: bool,
    /// How high the message box is, where a question may have all the room but that.
    pub(super) message_h: Option<f32>,
    /// The open question is in it; else it stands under the film.
    pub(super) question: bool,
}

impl CecilWorkspaceView {
    /// How wide the side panel's box is this frame when it docks beside the stage: gliding
    /// between closed (0) and `full_w`, or right at the pointer while its edge is
    /// dragged. The stage's grow (`+`) is not in it; multiply that in after.
    pub(super) fn side_width(&mut self, full_w: f32, window: &mut Window) -> f32 {
        let reduce_motion = self.state.settings.reduce_motion;
        let open = self.state.drawer_open;
        let held = self
            .active_resize
            .is_some_and(|r| r.kind == PanelResizeKind::DrawerWidth);
        let target = if open { full_w } else { 0.0 };
        self.drawer_glide
            .step((open, target), held, reduce_motion, window)
            .max(0.0)
    }

    /// The side panel in a box whose width glides: `widths` is the width shown now and the full
    /// width. The panel is laid out at the full one, the width it opens to, and the box clips and fades it, so its text does not re-wrap on the way.
    pub(super) fn render_gliding_drawer(
        &self,
        theme: &CecilTheme,
        (shown_w, full_w): (f32, f32),
        room: PanelRoom,
        body_reveal: (f32, f32),
        window: (f32, f32),
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let (layout_w, alpha) = gliding_drawer_layout(shown_w, full_w);
        let drawer_el =
            self.render_drawer_interactive(theme, layout_w, room, body_reveal, window, cx);
        div()
            .w(px(shown_w))
            .h(px(room.height))
            .flex()
            .flex_shrink_0()
            .overflow_hidden()
            .child(
                div()
                    .w(px(layout_w))
                    .h_full()
                    .flex_shrink_0()
                    .opacity(alpha)
                    .child(drawer_el),
            )
    }

    /// The side panel: Edits and Export, the agent's state, an open question, and the
    /// conversation with the composer. See `PanelRoom` for `room`.
    /// `body_reveal` is the fade and rise of the conversation while it changes.
    pub(super) fn render_drawer_interactive(
        &self,
        theme: &CecilTheme,
        width: f32,
        room: PanelRoom,
        body_reveal: (f32, f32),
        window: (f32, f32),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.state.side_view.open && window.0 < Geometry::BREAKPOINT_WIDE {
            return self.side_chat_in_place(theme, width, room, cx);
        }
        let entity = cx.entity().clone();
        let on_event = move |event, window: &mut Window, cx: &mut gpui::App| {
            entity.update(cx, |view: &mut Self, cx| {
                view.handle_panel_event(event, window, cx);
                cx.notify();
            });
        };
        // A question about pictures or takes is answered on the stage; the panel asks it.
        let on_stage = matches!(self.state.stage_mode, StageMode::Decision(_));
        let asks = self.state.decision.is_some() && (on_stage || self.state.asks_in_panel());
        let status = {
            // However many agents there are, the conversation keeps its room. In a low panel an
            // open question comes before the agents' rows.
            let low = room.height < LOW_PANEL;
            let asked = asks || crate::drawer::card_need(&self.state, low).is_some();
            let team_h = if asked && room.height < 760.0 {
                0.0
            } else {
                (room.height * 0.24).clamp(84.0, 190.0)
            };
            let on_event = on_event.clone();
            render_panel_team(&self.state, theme, team_h, on_event).into_any_element()
        };
        let message_head = crate::work_box::render_work_head(
            &self.state,
            theme,
            room.controls,
            width - 2.0 * Geometry::PANEL_PAD,
            on_event.clone(),
        )
        .into_any_element();
        let top = div()
            .id("panel-top")
            .w_full()
            // Whatever stands in it, the conversation and the composer keep their room.
            .flex_shrink(1.0)
            .min_h(px(0.0))
            .overflow_y_scroll()
            .px(px(Geometry::PANEL_PAD))
            // Room for the glow under Export, which this box would cut; it takes none from below.
            .pb(px(GLOW_ROOM))
            .mb(px(-GLOW_ROOM))
            .when(room.head, |top| {
                top.pt(px(Geometry::PANEL_PAD))
                    .child(self.panel_head(theme, PanelIs::Here, cx).mb(px(12.0)))
            })
            .flex()
            .flex_col()
            .child(render_panel_problem(&self.state, theme, on_event));
        let scroll = QUESTION_SCROLL.with(Clone::clone);
        let below = f32::from(scroll.max_offset().y + scroll.offset().y);
        let question = self
            .state
            .decision
            .as_ref()
            .filter(|_| asks && room.question)
            .map(|decision| {
                let id = gpui::SharedString::from(format!("question-in-{}", decision.question));
                let question = div()
                    .id("panel-question")
                    .w_full()
                    // It gives way before the conversation and the composer lose their room.
                    .flex_shrink(1.0)
                    .min_h(px(if on_stage { 60.0 } else { 100.0 }))
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .px(px(Geometry::PANEL_PAD))
                    // The answers and the message box are one block.
                    .pb(px(if self.state.asks_quick() {
                        4.0
                    } else {
                        Geometry::PANEL_PAD
                    }))
                    // In a column the box is as tall as its words are once they wrap.
                    .flex()
                    .flex_col()
                    .child(render_panel_question(
                        decision,
                        self.choice_pictures(),
                        theme,
                        self.active_field == ActiveTextField::DecisionMessage,
                        &self.stage_event_handler(),
                    ));
                entrance(id, question).duration(MotionSpec::REVEAL)
            });
        // A question about the storyboard, or which version to take, stands where the talk ends,
        // over the message box: the message box is one more answer.
        let by_message_box = self.state.asks_over_message_box()
            || self.state.picks_on_film()
            || (self.state.asks_quick() && room.controls);
        let (question, status) = if by_message_box {
            let both = div()
                .id("board-question")
                // In a low window it scrolls, so every answer can be reached.
                .overflow_y_scroll()
                .w_full()
                .flex()
                .flex_col()
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .child(status)
                .children(question);
            (None, both.into_any_element())
        } else {
            (question, status)
        };
        let parts = PanelParts {
            over_message: room.controls.then_some(status),
            message_head: Some(message_head),
            low: room.height < LOW_PANEL,
        };
        let chat = self.render_chat_panel(theme, width, parts, body_reveal, window, cx);
        // While the panel asks, its answers come first: the message box and Pause and Stop stay.
        let part = if asks { 0.34 } else { 0.5 };
        let chat_h = match room.message_h {
            Some(message_h) if self.state.chat_messages.iter().any(|m| m.is_about_frame) => {
                message_h + CHIPS_H
            }
            Some(message_h) => message_h,
            None => (room.height * part).clamp(212.0, 330.0),
        };
        // In a low window answers that go on under the edge fade out over the message box.
        let more = (question.is_some() && room.message_h.is_some())
            .then(|| soft_edge(Edge::Bottom, MORE_H, (below / 24.0).clamp(0.0, 1.0)));
        div()
            .w_full()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(top)
            .children(question)
            .child(
                div()
                    .w_full()
                    .flex_1()
                    .flex_basis(px(0.0))
                    .min_h(px(chat_h))
                    .flex()
                    .flex_col()
                    .relative()
                    .children(more.map(|edge| {
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .top(px(-MORE_H))
                            .h(px(MORE_H))
                            .child(edge)
                    }))
                    .child(chat),
            )
            .into_any_element()
    }

    fn handle_panel_event(
        &mut self,
        event: PanelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            PanelEvent::Topbar(event) => self.handle_topbar_event(event, window, cx),
            PanelEvent::Drawer(event) => self.handle_drawer_event(event, window, cx),
            PanelEvent::ClearPreviews => {
                self.state.status_flash = Some("Clearing old previews...".to_string());
                self.send_bridge_cmd(UiCommand::ClearCacheTarget {
                    target: "preview".to_string(),
                });
            }
            PanelEvent::SaveAgain => self.save_again(None),
            PanelEvent::StopHelper(agent) => {
                self.send_bridge_cmd(UiCommand::StopHelper(agent));
            }
            PanelEvent::SaveElsewhere => {
                let wanted = PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some("Save here".into()),
                };
                self.choose_paths(wanted, cx, |view, paths| {
                    // The title names the file; a slash in it would name a folder.
                    let name = view.state.project.title.replace(['/', ':'], "-");
                    let folder = paths.into_iter().next();
                    view.save_again(folder.map(|folder| folder.join(name.trim())));
                });
            }
        }
    }

    /// Exports once more in the last chosen format, into the file `out` when one is given.
    fn save_again(&mut self, out: Option<std::path::PathBuf>) {
        let choice = self.last_export.unwrap_or(ExportChoice::Video);
        let out = out.map(|path| path.display().to_string());
        self.begin_render_to(choice, out);
    }

    /// Edits and Export; see `topbar::render_panel_head`.
    pub(super) fn panel_head(
        &self,
        theme: &CecilTheme,
        panel: PanelIs,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let entity = cx.entity().clone();
        render_panel_head(&self.state, theme, panel, move |event, window, cx| {
            entity.update(cx, |view, cx| {
                view.handle_topbar_event(event, window, cx);
                cx.notify();
            });
        })
    }

    /// The project's title beside the window buttons, `shown` (0 to 1) while a film grows over it.
    pub(super) fn title_pill(
        &self,
        theme: &CecilTheme,
        (window_w, stage_w): (f32, f32),
        shown: f32,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let entity = cx.entity().clone();
        let left = if self.fullscreen {
            FILM_SIDE
        } else {
            Geometry::MAC_LEFT_PAD
        };
        (shown > 0.01).then(|| {
            div()
                .absolute()
                .top(px(Geometry::PANEL_PAD))
                .left(px(left))
                .flex()
                .items_center()
                .gap(px(8.0))
                // The address under it goes no further than the picture.
                .w(px((stage_w - left - FILM_SIDE).max(0.0)))
                .when(shown < 1.0, |el| el.opacity(shown))
                .child(render_title_pill(
                    &self.state,
                    theme,
                    title_w(window_w),
                    move |event, window, cx| {
                        entity.update(cx, |view, cx| {
                            view.handle_topbar_event(event, window, cx);
                            cx.notify();
                        });
                    },
                ))
                .child(self.filmed_address(theme))
        })
    }

    /// The conversation and the composer: the rest of the panel, or its folded rail.
    fn render_chat_panel(
        &self,
        theme: &CecilTheme,
        width: f32,
        parts: PanelParts,
        body_reveal: (f32, f32),
        window: (f32, f32),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entity = cx.entity().clone();
        let project = &self.state.project;
        let mut aspect = project.width.max(1) as f32 / project.height.max(1) as f32;
        let picture = self.shown.picture.clone();
        // A drawing may have another shape than the video.
        if let Some(drawing) = picture.as_ref().filter(|_| self.drawings_on_stage()) {
            let size = drawing.size(0);
            aspect = size.width.0.max(1) as f32 / size.height.0.max(1) as f32;
        }
        let spot =
            (picture.zip(self.state.pointed_spot)).map(|(picture, at)| crate::spot_message::Spot {
                picture,
                at,
                aspect,
            });
        let slash = self.slash_view();
        let tools = BrowserView {
            search_focused: self.active_field == ActiveTextField::ToolSearch,
            cursor: self.tool_cursor,
            hovered: self.tool_hovered,
            clip: self.tool_clip.as_ref().map(ToolClip::now),
            scroll: Some(self.tool_scroll.clone()),
            window,
            ..BrowserView::at_rest(&self.state)
        };
        render_drawer_with(
            &self.state,
            theme,
            &self.fonts,
            width,
            DrawerInputState {
                tools: Some(&tools),
                slash: slash.as_ref(),
                composer_text: &self.chat_draft,
                composer_focused: self.active_field == ActiveTextField::ChatComposer,
                comment_on_frame: self.comment_on_frame,
                spot: spot.as_ref(),
                body_reveal: Some(body_reveal),
                activity_filter_focused: self.active_field == ActiveTextField::ActivityFilter,
            },
            parts,
            move |event, window, cx| {
                entity.update(cx, |view, cx| {
                    view.handle_drawer_event(event, window, cx);
                    cx.notify();
                });
            },
        )
    }

    pub(super) fn dismiss_needs_item(&mut self, target: crate::state::DecisionTarget) {
        if !self.state.dismissed_needs.contains(&target) {
            if self.state.dismissed_needs.len() >= 128 {
                self.state.dismissed_needs.remove(0);
            }
            self.state.dismissed_needs.push(target.clone());
        }
        self.state.needs_items.retain(|n| n.target() != target);
        let needs_count = u32::try_from(self.state.needs_items.len()).unwrap_or(999);
        cecil_platform::set_dock_badge((needs_count > 0).then_some(needs_count));
        self.send_bridge_cmd(UiCommand::DismissNeedsItem(target));
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::TestEngine;
    use super::*;
    use crate::change_view::ChangeAsk;
    use crate::live_bridge::LiveEvent;
    use crate::theme::BundledFonts;

    fn shown<'a>(
        name: &str,
        cx: &'a mut gpui::TestAppContext,
    ) -> (
        gpui::Entity<CecilWorkspaceView>,
        &'a mut gpui::VisualTestContext,
    ) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut state = crate::fixtures::fixture(name).expect(name);
            state.settings.reduce_motion = true;
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        cx.simulate_resize(gpui::size(px(1280.0), px(800.0)));
        cx.run_until_parked();
        (view, cx)
    }

    /// R11, C13: whatever else the panel holds, the whole message box stays in it.
    #[gpui::test]
    fn nothing_pushes_the_note_box_out_of_the_panel(cx: &mut gpui::TestAppContext) {
        let rest = shown("finished", cx)
            .1
            .debug_bounds("message-box")
            .expect("at rest");
        for name in [
            "cutting",
            "team",
            "waiting",
            "needs-elsewhere",
            "rough-question",
            "after-change",
            "spot",
            "long-answer",
        ] {
            let note = shown(name, cx).1.debug_bounds("message-box").expect(name);
            assert!(note.bottom() <= rest.bottom() + px(1.0), "{name}: {note:?}");
        }
    }

    /// While an agent works a message can be sent in two ways, and both fit in the box.
    #[gpui::test]
    fn both_ways_to_send_stay_in_the_message_box(cx: &mut gpui::TestAppContext) {
        let (view, cx) = shown("agent-working", cx);
        for panel_w in [280.0, 340.0, 420.0, 520.0] {
            view.update(cx, |v, cx| {
                v.state.panel_sizes.drawer_width = Some(panel_w);
                v.chat_draft = "make the logo tiny".to_string();
                cx.notify();
            });
            cx.run_until_parked();
            let note = cx.debug_bounds("message-box").expect("the message box");
            for id in ["chat-queue", "chat-steer"] {
                let button = cx.debug_bounds(id).expect(id);
                let inside = button.left() >= note.left() && button.right() <= note.right();
                assert!(inside, "{id} at {panel_w}: {button:?} in {note:?}");
            }
        }
    }

    /// The "+" opens its list and closes it, a pick closes it too, and a picked moment is on the
    /// note until it is taken off.
    #[gpui::test]
    fn the_plus_holds_the_rare_things(cx: &mut gpui::TestAppContext) {
        cx.update(super::super::register_workspace_keybindings);
        let (view, cx) = shown("cutting", cx);
        cx.focus(&view);
        let click = |id: &'static str, cx: &mut gpui::VisualTestContext| {
            let at = cx.debug_bounds(id).expect(id).center();
            cx.simulate_click(at, gpui::Modifiers::default());
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        };
        let open =
            |cx: &mut gpui::VisualTestContext| view.read_with(cx, |v, _| v.state.message_menu_open);
        let note = cx.debug_bounds("message-box").expect("the message box");
        assert!(note.size.height <= px(54.0), "one line: {note:?}");
        click("note-plus", cx);
        assert!(open(cx));
        click("note-plus", cx);
        assert!(!open(cx));
        click("note-plus", cx);
        click("chat-comment-frame", cx);
        assert!(!open(cx) && view.read_with(cx, |v, _| v.comment_on_frame));
        click("chat-moment-chip", cx);
        assert!(!view.read_with(cx, |v, _| v.comment_on_frame));
        // The keys: down to the first row and back up over the top to the last one.
        click("note-plus", cx);
        cx.simulate_keystrokes("down up enter");
        view.read_with(cx, |v, _| {
            assert!(!v.state.message_menu_open && v.state.model_switch_open)
        });
        cx.simulate_keystrokes("escape");
        click("note-plus", cx);
        cx.simulate_keystrokes("escape");
        assert!(!open(cx) && view.read_with(cx, |v, _| v.state.voice.working));
        // What the agent does now opens what it did so far.
        view.update(cx, |v, cx| {
            v.state.live_steps = vec![crate::state::WorkStep {
                summary: "Found the beat".into(),
                done: true,
                ..Default::default()
            }];
            cx.notify();
        });
        cx.run_until_parked();
        click("chat-did", cx);
        view.read_with(cx, |v, _| {
            assert!(v.state.open_steps.contains(crate::state::LIVE_STEPS_ID))
        });
        click("note-plus", cx);
        click("open-side-chat", cx);
        assert!(!open(cx) && view.read_with(cx, |v, _| v.state.side_view.open));
    }

    /// A click on the paused picture picks the spot and opens a message about it; the same click
    /// again, or another frame, takes it back.
    #[gpui::test]
    fn a_click_on_the_paused_picture_starts_a_note_about_that_spot(cx: &mut gpui::TestAppContext) {
        let (view, cx) = shown("after-change", cx);
        let spot = |cx: &mut gpui::VisualTestContext| {
            view.read_with(cx, |v, _| {
                (v.state.pointed_spot.is_some(), v.comment_on_frame)
            })
        };
        let on_picture = gpui::point(px(440.0), px(300.0));
        cx.simulate_click(on_picture, gpui::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(spot(cx), (true, true));
        cx.simulate_click(on_picture, gpui::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(spot(cx), (false, false));

        cx.simulate_click(on_picture, gpui::Modifiers::default());
        view.update(cx, |v, _| v.seek_to(1.0));
        assert_eq!(spot(cx), (false, false), "the spot was on another frame");
    }

    /// The engine draws the two saved versions of a video, and a sound that was added shows none.
    #[test]
    fn the_engine_draws_a_change_from_the_two_saved_versions() {
        let (engine, bridge, _commands) = TestEngine::start("cecil-change-pictures");
        let store = engine.service.store();
        let mut doc = cecil_schema::create_document();
        let mut title = cecil_schema::create_layer(cecil_schema::LayerType::Text);
        title.text = "One".into();
        doc.scenes[0].layers.push(title);
        let made = engine
            .rt
            .block_on(store.create_project(doc, None))
            .expect("made");
        let (id, mut doc) = (made.document.id.clone(), made.document.clone());
        let save = |doc: &cecil_schema::Document, rev| {
            let options = Default::default();
            let saved = store.update_project(&id, doc.clone(), rev, options);
            engine.rt.block_on(saved).expect("saved");
        };
        doc.scenes[0].layers[0].font_size *= 2.0;
        save(&doc, made.revision);
        let sound = cecil_schema::create_layer(cecil_schema::LayerType::Audio);
        doc.scenes[0].layers.push(sound);
        save(&doc, made.revision + 1);

        for (after, before, seen) in [(1, 0, true), (2, 1, false)] {
            bridge.request_change_pictures(
                ChangeAsk {
                    project_id: id.clone(),
                    before_rev: made.revision + before,
                    after_rev: made.revision + after,
                },
                cecil_agent::change_pictures::ChangeShown::TheMost,
            );
            let pairs = engine.rt.block_on(async {
                // The pictures are drawn at low priority: a busy machine takes its time.
                for _ in 0..3600 {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    for event in bridge.drain_events() {
                        if let LiveEvent::ChangePictures { pairs, .. } = event {
                            return pairs;
                        }
                    }
                }
                panic!("no pictures came");
            });
            assert_eq!(!pairs.is_empty(), seen, "{before} to {after}");
        }
    }
}
