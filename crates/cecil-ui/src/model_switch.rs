//! Active-project model indicator pill and safe mid-chat model/provider switcher.
//!
//! The button at the composer's left edge names the agent and opens the agent picker
//! (`agent_picker`) over the composer. What a switch costs in a running chat is worked out by
//! `analyze_model_switch`, which covers all 5 edge cases, and asked by `switch_question`.

use gpui::{App, FontWeight, Window, deferred, div, prelude::*, px};

use crate::agent_picker::effort_label;
use crate::components::{agent_app_mark, control_wash};
use crate::reach::Reach;
use crate::state::{AppState, PendingModelSwitch};
use crate::theme::{BundledFonts, CecilTheme, Geometry, ThemeMode, hex, hexa};

/// Known provider keys in display order.
pub const PROVIDER_KEYS: [&str; 3] = ["claude-code", "codex", "agy"];

/// Events of the agent picker, and of the button that opens it in the chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelSwitchEvent {
    TogglePopover,
    ClosePopover,
    /// Look at an agent that is not on this Mac: it says how to set it up, and is not picked.
    BrowseProvider(String),
    OpenAgentSettings,
    PickTarget {
        provider: String,
        model: Option<String>,
        effort: Option<String>,
    },
    ConfirmSwitch {
        reset_session: bool,
        stop_active: bool,
    },
    CancelPending,
}

/// Snapshot of the current model/provider state fed into `analyze_model_switch`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelSwitchContext {
    pub current_provider: String,
    pub current_model: Option<String>,
    pub current_effort: Option<String>,
    pub current_watches_video: bool,
    pub target_provider: String,
    pub target_model: Option<String>,
    pub target_effort: Option<String>,
    pub target_watches_video: bool,
    pub message_count: usize,
    pub has_session: bool,
    pub any_working: bool,
}

/// Action button layout shown when confirming a model/provider switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchConfirmMode {
    /// Brand-new empty idle chat: apply immediately in one click.
    Immediate,
    /// Active turn is running: offer waiting for next turn or stopping now.
    RunningTurn,
    /// Idle chat switching to a different provider: always starts a fresh session.
    CrossProvider,
    /// Idle chat switching model or effort on the same provider: offer keep vs fresh session.
    SameProvider,
}

/// Pure-Rust analysis of token cost, cache reset, capability, and running-turn impacts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelSwitchAdvisory {
    pub requires_confirm: bool,
    pub mode: SwitchConfirmMode,
    pub warnings: Vec<String>,
    pub strong_fresh_hint: bool,
    pub provider_changed: bool,
    pub model_changed: bool,
    pub effort_changed: bool,
    pub video_downgrade: bool,
    pub is_noop: bool,
}

/// Canonical display label for a provider key (`claude-code`, `codex`, `agy`).
pub fn provider_label(key: &str) -> &'static str {
    match key.to_ascii_lowercase().as_str() {
        "codex" => "Codex",
        "agy" | "antigravity" => "Antigravity",
        _ => "Claude Code",
    }
}

/// Normalizes a provider label or key to its canonical settings key.
pub fn normalize_provider_key(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "codex" => "codex",
        "agy" | "antigravity" => "agy",
        _ => "claude-code",
    }
}

/// Whether `provider_key` is installed on this Mac (returns `true` before the first probe).
pub fn provider_installed(state: &AppState, provider_key: &str) -> bool {
    let Some(conns) = state.connections.as_ref() else {
        return true;
    };
    let target = normalize_provider_key(provider_key);
    conns
        .agents
        .iter()
        .find(|(client, _)| normalize_provider_key(client.label()) == target)
        .map(|(_, link)| !matches!(link, cecil_agent::connections::AgentLink::NotInstalled))
        .unwrap_or(true)
}

fn effort_rank(effort: Option<&str>) -> u8 {
    match effort
        .map(|e| e.trim().to_ascii_lowercase())
        .as_deref()
        .unwrap_or("")
    {
        "" | "default" => 0,
        "minimal" | "low" => 1,
        "medium" => 2,
        "high" => 3,
        "xhigh" | "extra high" => 4,
        "max" => 5,
        "ultra" => 6,
        _ => 2,
    }
}

fn is_high_effort(effort: Option<&str>) -> bool {
    matches!(
        effort
            .map(|e| e.trim().to_ascii_lowercase())
            .as_deref()
            .unwrap_or(""),
        "high" | "xhigh" | "extra high" | "max" | "ultra"
    )
}

fn clean_opt(value: Option<&str>) -> Option<&str> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"))
}

/// Evaluates all 5 token, cache-reset, video-capability, and mid-turn switch edge cases.
pub fn analyze_model_switch(ctx: &ModelSwitchContext) -> ModelSwitchAdvisory {
    let cur_provider = normalize_provider_key(&ctx.current_provider);
    let tgt_provider = normalize_provider_key(&ctx.target_provider);
    let cur_model = clean_opt(ctx.current_model.as_deref());
    let tgt_model = clean_opt(ctx.target_model.as_deref());
    let cur_effort = clean_opt(ctx.current_effort.as_deref());
    let tgt_effort = clean_opt(ctx.target_effort.as_deref());

    let provider_changed = cur_provider != tgt_provider;
    let model_changed = provider_changed || cur_model != tgt_model;
    let effort_changed = !provider_changed && cur_effort != tgt_effort;
    let video_downgrade = ctx.current_watches_video && !ctx.target_watches_video;
    let is_noop = !provider_changed && !model_changed && !effort_changed;

    let active_chat = ctx.message_count > 0 || ctx.has_session || ctx.any_working;
    if is_noop || !active_chat {
        return ModelSwitchAdvisory {
            requires_confirm: false,
            mode: SwitchConfirmMode::Immediate,
            warnings: Vec::new(),
            strong_fresh_hint: false,
            provider_changed,
            model_changed,
            effort_changed,
            video_downgrade,
            is_noop,
        };
    }

    let mut warnings = Vec::new();
    let mut strong_fresh_hint = false;

    // 1. Cross-provider switch.
    if provider_changed {
        warnings.push(format!(
            "{} starts with your video as it is now, your first request, and the latest messages. It won't see the older parts of a long chat.",
            provider_label(tgt_provider),
        ));
    } else if model_changed {
        // 2. Same-provider model change.
        let count = ctx.message_count.max(1);
        let msg_word = if count == 1 { "message" } else { "messages" };
        if ctx.message_count >= 8 {
            strong_fresh_hint = true;
            warnings.push(format!(
                "Prompt cache resets for the new model. Keeping this chat re-sends {count} {msg_word} at full uncached input token cost. Starting a fresh session saves tokens."
            ));
        } else {
            warnings.push(format!(
                "Prompt cache resets for the new model. Keeping this chat re-sends {count} {msg_word} at full uncached input token cost."
            ));
        }
    }

    // 3. Effort / reasoning level change.
    if effort_changed || (provider_changed && is_high_effort(tgt_effort)) {
        if tgt_provider == "agy" && effort_changed {
            warnings.push(
                "On Antigravity, changing effort switches the model variant and resets the prompt cache."
                    .to_string(),
            );
        }
        if is_high_effort(tgt_effort) && effort_rank(tgt_effort) > effort_rank(cur_effort) {
            let level = effort_label(tgt_effort.unwrap_or("high"));
            warnings.push(format!(
                "Moving up to {level} effort increases reasoning output token usage and can invalidate the prompt cache."
            ));
        }
    }

    // 4. Native video-watching downgrade.
    if video_downgrade {
        warnings.push(
            "The new model inspects contact sheets instead of native video, which uses more image tokens on visual checks."
                .to_string(),
        );
    }

    // 5. Active turn running.
    if ctx.any_working {
        warnings.push(
            "A turn is running right now. Stopping mid-turn wastes in-progress tokens.".to_string(),
        );
    }

    let mode = if ctx.any_working {
        SwitchConfirmMode::RunningTurn
    } else if provider_changed {
        SwitchConfirmMode::CrossProvider
    } else {
        SwitchConfirmMode::SameProvider
    };

    ModelSwitchAdvisory {
        requires_confirm: true,
        mode,
        warnings,
        strong_fresh_hint,
        provider_changed,
        model_changed,
        effort_changed,
        video_downgrade,
        is_noop,
    }
}

/// Returns the active provider key shown in the composer pill.
pub fn active_provider_key(state: &AppState) -> &'static str {
    if let Some(chat_provider) = state.active_chat_provider.as_deref()
        && !chat_provider.trim().is_empty()
    {
        return normalize_provider_key(chat_provider);
    }
    normalize_provider_key(&state.settings.selected_agent_app)
}

/// Resolves whether the given provider/model combo supports native video watching.
pub fn model_watches_video(state: &AppState, provider_key: &str, model_id: Option<&str>) -> bool {
    let key = normalize_provider_key(provider_key);
    let Some(list) = state.agent_model_lists.get(key) else {
        return false;
    };
    if let Some(id) = clean_opt(model_id) {
        return list
            .models
            .iter()
            .find(|m| m.id == id)
            .is_some_and(|m| m.watches_video);
    }
    list.models.first().is_some_and(|m| m.watches_video)
}

/// Builds a `ModelSwitchContext` from the live `AppState` and a pending target selection.
pub fn switch_context_for(state: &AppState, target: &PendingModelSwitch) -> ModelSwitchContext {
    let cur_key = active_provider_key(state);
    let cur_model = state.settings.agent_models.get(cur_key).cloned();
    let cur_effort = state.settings.agent_efforts.get(cur_key).cloned();
    let cur_watches = model_watches_video(state, cur_key, cur_model.as_deref());
    let tgt_watches = model_watches_video(state, &target.provider, target.model.as_deref());
    let any_working = state.voice.working || state.crew.iter().any(|c| c.working);
    let message_count = state
        .active_chat_message_count
        .max(state.chat_messages.len());

    ModelSwitchContext {
        current_provider: cur_key.to_string(),
        current_model: cur_model,
        current_effort: cur_effort,
        current_watches_video: cur_watches,
        target_provider: target.provider.clone(),
        target_model: target.model.clone(),
        target_effort: target.effort.clone(),
        target_watches_video: tgt_watches,
        message_count,
        has_session: state.active_chat_has_session,
        any_working,
    }
}

/// The agent that gets the note, on the composer. A click opens the agents and their models.
/// `narrow` shows only its app's mark, when the row has two ways to send.
pub fn render_agent_button<F>(
    state: &AppState,
    theme: &CecilTheme,
    narrow: bool,
    on_event: F,
) -> crate::cinema::Button
where
    F: Fn(ModelSwitchEvent, &mut Window, &mut App) + Clone + 'static,
{
    crate::ui_rules::claim_control(
        crate::ui_rules::ControlRole::ModelSwitcher,
        "chat-model-pill",
    );
    let key = active_provider_key(state);
    let provider = provider_label(key);
    let (words, spoken) = if crate::swarm_sheet::active_swarm_count(state) > 0 {
        let summary = crate::swarm_sheet::swarm_pill_summary(state);
        (summary.clone(), summary)
    } else {
        let full = format!("Agent: {}", crate::agent_picker::agent_label(state, key));
        (provider.to_string(), full)
    };
    crate::cinema::button("chat-model-pill", words, theme)
        .size(crate::cinema::ButtonSize::Small)
        .spoken(spoken)
        .mark(agent_app_mark(provider, crate::cinema::ink(theme)))
        .folded(narrow)
        .lit(if state.model_switch_open { 0.7 } else { 0.0 })
        .on_click(move |_, window, cx| on_event(ModelSwitchEvent::TogglePopover, window, cx))
}

/// The chat's agent picker, over the note box. A press beside it closes it.
pub fn render_model_popover<F>(
    state: &AppState,
    theme: &CecilTheme,
    fonts: &BundledFonts,
    width: f32,
    on_event: F,
) -> Option<gpui::AnyElement>
where
    F: Fn(ModelSwitchEvent, &mut Window, &mut App) + Clone + 'static,
{
    if !state.model_switch_open {
        return None;
    }
    let inset = crate::drawer::COMPOSER_INSET;
    let picker_w = (width - 2.0 * inset).min(crate::agent_picker::PICKER_W);
    let palette = crate::new_video::DockPalette::for_stage(false, theme);
    let on_close = on_event.clone();
    let picker = crate::agent_picker::render_agent_picker(
        state,
        crate::agent_picker::Picking::main(state, active_provider_key(state)),
        picker_w,
        palette,
        theme,
        on_event,
    );
    let sheet = div()
        .id("ms-popover")
        .absolute()
        .left(px(inset))
        // Over the composer, however many lines the note has.
        .bottom(gpui::relative(1.0))
        .font_family(fonts.ui_sans.clone())
        .occlude()
        .on_mouse_down_out(move |press, window, cx| {
            // The note box has the button that opened it: its own click closes it again.
            let on_box = crate::motion::place_on_screen(crate::slash_menu::NOTE_BOX_PLACE)
                .is_some_and(|place| place.contains(&press.position));
            if !on_box {
                on_close(ModelSwitchEvent::ClosePopover, window, cx);
            }
        })
        .child(picker);
    Some(deferred(sheet).with_priority(3).into_any_element())
}

/// What the question of a switch needs beside its reasons: its buttons, on two rows in a narrow
/// panel, and the space around them and around the picker.
const ANSWERS_H: f32 = 130.0;

/// What the switch costs, a line each. In a low window they scroll, so the buttons under them
/// stay in it.
fn question_reasons(warnings: &[String], ink: gpui::Hsla) -> gpui::Stateful<gpui::Div> {
    let room = crate::motion::place_on_screen(crate::slash_menu::NOTE_BOX_PLACE)
        .map(|place| f32::from(place.origin.y) - crate::agent_picker::PICKER_H - ANSWERS_H);
    let mut reasons = div()
        .id("ms-reasons")
        .flex()
        .flex_col()
        .gap(px(6.0))
        .when_some(room, |el, room| el.max_h(px(room.max(40.0))))
        .overflow_y_scroll();
    for line in warnings {
        reasons = reasons.child(
            div()
                .text_size(px(12.0))
                .text_color(ink)
                .line_height(px(16.0))
                .flex_shrink_0()
                .child(line.clone()),
        );
    }
    reasons
}

/// What a switch in a running chat costs, and the ways to do it. It opens under the picker's
/// rows and leaves with its answer.
pub(crate) fn switch_question<F>(
    state: &AppState,
    theme: &CecilTheme,
    on_event: F,
) -> impl IntoElement + use<F>
where
    F: Fn(ModelSwitchEvent, &mut Window, &mut App) + Clone + 'static,
{
    let asked = (state.model_switch_pending.as_ref())
        .map(|target| analyze_model_switch(&switch_context_for(state, target)))
        .filter(|advisory| advisory.requires_confirm);
    let theme = *theme;
    crate::motion::presence_keep_h("agent-switch-question", asked, move |advisory, t| {
        let theme = &theme;
        let dark = theme.mode == ThemeMode::Dark;
        let warn_bg = if dark {
            hexa(0xff6b6126)
        } else {
            hexa(0xb3261e16)
        };
        let warn_fg = if dark { hex(0xffd9d5) } else { hex(0x7a1610) };
        let mut warn_box = div()
            .w_full()
            .p(px(10.0))
            .rounded(px(10.0))
            .bg(warn_bg)
            .flex()
            .flex_col()
            .gap(px(6.0));
        warn_box = warn_box.child(question_reasons(&advisory.warnings, warn_fg));

        let mut actions = div()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .pt(px(2.0));

        let on_primary = on_event.clone();
        let on_secondary = on_event.clone();
        let on_cancel = on_event.clone();

        let action_btn = |id: &'static str, label: &'static str, bg: gpui::Hsla, fg: gpui::Hsla| {
            div()
                .id(id)
                .control(gpui::Role::Button, label, theme)
                .h(px(Geometry::BTN_COMPACT_H))
                .px(px(11.0))
                .rounded(px(8.0))
                .bg(bg)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg)
                .whitespace_nowrap()
                .child(control_wash(8.0, true, theme))
                .child(label)
        };
        let main_bg = theme.accent;
        let stop_bg = theme.err;
        let neutral_bg = theme.fg0.opacity(if dark { 0.12 } else { 0.08 });
        let main_ink = theme.on_accent;
        let stop_ink = if dark { theme.on_accent } else { hex(0xffffff) };

        match advisory.mode {
            SwitchConfirmMode::RunningTurn => {
                actions = actions
                    .child(
                        action_btn("ms-confirm-next-turn", "Apply next turn", main_bg, main_ink)
                            .on_click(move |_, window, cx| {
                                on_primary(
                                    ModelSwitchEvent::ConfirmSwitch {
                                        reset_session: advisory.provider_changed,
                                        stop_active: false,
                                    },
                                    window,
                                    cx,
                                );
                            }),
                    )
                    .child(
                        action_btn(
                            "ms-confirm-stop-now",
                            "Stop & switch now",
                            stop_bg,
                            stop_ink,
                        )
                        .on_click(move |_, window, cx| {
                            on_secondary(
                                ModelSwitchEvent::ConfirmSwitch {
                                    reset_session: advisory.provider_changed,
                                    stop_active: true,
                                },
                                window,
                                cx,
                            );
                        }),
                    );
            }
            SwitchConfirmMode::SameProvider => {
                let (keep_bg, keep_fg, fresh_bg, fresh_fg) = if advisory.strong_fresh_hint {
                    (neutral_bg, theme.fg0, main_bg, main_ink)
                } else {
                    (main_bg, main_ink, neutral_bg, theme.fg0)
                };
                actions = actions
                    .child(
                        action_btn("ms-confirm-keep", "Switch & keep chat", keep_bg, keep_fg)
                            .on_click(move |_, window, cx| {
                                on_primary(
                                    ModelSwitchEvent::ConfirmSwitch {
                                        reset_session: false,
                                        stop_active: false,
                                    },
                                    window,
                                    cx,
                                );
                            }),
                    )
                    .child(
                        action_btn(
                            "ms-confirm-fresh",
                            "Fresh session (saves tokens)",
                            fresh_bg,
                            fresh_fg,
                        )
                        .on_click(move |_, window, cx| {
                            on_secondary(
                                ModelSwitchEvent::ConfirmSwitch {
                                    reset_session: true,
                                    stop_active: false,
                                },
                                window,
                                cx,
                            );
                        }),
                    );
            }
            SwitchConfirmMode::CrossProvider => {
                actions = actions.child(
                    action_btn(
                        "ms-confirm-cross",
                        "Switch provider (fresh session)",
                        main_bg,
                        main_ink,
                    )
                    .on_click(move |_, window, cx| {
                        on_primary(
                            ModelSwitchEvent::ConfirmSwitch {
                                reset_session: true,
                                stop_active: false,
                            },
                            window,
                            cx,
                        );
                    }),
                );
            }
            SwitchConfirmMode::Immediate => {}
        }

        actions = actions.child(
            div()
                .id("ms-confirm-cancel")
                .control(gpui::Role::Button, "Cancel", theme)
                .h(px(Geometry::BTN_COMPACT_H))
                .px(px(10.0))
                .rounded(px(8.0))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_mid)
                .child(control_wash(8.0, false, theme))
                .on_click(move |_, window, cx| {
                    on_cancel(ModelSwitchEvent::CancelPending, window, cx);
                })
                .child("Cancel"),
        );

        div().pt(px(8.0)).opacity(t).child(warn_box.child(actions))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_ctx() -> ModelSwitchContext {
        ModelSwitchContext {
            current_provider: "claude-code".to_string(),
            current_model: Some("opus".to_string()),
            current_effort: Some("medium".to_string()),
            current_watches_video: true,
            target_provider: "claude-code".to_string(),
            target_model: Some("opus".to_string()),
            target_effort: Some("medium".to_string()),
            target_watches_video: true,
            message_count: 4,
            has_session: true,
            any_working: false,
        }
    }

    #[test]
    fn empty_idle_chat_applies_immediately() {
        let mut ctx = base_ctx();
        ctx.target_model = Some("sonnet".to_string());
        ctx.message_count = 0;
        ctx.has_session = false;
        ctx.any_working = false;

        let adv = analyze_model_switch(&ctx);
        assert!(!adv.requires_confirm);
        assert_eq!(adv.mode, SwitchConfirmMode::Immediate);
        assert!(adv.warnings.is_empty());
    }

    #[test]
    fn a_switch_to_another_app_says_what_the_new_one_knows() {
        let mut ctx = base_ctx();
        ctx.target_provider = "codex".to_string();
        ctx.target_model = None;
        ctx.target_effort = None;

        let adv = analyze_model_switch(&ctx);
        assert!(adv.requires_confirm);
        assert_eq!(adv.mode, SwitchConfirmMode::CrossProvider);
        assert!(adv.provider_changed);
        assert!(
            adv.warnings
                .iter()
                .any(|w| w.starts_with("Codex starts with") && w.contains("the latest messages"))
        );
    }

    #[test]
    fn same_provider_model_change_warns_and_hints_fresh_at_eight_messages() {
        let mut ctx = base_ctx();
        ctx.target_model = Some("sonnet".to_string());
        ctx.message_count = 5;

        let small = analyze_model_switch(&ctx);
        assert!(small.requires_confirm);
        assert_eq!(small.mode, SwitchConfirmMode::SameProvider);
        assert!(!small.strong_fresh_hint);
        assert!(small.warnings.iter().any(|w| w.contains("5 messages")));

        ctx.message_count = 8;
        let large = analyze_model_switch(&ctx);
        assert!(large.strong_fresh_hint);
        assert!(
            large
                .warnings
                .iter()
                .any(|w| w.contains("8 messages") && w.contains("saves tokens"))
        );
    }

    #[test]
    fn effort_change_warns_for_antigravity_and_high_effort_increase() {
        let mut ctx = base_ctx();
        ctx.current_provider = "agy".to_string();
        ctx.target_provider = "agy".to_string();
        ctx.current_effort = Some("low".to_string());
        ctx.target_effort = Some("high".to_string());

        let adv = analyze_model_switch(&ctx);
        assert!(adv.requires_confirm);
        assert!(adv.effort_changed);
        assert!(adv.warnings.iter().any(|w| w.contains("Antigravity")));
        assert!(
            adv.warnings
                .iter()
                .any(|w| w.contains("reasoning output token"))
        );
    }

    #[test]
    fn video_downgrade_and_running_turn_are_flagged() {
        let mut ctx = base_ctx();
        ctx.target_model = Some("haiku".to_string());
        ctx.target_watches_video = false;
        ctx.any_working = true;

        let adv = analyze_model_switch(&ctx);
        assert!(adv.requires_confirm);
        assert!(adv.video_downgrade);
        assert_eq!(adv.mode, SwitchConfirmMode::RunningTurn);
        assert!(adv.warnings.iter().any(|w| w.contains("contact sheets")));
        assert!(
            adv.warnings
                .iter()
                .any(|w| w.contains("Stopping mid-turn wastes in-progress tokens"))
        );
    }

    #[test]
    fn advisories_never_contain_em_dashes() {
        let mut ctx = base_ctx();
        ctx.current_provider = "claude-code".to_string();
        ctx.target_provider = "codex".to_string();
        ctx.target_watches_video = false;
        ctx.target_effort = Some("xhigh".to_string());
        ctx.any_working = true;
        let adv = analyze_model_switch(&ctx);
        for w in adv.warnings {
            assert!(!w.contains('\u{2014}'));
        }
    }
}
