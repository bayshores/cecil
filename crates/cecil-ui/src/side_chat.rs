//! The side chat: questions about the video in a panel next to the main chat. Its agent looks and
//! never changes anything, and the main agent works on meanwhile.

use cecil_agent::chat::AgentChoice;
use cecil_agent::providers::ProviderKind;
use gpui::{
    AnyElement, App, Div, FontWeight, Role, ScrollHandle, SharedString, Window, deferred, div,
    prelude::*, px,
};
use serde::{Deserialize, Serialize};

use crate::agent_picker::{Picking, chosen_effort, chosen_model, render_agent_picker};
use crate::cinema::{ButtonSize, SlabTone, bubble, button, ink, slab};
use crate::components::agent_app_mark;
use crate::icon_button::icon_button;
use crate::icons::Icon;
use crate::input::render_editable_multiline;
use crate::model_switch::{ModelSwitchEvent, active_provider_key, provider_label};
use crate::reach::Reach;
use crate::state::{AppState, ChatMessage, PendingModelSwitch, SideChat};
use crate::theme::{BundledFonts, CecilTheme};

/// Between the edge of the panel and its words, and its buttons.
const WORDS_PAD: f32 = 16.0;
const BUTTONS_PAD: f32 = 8.0;
/// Where the box for a question was drawn, for `place_on_screen`.
const BOX_PLACE: &str = "side-chat-box";

/// What the window keeps about the side chat of the open video.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SideView {
    pub open: bool,
    /// The chat that is shown. `None`: the next question starts one.
    pub chat: Option<String>,
    /// The past chats are listed.
    pub past: bool,
    pub draft: String,
    /// The question that was just sent, until the engine has it.
    pub asked: Option<Asked>,
    /// The agent picker is open, and the agent looked at in it that is not on this Mac.
    pub picking: bool,
    pub browsed: Option<String>,
    /// The agent for the next new chat, when it is not the main chat's.
    pub agent: Option<AgentChoice>,
}

/// A question on its way to the engine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Asked {
    pub text: String,
    /// The questions each side chat had before it.
    before: Vec<(String, usize)>,
}

fn questions(chat: &SideChat) -> usize {
    chat.messages.iter().filter(|m| m.is_user).count()
}

impl SideView {
    /// The words in the box, sent: `asked` until `settle` finds them in a chat.
    pub fn send(&mut self, chats: &[SideChat]) -> Option<String> {
        let text = self.draft.trim().to_string();
        if text.is_empty() {
            return None;
        }
        self.draft.clear();
        if std::mem::take(&mut self.past) {
            self.chat = None;
        }
        let before = chats.iter().map(|c| (c.id.clone(), questions(c))).collect();
        self.asked = Some(Asked {
            text: text.clone(),
            before,
        });
        Some(text)
    }

    /// After news from the engine: shows the chat the question went to.
    pub fn settle(&mut self, chats: &[SideChat]) {
        if let Some(asked) = &self.asked {
            let had = |chat: &SideChat| asked.before.iter().find(|(id, _)| *id == chat.id);
            let arrived = chats.iter().find(|chat| match had(chat) {
                None => true,
                Some((_, count)) => questions(chat) > *count,
            });
            if let Some(chat) = arrived {
                self.chat = Some(chat.id.clone());
                self.asked = None;
            }
        }
        // Only the newest chats are kept.
        if self.asked.is_none() && !chats.iter().any(|c| Some(&c.id) == self.chat.as_ref()) {
            self.chat = None;
        }
    }
}

/// The side chat that is shown.
pub fn shown_chat(state: &AppState) -> Option<&SideChat> {
    let id = state.side_view.chat.as_ref()?;
    state.side_chats.iter().find(|chat| chat.id == *id)
}

/// The agent the next question goes to: the chat's own, or the main chat's.
pub fn side_agent(state: &AppState) -> AgentChoice {
    let chat = shown_chat(state).filter(|_| !state.side_view.past);
    if let Some(chat) = chat {
        return chat.agent.clone();
    }
    state.side_view.agent.clone().unwrap_or_else(|| {
        let key = active_provider_key(state);
        AgentChoice {
            app: ProviderKind::parse(key).unwrap_or(ProviderKind::ClaudeCode),
            model: chosen_model(state, key).map(|model| model.id),
            effort: chosen_effort(state, key),
        }
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum SideChatEvent {
    Open,
    Close,
    /// Lists the past chats.
    Past,
    Show(String),
    Send,
    Stop,
    Focus,
    /// Puts an answer in the main chat's message box. The person sends it.
    Paste(String),
    Agent(ModelSwitchEvent),
    OpenLink(String),
}

/// What the panel is drawn with, beside the state.
pub(crate) struct SidePanel<'a> {
    pub(crate) width: f32,
    pub(crate) focused: bool,
    /// It stands next to the main chat; else in its place, with the way back over it.
    pub(crate) beside: bool,
    pub(crate) scroll: &'a ScrollHandle,
}

pub(crate) fn render_side_chat<F>(
    state: &AppState,
    theme: &CecilTheme,
    fonts: &BundledFonts,
    panel: &SidePanel<'_>,
    on_event: F,
) -> Div
where
    F: Fn(SideChatEvent, &mut Window, &mut App) + Clone + 'static,
{
    let body = if state.side_view.past {
        render_past(state, theme, on_event.clone())
    } else {
        render_talk(state, theme, fonts, panel.scroll, on_event.clone())
    };
    slab(SlabTone::Shade, theme)
        .size_full()
        .debug_selector(|| "side-chat".into())
        .font_family(fonts.ui_sans.clone())
        .text_color(ink(theme))
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(render_head(
            state,
            theme,
            fonts,
            panel.beside,
            on_event.clone(),
        ))
        .child(body)
        .child(render_box(state, theme, panel, on_event))
}

/// "Side chat" or "Past chats", and the buttons beside it.
fn render_head<F>(
    state: &AppState,
    theme: &CecilTheme,
    fonts: &BundledFonts,
    beside: bool,
    on_event: F,
) -> Div
where
    F: Fn(SideChatEvent, &mut Window, &mut App) + Clone + 'static,
{
    let past = state.side_view.past;
    let shown = state.side_view.chat.as_ref();
    let others = state.side_chats.iter().any(|c| Some(&c.id) != shown);
    let on_past = on_event.clone();
    let list = (!past && others).then(|| {
        button("side-past", "Past chats", theme)
            .size(ButtonSize::Small)
            .on_click(move |_, window, cx| on_past(SideChatEvent::Past, window, cx))
    });
    let close = beside.then(|| {
        icon_button("side-close", Icon::Close, "Close", theme)
            .size(ButtonSize::Small)
            .spoken("Close the side chat")
            .on_click(move |_, window, cx| on_event(SideChatEvent::Close, window, cx))
    });
    div()
        .w_full()
        .flex_shrink_0()
        .min_h(px(50.0))
        .pl(px(WORDS_PAD))
        .pr(px(BUTTONS_PAD))
        .pt(px(BUTTONS_PAD))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .font_family(fonts.display.clone())
                .text_size(px(17.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(crate::reach::says(if past {
                    "Past chats"
                } else {
                    "Side chat"
                })),
        )
        .children(list)
        .children(close)
}

/// The first question of each kept chat. A click shows that chat again.
fn render_past<F>(state: &AppState, theme: &CecilTheme, on_event: F) -> AnyElement
where
    F: Fn(SideChatEvent, &mut Window, &mut App) + Clone + 'static,
{
    let rows = state.side_chats.iter().map(|chat| {
        let asked = chat.messages.iter().find(|m| m.is_user);
        let words = asked.map_or("Side chat", |m| m.text.trim()).to_string();
        let (on_show, id) = (on_event.clone(), chat.id.clone());
        div()
            .id(SharedString::from(format!("side-past-{id}")))
            .control(Role::Button, words.clone(), theme)
            .relative()
            .w_full()
            .flex_shrink_0()
            .px(px(14.0))
            .py(px(11.0))
            .rounded(px(9.0))
            .bg(theme.boxes.bubble)
            .text_size(px(15.0))
            .line_height(px(22.0))
            .cursor_pointer()
            .child(crate::components::control_wash(9.0, false, theme))
            .on_click(move |_, window, cx| on_show(SideChatEvent::Show(id.clone()), window, cx))
            .child(div().w_full().truncate().child(words))
    });
    div()
        .id("side-past-list")
        .role(Role::List)
        .flex_1()
        .min_h(px(0.0))
        .overflow_y_scroll()
        .px(px(WORDS_PAD))
        .pt(px(12.0))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .children(rows)
        .into_any_element()
}

fn render_talk<F>(
    state: &AppState,
    theme: &CecilTheme,
    fonts: &BundledFonts,
    scroll: &ScrollHandle,
    on_event: F,
) -> AnyElement
where
    F: Fn(SideChatEvent, &mut Window, &mut App) + Clone + 'static,
{
    let chat = shown_chat(state);
    let asked = state.side_view.asked.as_ref();
    let messages = chat.map_or(&[][..], |chat| &chat.messages);
    let said = |id: &str, text: &str| {
        let on_link = on_event.clone();
        crate::markdown::render_markdown(id, text, ink(theme), theme, fonts, move |url, w, cx| {
            on_link(SideChatEvent::OpenLink(url), w, cx);
        })
    };
    let mine = |id: &str, text: &str| {
        let words = bubble(said(id, text), theme);
        div().w_full().flex().justify_end().child(words)
    };
    let works = asked.is_some() || chat.is_some_and(|chat| chat.working);
    let row = |m: &ChatMessage| {
        if m.is_user {
            mine(&m.id, &m.text)
        } else {
            div().w_full().child(said(&m.id, &m.text))
        }
    };
    let spoken = messages.iter().filter(|m| !m.text.trim().is_empty());
    let answer = messages.last().filter(|m| !m.is_user && !works);
    let paste = answer.map(|answer| {
        let (on_paste, text) = (on_event.clone(), answer.text.clone());
        let paste = button("side-paste", "Paste into main chat", theme)
            .size(ButtonSize::Small)
            .on_click(move |_, w, cx| on_paste(SideChatEvent::Paste(text.clone()), w, cx));
        div().flex().child(paste)
    });
    let line = |words: &str| div().w_full().child(crate::reach::says(words.to_string()));
    let empty = messages.is_empty() && asked.is_none();
    div()
        .id("side-talk")
        .role(Role::Log)
        .aria_label("Side chat")
        .flex_1()
        .min_h(px(0.0))
        .overflow_y_scroll()
        .track_scroll(scroll)
        .child(
            div()
                .w_full()
                .min_h_full()
                .px(px(WORDS_PAD))
                .py(px(12.0))
                .text_size(px(15.0))
                .line_height(px(22.0))
                .flex()
                .flex_col()
                .justify_end()
                .gap(px(14.0))
                .children(spoken.map(row))
                .children(asked.map(|asked| mine("side-asked", &asked.text)))
                .children(works.then(|| line("Looking at your video")))
                .children(
                    chat.and_then(|c| c.error.as_deref())
                        .filter(|_| !works)
                        .map(line),
                )
                .children(paste)
                .children(empty.then(|| line("This chat can't change your video."))),
        )
        .into_any_element()
}

/// The words, the agent they go to, and Send.
fn render_box<F>(state: &AppState, theme: &CecilTheme, panel: &SidePanel<'_>, on_event: F) -> Div
where
    F: Fn(SideChatEvent, &mut Window, &mut App) + Clone + 'static,
{
    let view = &state.side_view;
    let send = |event: SideChatEvent| {
        let on_event = on_event.clone();
        move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
            on_event(event.clone(), window, cx);
        }
    };
    let works = shown_chat(state).is_some_and(|chat| chat.working) && !view.past;
    let agent = side_agent(state);
    let name = provider_label(agent.app.as_str());
    let toggle = SideChatEvent::Agent(ModelSwitchEvent::TogglePopover);
    let who = button("side-agent", name, theme)
        .size(ButtonSize::Small)
        .spoken(format!("Agent of the side chat: {name}"))
        .mark(agent_app_mark(name, ink(theme)))
        .lit(if view.picking { 0.7 } else { 0.0 })
        .on_click(send(toggle));
    let stop = works.then(|| {
        icon_button("side-stop", Icon::Stop, "Stop", theme)
            .size(ButtonSize::Small)
            .spoken("Stop the answer")
            .on_click(send(SideChatEvent::Stop))
    });
    let empty = view.draft.trim().is_empty();
    let words = div()
        .id("side-chat-input")
        .w_full()
        .min_h(px(54.0))
        .max_h(px(150.0))
        .overflow_y_scroll()
        .px(px(WORDS_PAD))
        .pt(px(14.0))
        .pb(px(6.0))
        .cursor_text()
        .on_click(send(SideChatEvent::Focus))
        .child(render_editable_multiline(
            &view.draft,
            "What do you want to know?",
            panel.focused,
            ink(theme),
            ink(theme),
            theme,
        ));
    let row = div()
        .w_full()
        .px(px(BUTTONS_PAD))
        .pb(px(BUTTONS_PAD))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(who)
        .child(div().flex_1())
        .children(stop)
        .child(
            button("side-send", "Send", theme)
                .size(ButtonSize::Small)
                .lit(if empty { 0.0 } else { 0.7 })
                .on_click(send(SideChatEvent::Send)),
        );
    let picker = render_picker(state, theme, panel.width, &agent, on_event);
    div()
        .relative()
        .w_full()
        .flex_shrink_0()
        .p(px(BUTTONS_PAD))
        .children(picker)
        .child(
            slab(SlabTone::Shade, theme)
                .w_full()
                .bg(theme.bg0)
                .relative()
                .child(crate::motion::remember_place(BOX_PLACE))
                .flex()
                .flex_col()
                .child(words)
                .child(row),
        )
}

fn render_picker<F>(
    state: &AppState,
    theme: &CecilTheme,
    width: f32,
    agent: &AgentChoice,
    on_event: F,
) -> Option<AnyElement>
where
    F: Fn(SideChatEvent, &mut Window, &mut App) + Clone + 'static,
{
    let view = &state.side_view;
    if !view.picking {
        return None;
    }
    let picked = PendingModelSwitch {
        provider: agent.app.as_str().to_string(),
        model: agent.model.clone(),
        effort: agent.effort.clone(),
    };
    let picking = Picking {
        current: provider_key(agent.app),
        picked: view.browsed.is_none().then_some(&picked),
        browsed: view.browsed.as_deref(),
        asks: false,
    };
    let on_close = on_event.clone();
    let picker = render_agent_picker(
        state,
        picking,
        (width - 2.0 * BUTTONS_PAD).min(crate::agent_picker::PICKER_W),
        crate::new_video::DockPalette::for_stage(false, theme),
        theme,
        move |event, window, cx| on_event(SideChatEvent::Agent(event), window, cx),
    );
    let sheet = div()
        .id("side-agent-picker")
        .absolute()
        .left(px(BUTTONS_PAD))
        .bottom(gpui::relative(1.0))
        .occlude()
        .on_mouse_down_out(move |press, window, cx| {
            // The button that opened it is in the box: its own click closes it again.
            let on_box = crate::motion::place_on_screen(BOX_PLACE)
                .is_some_and(|place| place.contains(&press.position));
            if !on_box {
                let close = SideChatEvent::Agent(ModelSwitchEvent::ClosePopover);
                on_close(close, window, cx);
            }
        })
        .child(picker);
    Some(deferred(sheet).with_priority(3).into_any_element())
}

fn provider_key(app: ProviderKind) -> &'static str {
    crate::model_switch::normalize_provider_key(app.as_str())
}

/// Over the side chat where it has the main chat's place: what the main agent does or asks, Stop,
/// and the way back. A `low` panel has no room for what it does.
pub(crate) fn render_way_back<F>(
    state: &AppState,
    theme: &CecilTheme,
    fonts: &BundledFonts,
    (controls, low): (bool, bool),
    on_back: F,
    on_stop: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> Div
where
    F: Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
{
    let asks = state.decision.as_ref().map(|open| open.question.clone());
    let works = crate::drawer::agent_can_pause(state);
    let title = asks
        .clone()
        .or_else(|| (works && !low).then(|| crate::work_box::work_title(state)));
    let stop = (works && asks.is_none() && controls).then(|| {
        icon_button("side-stop-main", Icon::Stop, "Stop", theme)
            .size(ButtonSize::Small)
            .spoken("Stop agent")
            .on_click(on_stop)
    });
    slab(SlabTone::Shade, theme)
        .w_full()
        .flex_shrink_0()
        .p(px(BUTTONS_PAD))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .children(title.map(|words| {
            div()
                .px(px(WORDS_PAD - BUTTONS_PAD))
                .pt(px(4.0))
                .font_family(fonts.display.clone())
                .text_size(px(17.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ink(theme))
                .line_clamp(2)
                .child(crate::reach::says(words))
        }))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    button("side-back", "Back to main chat", theme)
                        .size(ButtonSize::Small)
                        .lit(if asks.is_some() { 0.7 } else { 0.0 })
                        .on_click(on_back),
                )
                .children(stop),
        )
}
