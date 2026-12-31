//! What the window does with the side chat, and where it stands: next to the main chat in a wide
//! window, in its place in a smaller one.

use super::side::{LOW_PANEL, PanelRoom};
use super::*;
use crate::live_bridge::SideChatCommand;
use crate::model_switch::{ModelSwitchEvent, normalize_provider_key};
use crate::side_chat::{SideChatEvent, SidePanel, render_side_chat, render_way_back, side_agent};
use crate::theme::SideChatRoom;
use cecil_agent::chat::AgentChoice;
use cecil_agent::providers::ProviderKind;

impl CecilWorkspaceView {
    /// Opens the side chat with its box ready. A chat whose answer is on its way is shown again;
    /// else the next question starts a new one.
    pub(super) fn open_side_chat(&mut self) {
        if !self.video_on_screen() {
            return;
        }
        self.state.drawer_open = true;
        let working = self.state.side_chats.iter().find(|chat| chat.working);
        let chat = working.map(|chat| chat.id.clone());
        let view = &mut self.state.side_view;
        if !view.open && view.asked.is_none() {
            view.chat = chat;
            view.past = false;
        }
        view.open = true;
        self.shown.side_scroll.scroll_to_bottom();
        self.focus_side_chat();
    }

    /// "/side why this song?": asks in a new side chat.
    pub(super) fn ask_on_the_side(&mut self, question: String) {
        self.open_side_chat();
        let view = &mut self.state.side_view;
        if view.open {
            view.chat = None;
            view.past = false;
            view.draft = question;
            self.send_side_chat();
        }
    }

    fn focus_side_chat(&mut self) {
        self.active_field = ActiveTextField::SideChat;
        self.pending_focus_window = true;
    }

    pub(super) fn close_side_chat(&mut self) {
        self.state.side_view.open = false;
        self.state.side_view.picking = false;
        if self.active_field == ActiveTextField::SideChat {
            self.active_field = ActiveTextField::ChatComposer;
            self.pending_focus_window = true;
        }
    }

    /// Escape in the side chat's box: the answer stops, or the side chat closes.
    pub(super) fn leave_side_chat(&mut self) {
        let works = crate::side_chat::shown_chat(&self.state).is_some_and(|chat| chat.working);
        if works && !self.state.side_view.past {
            self.stop_side_chat();
            self.focus_side_chat();
        } else {
            self.close_side_chat();
        }
    }

    fn stop_side_chat(&mut self) {
        if let Some(chat) = self.state.side_view.chat.clone() {
            self.send_bridge_cmd(UiCommand::SideChat(SideChatCommand::Stop { chat }));
        }
    }

    pub(super) fn send_side_chat(&mut self) {
        if self.engine_off() {
            return;
        }
        let agent = side_agent(&self.state);
        let video = &mut self.state.video;
        let Some(text) = video.side_view.send(&video.side_chats) else {
            return;
        };
        let chat = video.side_view.chat.clone();
        self.shown.side_scroll.scroll_to_bottom();
        self.send_bridge_cmd(UiCommand::SideChat(SideChatCommand::Send {
            chat,
            text,
            agent: Some(agent),
        }));
    }

    /// After news from the engine. New words are scrolled to while the end is in sight.
    pub(super) fn settle_side_chat(&mut self) {
        let video = &mut self.state.video;
        video.side_view.settle(&video.side_chats);
        let scroll = &self.shown.side_scroll;
        let left = f32::from(scroll.max_offset().y + scroll.offset().y);
        if left < 40.0 {
            scroll.scroll_to_bottom();
        }
    }

    /// The engine could not take the question: its words go back in the box.
    pub(super) fn give_side_question_back(&mut self) {
        let view = &mut self.state.side_view;
        if let Some(asked) = view.asked.take()
            && view.draft.is_empty()
        {
            view.draft = asked.text;
        }
    }

    pub(super) fn handle_side_chat_event(
        &mut self,
        event: SideChatEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SideChatEvent::Open => self.open_side_chat(),
            SideChatEvent::Close => self.close_side_chat(),
            SideChatEvent::Past => self.state.side_view.past = true,
            SideChatEvent::Show(id) => {
                self.state.side_view.chat = Some(id);
                self.state.side_view.past = false;
                self.shown.side_scroll.scroll_to_bottom();
            }
            SideChatEvent::Send => self.send_side_chat(),
            SideChatEvent::Stop => self.stop_side_chat(),
            SideChatEvent::Focus => {
                self.focus_text_field(ActiveTextField::SideChat, window, cx);
            }
            SideChatEvent::Paste(answer) => {
                let words = answer.trim();
                let draft = self.chat_draft.trim_end();
                let text = if draft.is_empty() {
                    words.to_string()
                } else {
                    format!("{draft}\n{words}")
                };
                if f32::from(window.viewport_size().width) < Geometry::BREAKPOINT_WIDE {
                    self.close_side_chat();
                }
                self.show_draft(text);
            }
            SideChatEvent::Agent(event) => self.pick_side_agent(event, cx),
            SideChatEvent::OpenLink(url) => {
                self.handle_drawer_event(DrawerEvent::OpenLink(url), window, cx);
            }
        }
    }

    fn pick_side_agent(&mut self, event: ModelSwitchEvent, cx: &mut Context<Self>) {
        let view = &mut self.state.side_view;
        match event {
            ModelSwitchEvent::TogglePopover => {
                view.picking = !view.picking;
                view.browsed = None;
                if view.picking {
                    self.state.model_switch_open = false;
                    self.send_bridge_cmd(UiCommand::RefreshAgentModels);
                }
            }
            ModelSwitchEvent::ClosePopover => view.picking = false,
            ModelSwitchEvent::BrowseProvider(key) => view.browsed = Some(key),
            ModelSwitchEvent::OpenAgentSettings => {
                view.picking = false;
                self.handle_model_switch_event(ModelSwitchEvent::OpenAgentSettings, cx);
            }
            ModelSwitchEvent::PickTarget {
                provider,
                model,
                effort,
            } => {
                view.browsed = None;
                let Some(app) = ProviderKind::parse(normalize_provider_key(&provider)) else {
                    return;
                };
                let agent = AgentChoice { app, model, effort };
                let id = view.chat.clone().filter(|_| !view.past);
                let chats = &mut self.state.side_chats;
                match chats.iter_mut().find(|chat| Some(&chat.id) == id.as_ref()) {
                    None => self.state.side_view.agent = Some(agent),
                    Some(shown) => {
                        shown.agent = agent.clone();
                        let chat = shown.id.clone();
                        self.send_bridge_cmd(UiCommand::SideChat(SideChatCommand::SwitchAgent {
                            chat,
                            agent,
                        }));
                    }
                }
            }
            // One for every chat.
            ModelSwitchEvent::PickWatcher(_) => self.handle_model_switch_event(event, cx),
            ModelSwitchEvent::ConfirmSwitch { .. } | ModelSwitchEvent::CancelPending => {}
        }
    }

    /// What the side chat makes of the main chat's width, the timeline's height and its place.
    pub(super) fn side_chat_room(
        &self,
        window: (f32, f32),
        (main_w, timeline_h, across): (f32, f32, bool),
    ) -> SideChatRoom {
        let project = &self.state.project;
        let now = SideChatRoom {
            main_w,
            timeline_h,
            across,
        };
        let aspect = project.width.max(1) as f32 / project.height.max(1) as f32;
        Geometry::side_chat_room(window, now, aspect)
    }

    /// How much of the side chat stands next to the main chat this frame, 0 to 1.
    pub(super) fn side_chat_shown(&mut self, wide: bool, window: &mut Window) -> f32 {
        let open = wide && self.state.side_view.open && self.state.drawer_open;
        let to = if open { 1.0 } else { 0.0 };
        let reduce_motion = self.state.settings.reduce_motion;
        self.side_chat_glide
            .step((open, to), false, reduce_motion, window)
            .clamp(0.0, 1.0)
    }

    fn side_events(
        cx: &Context<Self>,
    ) -> impl Fn(SideChatEvent, &mut Window, &mut gpui::App) + Clone + 'static {
        let entity = cx.entity().clone();
        move |event, window, cx| {
            entity.update(cx, |view, cx| {
                view.handle_side_chat_event(event, window, cx);
                cx.notify();
            });
        }
    }

    fn side_panel(
        &self,
        theme: &CecilTheme,
        width: f32,
        beside: bool,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let panel = SidePanel {
            width,
            focused: self.active_field == ActiveTextField::SideChat,
            beside,
            scroll: &self.shown.side_scroll,
        };
        render_side_chat(
            &self.state,
            theme,
            &self.fonts,
            &panel,
            Self::side_events(cx),
        )
    }

    /// The side chat between the film and the main chat, `shown` of it. It keeps its width, and
    /// the box around it opens.
    pub(super) fn side_chat_beside(
        &self,
        theme: &CecilTheme,
        (width, height): (f32, f32),
        shown: f32,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let slab_w = width - crate::stage::FILM_SIDE;
        let top = crate::stage::FILM_TOP;
        div()
            .w(px(width * shown))
            .h(px(height))
            .flex_shrink_0()
            .overflow_hidden()
            .opacity(shown)
            .child(
                div()
                    .w(px(slab_w))
                    .h_full()
                    .pt(px(top))
                    .pb(px(Geometry::PANEL_PAD))
                    .child(self.side_panel(theme, slab_w, true, cx)),
            )
    }

    /// The side chat in the main chat's place.
    pub(super) fn side_chat_in_place(
        &self,
        theme: &CecilTheme,
        width: f32,
        room: PanelRoom,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on_event = Self::side_events(cx);
        let back = render_way_back(
            &self.state,
            theme,
            &self.fonts,
            (room.controls, room.height < LOW_PANEL),
            move |_, window, cx| on_event(SideChatEvent::Close, window, cx),
            cx.listener(|view, _, _, cx| {
                view.stop_active_agent();
                cx.notify();
            }),
        );
        let slab_w = width - 2.0 * Geometry::PANEL_PAD;
        let head = room
            .head
            .then(|| self.panel_head(theme, crate::topbar::PanelIs::Here, cx));
        div()
            .w_full()
            .h_full()
            .p(px(Geometry::PANEL_PAD))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .children(head)
            .child(back)
            .child(
                div()
                    .w_full()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(self.side_panel(theme, slab_w, false, cx)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::TestEngine;
    use super::*;
    use crate::fixtures::fixture;

    fn window<'a>(
        name: &str,
        (w, h): (f32, f32),
        cx: &'a mut gpui::TestAppContext,
    ) -> (
        gpui::Entity<CecilWorkspaceView>,
        &'a mut gpui::VisualTestContext,
    ) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut state = fixture(name).expect(name);
            state.settings.reduce_motion = true;
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        cx.simulate_resize(gpui::size(px(w), px(h)));
        cx.run_until_parked();
        (view, cx)
    }

    /// "/btw" asks in a new side chat with the main chat's agent. The main note stays, the chat
    /// the engine made is shown, and an answer goes into the main note only as words to send.
    #[gpui::test]
    fn a_question_on_the_side_leaves_the_main_chat_alone(cx: &mut gpui::TestAppContext) {
        let (_engine, bridge, mut sent) = TestEngine::start("cecil-side-chat");
        let (view, cx) = window("side-chat", (1440.0, 900.0), cx);
        view.update_in(cx, |v, window, cx| {
            v.live_bridge = Some(bridge);
            v.handle_side_chat_event(SideChatEvent::Close, window, cx);
            v.chat_draft = "/btw is it too long?".into();
            v.submit_active_field(ActiveTextField::ChatComposer, false, cx);
            assert_eq!(v.chat_draft, "");
            assert!(v.state.side_view.open);
            let Ok(UiCommand::SideChat(SideChatCommand::Send { chat, text, agent })) =
                sent.try_recv()
            else {
                panic!("nothing was asked");
            };
            assert_eq!((chat, text.as_str()), (None, "is it too long?"));
            assert_eq!(agent.map(|a| a.app), Some(ProviderKind::ClaudeCode));

            let toggle = SideChatEvent::Agent(ModelSwitchEvent::TogglePopover);
            v.handle_side_chat_event(toggle, window, cx);
        });
        cx.run_until_parked();
        let agent = cx.debug_bounds("side-agent").expect("the agent button");
        cx.simulate_click(agent.center(), gpui::Modifiers::default());
        view.update_in(cx, |v, window, cx| {
            assert!(
                !v.state.side_view.picking,
                "its own click closes the picker"
            );
            while sent.try_recv().is_ok() {}

            // Another chat's news is not the answer; the new chat is.
            v.settle_side_chat();
            assert!(v.state.side_view.asked.is_some());
            let mut made = v.state.side_chats[1].clone();
            made.id = "side-new".into();
            v.state.side_chats.insert(0, made);
            v.settle_side_chat();
            assert_eq!(v.state.side_view.chat.as_deref(), Some("side-new"));
            assert!(v.state.side_view.asked.is_none());

            v.chat_draft = "make it shorter".into();
            let paste = SideChatEvent::Paste("Cut the graph.".into());
            v.handle_side_chat_event(paste, window, cx);
            assert_eq!(v.chat_draft, "make it shorter\nCut the graph.");
            assert!(v.state.side_view.open && sent.try_recv().is_err());
        });
    }

    /// Next to the main chat in a wide window; in a smaller one in its place, with the main
    /// agent's Stop and the way back.
    #[gpui::test]
    fn the_side_chat_fits_every_window(cx: &mut gpui::TestAppContext) {
        for (w, h) in [
            (640.0, 520.0),
            (640.0, 760.0),
            (720.0, 520.0),
            (1000.0, 700.0),
            (1160.0, 700.0),
            (1440.0, 900.0),
        ] {
            let (view, cx) = window("side-chat", (w, h), cx);
            let side = cx.debug_bounds("side-chat").expect("the side chat");
            for id in ["side-send", "side-agent", "side-past"] {
                let at = cx.debug_bounds(id).expect(id);
                assert!(at.top() >= side.top(), "{id} in {w} by {h}");
                assert!(
                    at.bottom() <= px(h) && at.right() <= px(w),
                    "{id} in {w} by {h}"
                );
            }
            let main = cx.debug_bounds("message-box");
            if w >= Geometry::BREAKPOINT_WIDE {
                let main = main.expect("the main chat");
                assert!(side.right() < main.left(), "{side:?} {main:?}");
                assert!(cx.debug_bounds("side-back").is_none());
            } else {
                assert!(main.is_none(), "two chats in {w} by {h}");
                let stops = ["side-stop-main", "topbar-stop"];
                let stop = stops.map(|id| cx.debug_bounds(id).is_some());
                assert_eq!(stop.iter().filter(|there| **there).count(), 1, "{w} by {h}");
                let back = cx.debug_bounds("side-back").expect("the way back");
                cx.simulate_click(back.center(), gpui::Modifiers::default());
                view.read_with(cx, |v, _| assert!(!v.state.side_view.open));
            }
        }
    }
}
