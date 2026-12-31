//! The last row of the agent picker: who watches and listens for an agent that cannot.

use cecil_agent::listener::{NOBODY, watchers};
use gpui::{App, Div, FontWeight, SharedString, Window, div, prelude::*, px, relative};

use crate::components::control_wash;
use crate::model_switch::{
    ModelSwitchEvent, model_watches_video, normalize_provider_key, provider_installed,
};
use crate::new_video::{DockPalette, option_words, picked_option};
use crate::reach::Reach;
use crate::state::AppState;
use crate::theme::{CecilTheme, Geometry};

/// The same for every agent, so a pick never moves the picker.
pub(crate) const WATCHER_H: f32 = 78.0;

/// The name people know the agent's model by.
fn who(kind: &str) -> &'static str {
    match normalize_provider_key(kind) {
        "codex" => "Codex",
        "agy" => "Gemini",
        _ => "Claude",
    }
}

/// The agents that have models which can watch, and are on this Mac or listed theirs once.
const APPS: [&str; 2] = ["agy", "codex"];

/// Who can watch for the others: ids and names, "Nobody" first. Empty while nobody can.
fn choices(state: &AppState) -> Vec<(String, String)> {
    let found = watchers(|app| {
        let list = state.agent_model_lists.get(app.as_str());
        (list.into_iter().flat_map(|list| &list.models))
            .map(|m| (&*m.id, &*m.name, m.watches_video))
    });
    if found.is_empty() {
        return Vec::new();
    }
    let nobody = (NOBODY.to_string(), "Nobody".to_string());
    let models = found.into_iter().map(|one| (one.id, one.name));
    std::iter::once(nobody).chain(models).collect()
}

/// What the row says for the agent `kind` with `model`.
#[derive(Debug, PartialEq, Eq)]
enum Row {
    ByItself,
    Pick {
        choices: Vec<(String, String)>,
        /// `None` when the picked one is not here anymore.
        picked: Option<usize>,
    },
    /// None of the apps with such a model is on this Mac and says which models it has.
    SetUp,
    /// They are, without one that watches.
    None,
}

fn row_for(state: &AppState, kind: &str, model: Option<&str>) -> Row {
    if model_watches_video(state, kind, model) {
        return Row::ByItself;
    }
    let choices = choices(state);
    if !choices.is_empty() {
        let saved = |(id, _): &(String, String)| *id == state.settings.listener;
        // Until the person picks, the first model watches.
        let picked = match state.settings.listener.is_empty() {
            true => Some(1),
            false => choices.iter().position(saved),
        };
        return Row::Pick { choices, picked };
    }
    let known =
        |app: &str| state.agent_model_lists.contains_key(app) && provider_installed(state, app);
    match APPS.into_iter().all(known) {
        true => Row::None,
        false => Row::SetUp,
    }
}

/// The row for the picked agent.
pub(crate) fn watcher_row<F>(
    state: &AppState,
    kind: &'static str,
    model: Option<&str>,
    palette: DockPalette,
    theme: &CecilTheme,
    on_event: F,
) -> Div
where
    F: Fn(ModelSwitchEvent, &mut Window, &mut App) + Clone + 'static,
{
    let name = who(kind);
    let line = |words: String, weight| {
        div()
            .px(px(12.0))
            .h(px(20.0))
            .text_size(px(Geometry::TEXT_CONTROL_COMPACT))
            .line_height(px(20.0))
            .font_weight(weight)
            .text_color(palette.ink)
            .truncate()
            .child(words)
    };
    let title = |words: String| line(words, FontWeight::SEMIBOLD);
    let row = row_for(state, kind, model);
    let body = div().size_full().pt(px(8.0)).flex().flex_col().gap(px(6.0));
    match row {
        Row::ByItself => body
            .child(title(format!("{name} can watch the video itself")))
            .child(line(
                "You don't need a second agent for that.".to_string(),
                FontWeight::MEDIUM,
            )),
        Row::Pick { choices, picked } => {
            let asks = format!("{name} can't watch video. Who should?");
            let ring = theme.sapphire_ink.opacity(0.14);
            let mut row = div()
                .id("agent-watchers")
                .role(gpui::Role::RadioGroup)
                .aria_label("Who watches the video")
                .px(px(5.0))
                .flex()
                .flex_row()
                .gap(px(2.0));
            // A long name gets more of the row, so each has the same space at its sides.
            let room = |name: &str| name.len() as f32 + 2.5;
            let all: f32 = choices.iter().map(|(_, name)| room(name)).sum();
            for (at, (id, label)) in choices.into_iter().enumerate() {
                let active = Some(at) == picked;
                let on_pick = on_event.clone();
                let named = label.clone();
                let share = room(&label) / all;
                let selector = format!("watcher-{id}");
                let item = div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .control(gpui::Role::RadioButton, label, theme)
                    .aria_selected(active)
                    .relative()
                    .w(relative(share))
                    .h(px(34.0))
                    .rounded(px(10.0))
                    .text_size(px(Geometry::TEXT_CONTROL_COMPACT))
                    .font_weight(FontWeight::MEDIUM)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .focus_visible(move |s| s.bg(ring))
                    .child(control_wash(10.0, false, theme))
                    .on_click(move |_, window, cx| {
                        on_pick(ModelSwitchEvent::PickWatcher(id.clone()), window, cx);
                    });
                row = row.child(picked_option(item, active, palette).child(option_words(
                    active,
                    0.0,
                    palette,
                    move |_| vec![named.clone().into_any_element()],
                )));
            }
            body.child(title(asks)).child(row)
        }
        Row::SetUp => body
            .child(title(match name {
                "Codex" => "Codex can't watch video, but Gemini can.".to_string(),
                _ => format!("{name} can't watch video, but Gemini and Codex can."),
            }))
            .child(
                div().px(px(8.0)).child(
                    crate::cinema::button("watcher-set-up", "Set up another agent", theme)
                        .size(crate::cinema::ButtonSize::Small)
                        .on_click(move |_, window, cx| {
                            on_event(ModelSwitchEvent::OpenAgentSettings, window, cx);
                        }),
                ),
            ),
        Row::None => body.child(title(format!("{name} can't watch video"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{AgentModelChoice, AgentModelList};

    #[test]
    fn the_row_offers_a_watcher_only_to_an_agent_that_cannot_watch() {
        let mut state = AppState::demo_populated();
        state.agent_model_lists.clear();
        let list = |models: &[(&str, bool)]| AgentModelList {
            models: (models.iter())
                .map(|(id, watches_video)| AgentModelChoice {
                    id: id.to_string(),
                    name: id.to_string(),
                    efforts: Vec::new(),
                    watches_video: *watches_video,
                })
                .collect(),
            default_efforts: Vec::new(),
        };
        let lists = &mut state.agent_model_lists;
        lists.insert("claude-code".into(), list(&[("opus", false)]));
        lists.insert("agy".into(), list(&[("neon", true), ("helium", true)]));
        let picked = |state: &AppState| match row_for(state, "claude-code", None) {
            Row::Pick { choices, picked } => choices[picked.expect("a pick")].0.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(picked(&state), "helium", "the fast one, unless picked");
        state.settings.listener = NOBODY.into();
        assert_eq!(picked(&state), NOBODY);
        assert_eq!(row_for(&state, "agy", Some("neon")), Row::ByItself);
        // Codex is one more to pick, by its own name, and needs nobody when it leads.
        (state.agent_model_lists).insert("codex".into(), list(&[("astra", true), ("sol", false)]));
        let names: Vec<String> = choices(&state).into_iter().map(|(_, name)| name).collect();
        assert_eq!(names, ["Nobody", "helium", "neon", "Codex"]);
        state.settings.listener = "astra".into();
        assert_eq!(picked(&state), "astra");
        assert_eq!(row_for(&state, "codex", Some("astra")), Row::ByItself);
        state.agent_model_lists.remove("codex");
        (state.agent_model_lists).insert("agy".into(), list(&[("other", false)]));
        let row = row_for(&state, "claude-code", None);
        assert!(matches!(row, Row::None | Row::SetUp), "{row:?}");
        state.agent_model_lists.remove("agy");
        assert_eq!(row_for(&state, "claude-code", None), Row::SetUp);
    }
}
