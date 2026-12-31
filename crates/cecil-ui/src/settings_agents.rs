//! The Agents panel: the mascots with the connection of the one at the front, what agents may do,
//! and the other apps that can use cecil.

use std::rc::Rc;

use cecil_agent::connections::{AgentLink, CommandLink, Connections};
use cecil_agent::listener::{NOBODY, hearing_models};
use cecil_agent::setup::SingleClient;
use gpui::{App, Div, FontWeight, Hsla, IntoElement, RenderOnce, Window, div, prelude::*, px};

use crate::mascots::{CAST, Front, Lineup};
use crate::settings::SettingsEvent;
use crate::settings_panels::{
    CONTROL_W, button, group_title, noted_choices, rows, setting_row, side_by_side, switch, word,
};
use crate::state::AppState;
use crate::theme::{BundledFonts, CecilTheme};

/// How `client` is connected; `None` until cecil has looked.
fn link_of(links: Option<&Connections>, client: SingleClient) -> Option<&AgentLink> {
    let (_, link) = links?.agents.iter().find(|(agent, _)| *agent == client)?;
    Some(link)
}

/// Which of `CAST` cecil is not connected to.
pub(crate) fn locked(links: Option<&Connections>) -> [bool; 3] {
    CAST.map(|client| {
        !matches!(
            link_of(links, client),
            Some(AgentLink::UpToDate | AgentLink::NeedsUpdate { .. })
        )
    })
}

/// What a screen reader says about a link after the agent's name.
fn spoken(link: Option<&AgentLink>) -> &'static str {
    match link {
        None => "checking",
        Some(AgentLink::UpToDate) => "connected",
        Some(AgentLink::NeedsUpdate { .. }) => "needs an update",
        Some(AgentLink::NotConnected) => "not connected",
        Some(AgentLink::NotInstalled) => "not on this Mac",
        Some(AgentLink::Blocked(_)) => "setup issue",
    }
}

/// Who stands at the front when the panel opens: the agent that needs something most, or the one
/// used last.
fn first_front(links: Option<&Connections>, last_used: &str) -> usize {
    let need = |client| match link_of(links, client) {
        Some(AgentLink::NeedsUpdate { .. } | AgentLink::Blocked(_)) => 3,
        Some(AgentLink::NotConnected) => 2,
        Some(AgentLink::NotInstalled) => 1,
        Some(AgentLink::UpToDate) | None => 0,
    };
    let most = CAST.map(need).into_iter().max().unwrap_or(0);
    let used = crate::model_switch::normalize_provider_key(last_used);
    CAST.iter()
        .position(|client| {
            if most > 0 {
                need(*client) == most
            } else {
                crate::model_switch::normalize_provider_key(client.label()) == used
            }
        })
        .unwrap_or(0)
}

type Act = Rc<dyn Fn(SettingsEvent, &mut Window, &mut App)>;

/// The mascots, and beside them the name, state and button of the one at the front.
#[derive(IntoElement)]
struct Agents {
    links: Option<Connections>,
    last_used: String,
    w: f32,
    theme: CecilTheme,
    fonts: BundledFonts,
    act: Act,
}

/// The front agent's name, how it is connected, and the one thing to do about it.
fn front_words(
    client: SingleClient,
    link: Option<&AgentLink>,
    theme: &CecilTheme,
    fonts: &BundledFonts,
    act: &Act,
) -> Div {
    let connect = SettingsEvent::ConnectAgent(client);
    let install = SettingsEvent::OpenExternalInstall(client.install_url().to_string());
    let (state, todo) = match link {
        None => ("Checking".to_string(), None),
        Some(AgentLink::UpToDate) => ("Connected".to_string(), None),
        Some(AgentLink::NotInstalled) => ("Not on this Mac.".to_string(), Some(("Get", install))),
        Some(AgentLink::NotConnected) => (
            "Works in cecil. Connect to use from its app too.".to_string(),
            Some(("Connect", connect)),
        ),
        Some(AgentLink::NeedsUpdate { why, .. }) => (why.clone(), Some(("Update", connect))),
        Some(AgentLink::Blocked(why)) => (why.clone(), None),
    };
    let act = act.clone();
    let send = move |event: SettingsEvent, window: &mut Window, cx: &mut App| {
        act(event, window, cx);
    };
    div()
        .flex()
        .flex_col()
        .items_start()
        .child(
            div()
                .font_family(fonts.display.clone())
                .text_size(px(34.0))
                .line_height(px(42.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(crate::reach::says(client.label())),
        )
        .child(
            div()
                .text_size(px(18.0))
                .line_height(px(25.0))
                .child(crate::reach::says(state)),
        )
        .children(todo.map(|(label, event)| {
            let id = format!("connect-{}", client.program());
            div()
                .pt(px(16.0))
                .child(button(id, label, event, theme, &send))
        }))
}

impl RenderOnce for Agents {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        const H: f32 = 196.0;
        /// Narrowest room for the words beside the mascots; else they go under them.
        const WORDS_W: f32 = 240.0;
        let links = self.links.as_ref();
        let first = first_front(links, &self.last_used);
        let front = window.use_keyed_state("agents-front", cx, |_, _| Front::new(first));
        let who = front.read(cx).who();
        let w = self.w.min(470.0);
        let (theme, fonts, act) = (self.theme, self.fonts, self.act);
        let link = link_of(links, CAST[who]).cloned();
        let lineup = Lineup {
            front,
            locked: locked(links),
            spoken: CAST.map(|client| {
                format!("{}, {}", client.label(), spoken(link_of(links, client))).into()
            }),
            w,
            h: H,
            ground: Hsla {
                a: 1.0,
                ..crate::overlays::sheet_fill(&theme)
            },
            theme,
        };
        let beside = self.w >= w + 24.0 + WORDS_W;
        div()
            .w_full()
            .flex()
            .map(|el| {
                if beside {
                    el.items_center()
                } else {
                    el.flex_col().items_start()
                }
            })
            .gap(px(24.0))
            // The room beside the first mascot is part of its stage.
            .child(div().flex_shrink_0().ml(px(-18.0)).child(lineup))
            .child(
                div()
                    .min_h(px(132.0))
                    .map(|el| if beside { el.flex_1() } else { el.w_full() })
                    .child(crate::motion::key_fade(
                        "agents-front-words",
                        who,
                        move |_, who, t| {
                            front_words(CAST[who], link.as_ref(), &theme, &fonts, &act).opacity(t)
                        },
                    )),
            )
    }
}

/// Who listens for Claude. Nothing while no app here has a model that hears.
fn who_listens<F>(state: &AppState, theme: &CecilTheme, on_event: &F) -> Option<Div>
where
    F: Fn(SettingsEvent, &mut Window, &mut App) + Clone + 'static,
{
    let listed = state.agent_model_lists.get("agy")?.models.iter();
    let models = hearing_models(listed.map(|m| (&*m.id, &*m.name, m.watches_video)));
    if models.is_empty() {
        return None;
    }
    let off = (NOBODY.to_string(), "Off".to_string());
    let options: Vec<(String, String)> = std::iter::once(off).chain(models).collect();
    let setting = &state.settings.listener;
    // Until the person picks, the first model listens.
    let picked = (options.iter())
        .position(|(id, _)| id == setting)
        .unwrap_or(1);
    let title = "Who listens for Claude";
    let names: Vec<String> = options.iter().map(|(_, name)| name.clone()).collect();
    let on_event = on_event.clone();
    let row = crate::cinema::choice_row("settings-listener", title, names, picked, theme).on_pick(
        move |i, window, cx| on_event(SettingsEvent::SetListener(options[i].0.clone()), window, cx),
    );
    Some(setting_row(
        title,
        Some("Claude can't hear, so another AI tells it what the sound is like.".into()),
        div().w(px(CONTROL_W)).max_w_full().child(row),
    ))
}

pub(crate) fn agents_panel<F>(
    state: &AppState,
    panel_w: f32,
    theme: &CecilTheme,
    fonts: &BundledFonts,
    on_event: &F,
) -> Div
where
    F: Fn(SettingsEvent, &mut Window, &mut App) + Clone + 'static,
{
    let s = &state.settings;
    rows()
        .child(Agents {
            links: state.connections.clone(),
            last_used: s.selected_agent_app.clone(),
            w: panel_w,
            theme: *theme,
            fonts: fonts.clone(),
            act: Rc::new(on_event.clone()),
        })
        .child(noted_choices(
            "settings-helper",
            "Agents at once",
            Some("Claude can call in other agents to help with your video."),
            &[("1", "1"), ("2", "2"), ("3", "3"), ("4", "4"), ("5", "5")],
            |val| s.max_helper_agents.to_string() == val,
            |val| SettingsEvent::SetMaxHelperAgents(val.parse().unwrap_or(1)),
            theme,
            on_event,
        ))
        .children(who_listens(state, theme, on_event))
        .child(setting_row(
            "Read files and the web",
            None,
            switch(
                "settings-agent-read",
                "Read files and the web",
                s.agent_tools_read,
                SettingsEvent::ToggleAgentToolsRead,
                theme,
                on_event,
            ),
        ))
        .child(setting_row(
            "Find music and clips online",
            Some("Free libraries only.".into()),
            switch(
                "settings-web-media",
                "Find music and clips online",
                s.web_media_search,
                SettingsEvent::ToggleWebMediaSearch,
                theme,
                on_event,
            ),
        ))
        .child(setting_row(
            "Also count agents you start in Terminal",
            Some("Only counts work they did on videos in this app.".into()),
            switch(
                "settings-usage-terminal",
                "Also count agents you start in Terminal",
                s.usage_from_terminal,
                SettingsEvent::ToggleUsageFromTerminal,
                theme,
                on_event,
            ),
        ))
        .child(setting_row(
            "Bring your Terminal chats in here",
            Some(
                "Only chats about your video show up here, and they stay saved on your Mac.".into(),
            ),
            switch(
                "settings-terminal-chat",
                "Bring your Terminal chats in here",
                s.show_terminal_chat,
                SettingsEvent::ToggleTerminalChat,
                theme,
                on_event,
            ),
        ))
        .child(setting_row(
            "Claude dev channels",
            Some("Claude sees your new messages right away, even while it's in the middle of something.".into()),
            switch(
                "settings-channels",
                "Claude dev channels",
                s.channels_enabled,
                SettingsEvent::ToggleChannels,
                theme,
                on_event,
            ),
        ))
        .child(group_title("Use cecil from other apps", fonts))
        .child(render_connections(state, theme, on_event))
        .child(setting_row(
            "Manual setup",
            Some("For agents cecil cannot connect itself.".into()),
            side_by_side()
                .child(button(
                    "settings-copy-mcp",
                    "Copy setup",
                    SettingsEvent::CopyMcpConfig,
                    theme,
                    on_event,
                ))
                .child(button(
                    "settings-signin-claude",
                    "Terminal sign-in",
                    SettingsEvent::OpenTerminalSignIn("claude".to_string()),
                    theme,
                    on_event,
                ))
                .child(button(
                    "settings-recheck-agents",
                    "Recheck",
                    SettingsEvent::RecheckReadiness,
                    theme,
                    on_event,
                )),
        ))
}

/// The other apps and the `cecil` command, each with its one button.
fn render_connections<F>(state: &AppState, theme: &CecilTheme, on_event: &F) -> Div
where
    F: Fn(SettingsEvent, &mut Window, &mut App) + Clone + 'static,
{
    let said = |label: &'static str| word(label).into_any_element();
    let act = |id: String, label: &'static str, event: SettingsEvent| {
        button(id, label, event, theme, on_event).into_any_element()
    };

    // Cursor and VS Code take their own links; Claude Desktop opens a saved extension. cecil
    // writes nothing into those apps' files.
    let program = cecil_platform::own_program();
    let card = rows()
        .child(setting_row(
            "Cursor",
            None,
            act(
                "connect-cursor".into(),
                "Add",
                SettingsEvent::OpenMcpInstallLink {
                    app: "Cursor",
                    link: cecil_platform::cursor_install_link(program),
                },
            ),
        ))
        .child(setting_row(
            "VS Code",
            None,
            act(
                "connect-vscode".into(),
                "Add",
                SettingsEvent::OpenMcpInstallLink {
                    app: "VS Code",
                    link: cecil_platform::vscode_install_link(program),
                },
            ),
        ))
        .child(setting_row(
            "Claude Desktop",
            None,
            act(
                "connect-claude-desktop".into(),
                "Add",
                SettingsEvent::SaveClaudeDesktopBundle,
            ),
        ));
    let Some(links) = &state.connections else {
        return card;
    };

    let install = |label| {
        act(
            "connect-command".to_string(),
            label,
            SettingsEvent::InstallCommand,
        )
    };
    let (note, control) = match &links.command {
        CommandLink::UpToDate(_) => (None, said("Installed")),
        CommandLink::NotInstalled => (
            Some("Type \"cecil\" in Terminal.".to_string()),
            install("Install"),
        ),
        CommandLink::NeedsUpdate(_) => (
            Some("Runs another copy of cecil.".to_string()),
            install("Update"),
        ),
        CommandLink::Taken(path) => (
            Some(format!("Another program is at {}.", path.display())),
            said("Path in use"),
        ),
    };
    card.child(setting_row(
        "Terminal command",
        note.map(Into::into),
        control,
    ))
}
