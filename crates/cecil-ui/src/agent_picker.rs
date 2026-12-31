//! The agent picker: the agents on the left, the picked one's models beside them, and the effort
//! slider under both, and who watches the video for one that cannot. Home's prompt box and the
//! chat's message box open the same one.
//!
//! What is lit is what the next words go to: a click on an agent picks it with the model and
//! effort last used for it, and pointing at a row changes nothing.

use gpui::{
    AnyElement, App, Div, ElementId, FontWeight, Hsla, MouseButton, SharedString, Stateful, Window,
    div, linear_color_stop, linear_gradient, prelude::*, px,
};

use crate::agent_watcher::{WATCHER_H, watcher_row};
use crate::components::{agent_app_mark, control_wash, picked_weight, steady_words};
use crate::model_switch::{
    ModelSwitchEvent, PROVIDER_KEYS, normalize_provider_key, provider_installed, provider_label,
};
use crate::motion::{MotionSpec, key_fade, mix, tween, tween_on};
use crate::new_video::{DockPalette, menu_shell, option_words, picked_option};
use crate::reach::Reach;
use crate::state::{AgentModelChoice, AppState, PendingModelSwitch};
use crate::theme::{CecilTheme, Geometry, hex};

/// The picker's width where there is room: the same for every agent, so a pick never resizes it.
pub(crate) const PICKER_W: f32 = 400.0;
/// Its height without the question a switch in a running chat asks.
pub(crate) const PICKER_H: f32 = 2.0 * PAD + COLUMNS_H + GAP + EFFORT_H + GAP + WATCHER_H;

const PAD: f32 = 10.0;
const GAP: f32 = 8.0;
/// Five models and half of the sixth, which shows that a longer list scrolls.
const COLUMNS_H: f32 = 176.0;
/// Kept even for an agent with no choice of effort.
const EFFORT_H: f32 = 56.0;
/// "Effort" and, where the stops have no room for their words, the picked level under it.
const EFFORT_LABEL_W: f32 = 64.0;
/// The narrowest stop whose word stays clear of the words beside it. "Extra high" is a little
/// wider, between two short ones.
const EFFORT_STOP_W: f32 = 42.0;

/// How long one agent's models take to fade into another's.
const AGENT_FADE: std::time::Duration = std::time::Duration::from_millis(140);

/// The model chosen for `app`, while the app still lists it; `None` is Default.
pub(crate) fn chosen_model(state: &AppState, app: &str) -> Option<AgentModelChoice> {
    let kind = normalize_provider_key(app);
    let saved = state.settings.agent_models.get(kind)?;
    let list = state.agent_model_lists.get(kind)?;
    list.models.iter().find(|m| &m.id == saved).cloned()
}

/// The effort levels `app` takes with `model` (`None`: its own default model), lowest first.
fn levels_for(state: &AppState, app: &str, model: Option<&str>) -> Vec<String> {
    let Some(list) = state.agent_model_lists.get(normalize_provider_key(app)) else {
        return Vec::new();
    };
    match model {
        Some(id) => (list.models.iter().find(|m| m.id == id))
            .map(|m| m.efforts.clone())
            .unwrap_or_default(),
        None => list.default_efforts.clone(),
    }
}

/// The level chosen for `app`, while its chosen model takes it; `None` is Default.
pub(crate) fn chosen_effort(state: &AppState, app: &str) -> Option<String> {
    let kind = normalize_provider_key(app);
    let saved = state.settings.agent_efforts.get(kind)?;
    let model = state.settings.agent_models.get(kind);
    levels_for(state, kind, model.map(String::as_str))
        .into_iter()
        .find(|level| level == saved)
}

/// A level as the picker shows it: `xhigh` is Extra high, others start with a capital.
pub(crate) fn effort_label(level: &str) -> String {
    if level == "xhigh" {
        return "Extra high".to_string();
    }
    let mut chars = level.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The agent, and its model and level when one is picked ("Claude Code, Opus 4.6, High").
pub(crate) fn agent_label(state: &AppState, app: &str) -> String {
    let model = chosen_model(state, app).map(|m| m.name);
    let effort = chosen_effort(state, app).map(|e| effort_label(&e));
    [Some(provider_label(app).to_string()), model, effort]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ")
}

/// What one agent's side of the picker shows as picked.
#[derive(Clone, Copy)]
struct Shown<'a> {
    kind: &'static str,
    model: Option<&'a str>,
    effort: Option<&'a str>,
}

impl Shown<'_> {
    fn pick(self, model: Option<String>, effort: Option<String>) -> ModelSwitchEvent {
        ModelSwitchEvent::PickTarget {
            provider: self.kind.to_string(),
            model,
            effort,
        }
    }
}

/// What the picker is opened for.
#[derive(Clone, Copy)]
pub(crate) struct Picking<'a> {
    /// The agent that is picked now.
    pub(crate) current: &'static str,
    /// Picked in place of what is saved: a switch that waits for an answer, or a side chat's own.
    pub(crate) picked: Option<&'a PendingModelSwitch>,
    /// The agent that is looked at and not on this Mac.
    pub(crate) browsed: Option<&'a str>,
    /// A switch asks first when it costs the chat something.
    pub(crate) asks: bool,
}

impl<'a> Picking<'a> {
    /// The main chat's agent, or Home's.
    pub(crate) fn main(state: &'a AppState, current: &'static str) -> Self {
        Self {
            current,
            picked: state.model_switch_pending.as_ref(),
            browsed: state.model_switch_provider.as_deref(),
            asks: true,
        }
    }
}

/// What is picked for `kind`: `picked`, or what is saved.
fn shown_for<'a>(
    state: &'a AppState,
    picked: Option<&'a PendingModelSwitch>,
    kind: &'static str,
) -> Shown<'a> {
    let waiting = picked.filter(|p| normalize_provider_key(&p.provider) == kind);
    let (model, effort) = match waiting {
        Some(p) => (p.model.as_ref(), p.effort.as_ref()),
        None => (
            state.settings.agent_models.get(kind),
            state.settings.agent_efforts.get(kind),
        ),
    };
    Shown {
        kind,
        model: model.map(String::as_str),
        effort: effort.map(String::as_str),
    }
}

/// The picker, `width` wide.
pub(crate) fn render_agent_picker<F>(
    state: &AppState,
    picking: Picking<'_>,
    width: f32,
    palette: DockPalette,
    theme: &CecilTheme,
    on_event: F,
) -> Div
where
    F: Fn(ModelSwitchEvent, &mut Window, &mut App) + Clone + 'static,
{
    let looked_at = (picking.picked.map(|p| p.provider.as_str())).or(picking.browsed);
    let kind = looked_at.map_or(picking.current, normalize_provider_key);
    let inner = width - 2.0 * PAD;
    let agents_w = (inner * 0.43).clamp(118.0, 166.0);

    let mut model_layers = Vec::new();
    let mut effort_layers = Vec::new();
    let mut watcher_layers = Vec::new();
    for key in PROVIDER_KEYS {
        let shown = shown_for(state, picking.picked, key);
        let (models, effort) = if provider_installed(state, key) {
            (
                model_column(state, shown, palette, theme, on_event.clone()).into_any_element(),
                effort_row(state, shown, inner, palette, theme, on_event.clone())
                    .map(IntoElement::into_any_element),
            )
        } else {
            let setup = not_installed(key, palette, theme, on_event.clone());
            (setup.into_any_element(), None)
        };
        let watcher = watcher_row(state, key, shown.model, palette, theme, on_event.clone());
        watcher_layers.push((key, Some(watcher.into_any_element())));
        model_layers.push((key, Some(models)));
        effort_layers.push((key, effort));
    }

    menu_shell(theme, palette, 18.0)
        .w(px(width))
        .p(px(PAD))
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(COLUMNS_H))
                .flex()
                .flex_row()
                .child(
                    agent_column(state, kind, palette, theme, on_event.clone())
                        .w(px(agents_w))
                        .flex_shrink_0(),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .ml(px(10.0))
                        .child(cross_fade_layers("agent-models-fade", kind, model_layers)),
                ),
        )
        .child(
            div()
                .relative()
                .h(px(EFFORT_H))
                .mt(px(GAP))
                .child(cross_fade_layers("agent-effort-fade", kind, effort_layers)),
        )
        .child(
            div()
                .relative()
                .h(px(WATCHER_H))
                .mt(px(GAP))
                .rounded(px(12.0))
                .bg(palette.ink.opacity(0.05))
                .child(cross_fade_layers(
                    "agent-watcher-fade",
                    kind,
                    watcher_layers,
                )),
        )
        .children(
            (picking.asks).then(|| crate::model_switch::switch_question(state, theme, on_event)),
        )
}

/// The agents, and the way to more of them.
fn agent_column<F>(
    state: &AppState,
    picked: &'static str,
    palette: DockPalette,
    theme: &CecilTheme,
    on_event: F,
) -> Div
where
    F: Fn(ModelSwitchEvent, &mut Window, &mut App) + Clone + 'static,
{
    let ring = theme.sapphire_ink.opacity(0.14);
    let mut list = div().flex().flex_col().gap(px(2.0));
    for key in PROVIDER_KEYS {
        let name = provider_label(key);
        let active = key == picked;
        let event = if provider_installed(state, key) {
            // As it was last used. A model the app no longer lists shows as Default.
            let settings = &state.settings;
            ModelSwitchEvent::PickTarget {
                provider: key.to_string(),
                model: settings.agent_models.get(key).cloned(),
                effort: settings.agent_efforts.get(key).cloned(),
            }
        } else {
            ModelSwitchEvent::BrowseProvider(key.to_string())
        };
        let on_pick = on_event.clone();
        let row = div()
            .id(SharedString::from(format!("agent-{key}")))
            .debug_selector(|| format!("agent-{key}"))
            .control(gpui::Role::RadioButton, name, theme)
            .aria_selected(active)
            .relative()
            .h(px(34.0))
            .px(px(9.0))
            .rounded(px(10.0))
            .text_size(px(Geometry::TEXT_CONTROL_COMPACT))
            .font_weight(FontWeight::MEDIUM)
            .flex()
            .flex_row()
            .items_center()
            .cursor_pointer()
            .focus_visible(move |s| s.bg(ring))
            .child(control_wash(10.0, false, theme))
            .on_click(move |_, window, cx| on_pick(event.clone(), window, cx));
        let (quiet, lit) = (palette.ink_mid, palette.ink);
        list = list.child(picked_option(row, active, palette).child(option_words(
            active,
            8.0,
            palette,
            move |t| {
                vec![
                    agent_app_mark(name, mix(quiet, lit, t)).into_any_element(),
                    name.into_any_element(),
                ]
            },
        )));
    }
    list.child(
        div()
            .id("agent-more")
            .control(gpui::Role::Button, "Set up another agent", theme)
            .relative()
            .mt(px(4.0))
            .min_h(px(32.0))
            .px(px(9.0))
            .py(px(6.0))
            .rounded(px(10.0))
            .text_color(palette.ink_mid)
            .text_size(px(12.0))
            .line_height(px(16.0))
            .font_weight(FontWeight::MEDIUM)
            .flex()
            .items_center()
            .cursor_pointer()
            .child(palette.wash(10.0))
            .on_click(move |_, window, cx| {
                on_event(ModelSwitchEvent::OpenAgentSettings, window, cx);
            })
            .child("Set up another agent..."),
    )
}

/// In the models' place, for an agent that is not on this Mac.
fn not_installed<F>(key: &'static str, palette: DockPalette, theme: &CecilTheme, on_event: F) -> Div
where
    F: Fn(ModelSwitchEvent, &mut Window, &mut App) + 'static,
{
    let name = provider_label(key);
    div()
        .size_full()
        .p(px(9.0))
        .flex()
        .flex_col()
        .items_start()
        .gap(px(10.0))
        .text_size(px(Geometry::TEXT_CONTROL_COMPACT))
        .text_color(palette.ink)
        .child(format!("{name} is not installed on this Mac."))
        .child(
            crate::cinema::button(
                SharedString::from(format!("agent-setup-{key}")),
                "Set up",
                theme,
            )
            .size(crate::cinema::ButtonSize::Small)
            .spoken(format!("Set up {name}"))
            .on_click(move |_, window, cx| {
                on_event(ModelSwitchEvent::OpenAgentSettings, window, cx);
            }),
        )
}

/// One agent's models: Default first, then the app's own list by its own names.
fn model_column<F>(
    state: &AppState,
    shown: Shown<'_>,
    palette: DockPalette,
    theme: &CecilTheme,
    on_event: F,
) -> Stateful<Div>
where
    F: Fn(ModelSwitchEvent, &mut Window, &mut App) + Clone + 'static,
{
    let listed = state
        .agent_model_lists
        .get(shown.kind)
        .map(|list| list.models.clone())
        .unwrap_or_default();
    // A saved model the app no longer lists is its default.
    let picked = shown.model.filter(|id| listed.iter().any(|m| m.id == *id));
    let choices = std::iter::once((None, "Default".to_string(), false)).chain(
        listed
            .iter()
            .map(|m| (Some(m.id.clone()), m.name.clone(), m.watches_video)),
    );
    let ring = theme.sapphire_ink.opacity(0.14);
    let mut column = div()
        .id("agent-models")
        .flex()
        .flex_col()
        .gap(px(2.0))
        .size_full()
        .overflow_y_scroll();
    for (index, (model, name, watches_video)) in choices.enumerate() {
        let active = model.as_deref() == picked;
        // The level stays when the new model takes it too.
        let levels = levels_for(state, shown.kind, model.as_deref());
        let effort = (shown.effort)
            .filter(|level| levels.iter().any(|l| l == level))
            .map(str::to_string);
        let event = shown.pick(model, effort);
        let on_pick = on_event.clone();
        let item = div()
            .id(ElementId::Name(format!("agent-model-{index}").into()))
            .debug_selector(|| format!("{}-model-{index}", shown.kind))
            .control(gpui::Role::RadioButton, name.clone(), theme)
            .aria_selected(active)
            .relative()
            .flex_shrink_0()
            .h(px(30.0))
            .px(px(9.0))
            .rounded(px(10.0))
            .text_size(px(Geometry::TEXT_CONTROL_COMPACT))
            .font_weight(FontWeight::MEDIUM)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .cursor_pointer()
            .focus_visible(move |s| s.bg(ring))
            .child(control_wash(10.0, false, theme))
            .on_click(move |_, window, cx| on_pick(event.clone(), window, cx));
        column = column.child(
            picked_option(item, active, palette)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .child(option_words(active, 0.0, palette, move |_| {
                            vec![
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .child(name.clone())
                                    .into_any_element(),
                            ]
                        })),
                )
                .children(watches_video.then(|| div().flex_shrink_0().child("Video"))),
        );
    }
    column
}

/// The color of an effort level, `x` from the lowest level (0) to the highest (1): cool cyan,
/// then sapphire, violet and a hot pink at the top, so a harder think reads hotter.
fn effort_tone(x: f32, dark_surface: bool) -> Hsla {
    let x = x.clamp(0.0, 1.0);
    let hue = 195.0 + x * 140.0;
    let saturation = 0.6 + x * 0.25;
    let lightness = if dark_surface { 0.64 } else { 0.5 };
    gpui::hsla(hue / 360.0, saturation, lightness, 1.0)
}

/// The tone at slider position `p` (0 is Default, 1 the lowest level, `last` the highest):
/// Default stays the quiet ink, the levels run up the effort colors.
fn effort_tone_at(p: f32, last: f32, quiet: Hsla, dark_surface: bool) -> Hsla {
    if p <= 1.0 {
        return mix(quiet, effort_tone(0.0, dark_surface), p.max(0.0));
    }
    let span = (last - 1.0).max(1.0);
    effort_tone((p - 1.0) / span, dark_surface)
}

/// A soft glow of `tone`, `size` px across.
fn effort_glow(tone: Hsla, size: f32, alpha: f32) -> Vec<gpui::BoxShadow> {
    vec![gpui::BoxShadow {
        color: tone.opacity(alpha),
        offset: gpui::point(px(0.0), px(0.0)),
        blur_radius: px(size),
        spread_radius: px(0.0),
        inset: false,
    }]
}

/// The slider's track, fill, stops and knob, all placed from the eased knob position.
fn effort_track(
    kind: &'static str,
    picked: usize,
    stops: usize,
    palette: DockPalette,
) -> crate::motion::Tween {
    let last = (stops - 1) as f32;
    let cell = 1.0 / stops as f32;
    let dark = palette.dark_surface;
    let quiet = palette.ink_muted;
    let rail = palette.ink.opacity(0.18);
    let knob = if dark { hex(0xf6f8fc) } else { gpui::white() };
    tween(
        SharedString::from(format!("effort-knob-{}", kind)),
        picked as f32,
        move |p| {
            let energy = if last > 0.0 { p / last } else { 0.0 };
            let tone = effort_tone_at(p, last, quiet, dark);
            let start = effort_tone_at(p.min(1.0), last, quiet, dark);
            let lit = p.clamp(0.0, 1.0);
            let mut layer = div().absolute().top_0().left_0().size_full().child(
                div()
                    .absolute()
                    .top(px(12.0))
                    .left(gpui::relative(cell * 0.5))
                    .w(gpui::relative(1.0 - cell))
                    .h(px(4.0))
                    .rounded(px(2.0))
                    .bg(rail),
            );
            if p > 0.001 {
                layer = layer.child(
                    div()
                        .absolute()
                        .top(px(12.0))
                        .left(gpui::relative(cell * 0.5))
                        .w(gpui::relative(cell * p))
                        .h(px(4.0))
                        .rounded(px(2.0))
                        .bg(linear_gradient(
                            90.0,
                            linear_color_stop(start.opacity(0.55 + 0.45 * lit), 0.0),
                            linear_color_stop(tone, 1.0),
                        ))
                        .shadow(effort_glow(tone, 4.0 + 12.0 * energy, 0.25 + 0.5 * energy)),
                );
            }
            for index in 0..stops {
                let at = index as f32;
                let on = at <= p + 0.01;
                let dot = if on && index > 0 {
                    effort_tone_at(at, last, quiet, dark)
                } else {
                    rail
                };
                layer = layer.child(
                    div()
                        .absolute()
                        .top(px(12.0))
                        .left(gpui::relative(cell * (at + 0.5)))
                        .ml(px(-2.0))
                        .size(px(4.0))
                        .rounded_full()
                        .bg(dot),
                );
            }
            let size = 14.0 + 4.0 * energy;
            layer.child(
                div()
                    .absolute()
                    .top(px(14.0 - size * 0.5))
                    .left(gpui::relative(cell * (p + 0.5)))
                    .ml(px(-size * 0.5))
                    .size(px(size))
                    .rounded_full()
                    .bg(knob)
                    .border_2()
                    .border_color(tone)
                    .shadow(effort_glow(tone, 6.0 + 14.0 * energy, 0.3 + 0.5 * energy)),
            )
        },
    )
    .duration(MotionSpec::SELECT_SLIDE)
}

/// The effort slider under both columns: Default, then each level the picked model (or the
/// agent's own default model) takes. The knob glides between stops; the
/// filled track, its glow and the picked word take a hotter color the higher the level.
/// Click a stop or drag across them; the menu stays open so the slide shows.
fn effort_row<F>(
    state: &AppState,
    shown: Shown<'_>,
    width: f32,
    palette: DockPalette,
    theme: &CecilTheme,
    on_event: F,
) -> Option<Div>
where
    F: Fn(ModelSwitchEvent, &mut Window, &mut App) + Clone + 'static,
{
    let levels = levels_for(state, shown.kind, shown.model);
    if levels.is_empty() {
        return None;
    }
    let choices: Vec<Option<String>> = std::iter::once(None)
        .chain(levels.into_iter().map(Some))
        .collect();
    let stops = choices.len();
    let picked = (choices.iter())
        .position(|c| c.as_deref() == shown.effort)
        .unwrap_or(0);
    let words_fit = (width - EFFORT_LABEL_W) / stops as f32 >= EFFORT_STOP_W;
    let word =
        |level: &Option<String>| (level.as_deref()).map_or("Default".to_string(), effort_label);
    let picked_word = word(&choices[picked]);
    let last = (stops - 1) as f32;
    let dark = palette.dark_surface;
    let quiet = palette.ink_muted;

    let track = effort_track(shown.kind, picked, stops, palette);

    // One cell per stop over the track: its word, the click and the drag.
    let ring = theme.sapphire_ink.opacity(0.14);
    let mut cells = div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .flex_row();
    for (index, effort) in choices.into_iter().enumerate() {
        let active = index == picked;
        let label = word(&effort);
        let tone = effort_tone_at(index as f32, last, quiet, dark);
        let ink = palette.ink_mid;
        let event = shown.pick(shown.model.map(str::to_string), effort);
        let on_pick = on_event.clone();
        let select = move |window: &mut Window, cx: &mut App| on_pick(event.clone(), window, cx);
        let drag = select.clone();
        cells = cells.child(
            div()
                .id(ElementId::Name(SharedString::from(format!(
                    "agent-effort-{index}"
                ))))
                .control(gpui::Role::RadioButton, format!("Effort: {label}"), theme)
                .aria_selected(active)
                .flex_1()
                .h_full()
                .rounded(px(9.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_end()
                .pb(px(3.0))
                .cursor_pointer()
                .focus_visible(move |s| s.bg(ring))
                .on_click(move |_, window, cx| select(window, cx))
                .on_mouse_move(move |event, window, cx| {
                    if !active && event.pressed_button == Some(MouseButton::Left) {
                        drag(window, cx);
                    }
                })
                .children(words_fit.then(|| {
                    tween_on("effort-word", active, move |t| {
                        steady_words(
                            label,
                            picked_weight(t, (FontWeight::MEDIUM, FontWeight::SEMIBOLD)),
                            FontWeight::SEMIBOLD,
                        )
                        .text_size(px(11.0))
                        .text_color(mix(ink, tone, t))
                    })
                })),
        );
    }

    Some(
        div()
            .size_full()
            .flex()
            .flex_row()
            .items_start()
            .pt(px(8.0))
            .child(
                // Level with the track, and the picked word level with the words under it.
                div()
                    .w(px(EFFORT_LABEL_W))
                    .flex_shrink_0()
                    .h(px(46.0))
                    .pt(px(6.0))
                    .pb(px(3.0))
                    .pl(px(9.0))
                    .flex()
                    .flex_col()
                    .justify_between()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.ink)
                    .whitespace_nowrap()
                    .child("Effort")
                    .children((!words_fit).then(|| {
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(effort_tone_at(picked as f32, last, palette.ink, dark))
                            .child(picked_word)
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .relative()
                    .h(px(46.0))
                    .child(track)
                    .child(cells),
            ),
    )
}

/// One of several layers filling its parent, picked by `key`; when the key changes the old
/// layer fades out over the new one fading in (`key_fade`), so a swap never pops.
fn cross_fade_layers(
    id: &'static str,
    key: &'static str,
    layers: Vec<(&'static str, Option<AnyElement>)>,
) -> crate::motion::KeyFade<&'static str> {
    key_fade(id, key, move |previous, key, t| {
        let mut stack = div().absolute().inset_0();
        let mut layers = layers;
        for (kind, opacity) in [(previous, 1.0 - t), (Some(key), t)] {
            let Some(kind) = kind else { continue };
            if opacity <= 0.001 {
                continue;
            }
            let Some(layer) = layers
                .iter_mut()
                .find(|(k, _)| *k == kind)
                .and_then(|(_, l)| l.take())
            else {
                continue;
            };
            stack = stack.child(
                div()
                    .id(SharedString::from(format!("{id}-{kind}")))
                    .absolute()
                    .inset_0()
                    .opacity(opacity)
                    .child(layer),
            );
        }
        stack
    })
    .duration(AGENT_FADE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effort_slider_keeps_default_quiet_and_heats_up_with_each_level() {
        let quiet = hex(0x888888);
        assert_eq!(effort_tone_at(0.0, 5.0, quiet, true), quiet);
        // Low, Medium, High, XHigh, Max: each hotter (further round the hue wheel).
        let hues: Vec<f32> = (1..=5)
            .map(|p| effort_tone_at(p as f32, 5.0, quiet, true).h)
            .collect();
        assert!(hues.windows(2).all(|w| w[1] > w[0]), "{hues:?}");
        // One level only: picked, it leaves the quiet ink for the first effort color.
        assert_eq!(
            effort_tone_at(1.0, 1.0, quiet, true),
            effort_tone(0.0, true)
        );
    }
}
