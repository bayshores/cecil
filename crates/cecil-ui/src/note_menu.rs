//! The list behind the "+" of the note box: what a person needs now and then for a note. Files and
//! tools to add, the moment the note is about, the side chat, the agent, and "Show me first".

use gpui::{
    Anchor, App, FontWeight, Role, SharedString, Window, anchored, deferred, div, point,
    prelude::*, px,
};

use crate::drawer::DrawerEvent;
use crate::model_switch::{ModelSwitchEvent, active_provider_key, provider_label};
use crate::motion::{MotionSpec, lerp, place_on_screen, presence_keep, remember_place};
use crate::overlays::{overlay_glass_sheet, picked_fill, sheet_fill};
use crate::reach::Reach;
use crate::show_first::switch_first;
use crate::state::AppState;
use crate::theme::CecilTheme;
use crate::ui_rules::{ControlRole, claim_control};

const MENU_W: f32 = 252.0;
const ROW_H: f32 = 39.0;
const PAD: f32 = 6.0;
/// Between the list and the note box.
pub(crate) const OVER_BOX: f32 = 8.0;
const PLUS_PLACE: &str = "note-plus";

/// One line of the list: what it does, how it stands now, and what a click asks for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MenuRow {
    pub id: &'static str,
    pub label: &'static str,
    pub value: Option<SharedString>,
    pub spoken: SharedString,
    pub event: DrawerEvent,
}

/// What the list has now. `moment` is the time or stretch a note can be about.
pub(crate) fn menu_rows(state: &AppState, moment: &str) -> Vec<MenuRow> {
    let row = |id, label: &'static str, event| MenuRow {
        id,
        label,
        value: None,
        spoken: label.into(),
        event,
    };
    let asks = state.asks_quick();
    let films = state.films_on_stage();
    let mut rows = vec![
        row("note-add-file", "Add a file", DrawerEvent::AddFile),
        row("chat-add-tool", "Add a tool", DrawerEvent::ToggleTools),
    ];
    if !films && !asks {
        rows.push(MenuRow {
            value: Some(moment.to_string().into()),
            spoken: format!("Make the note about {moment}").into(),
            ..row(
                "chat-comment-frame",
                "This moment",
                DrawerEvent::ToggleCommentOnFrame,
            )
        });
    }
    // While it is open its own panel has the way out of it.
    if !state.side_view.open && !state.chat_messages.is_empty() && !asks && !films {
        rows.push(row(
            "open-side-chat",
            "Side chat",
            DrawerEvent::OpenSideChat,
        ));
    }
    let key = active_provider_key(state);
    let team = crate::swarm_sheet::active_swarm_count(state) > 0;
    let agent = if team {
        crate::swarm_sheet::swarm_pill_summary(state)
    } else {
        provider_label(key).to_string()
    };
    let full = if team {
        agent.clone()
    } else {
        format!("Agent: {}", crate::agent_picker::agent_label(state, key))
    };
    rows.push(MenuRow {
        value: Some(agent.into()),
        spoken: full.into(),
        ..row(
            "chat-model-pill",
            "Agent",
            DrawerEvent::ModelSwitch(ModelSwitchEvent::TogglePopover),
        )
    });
    if !state.asks_in_panel() && state.offers_show_first() {
        let (value, spoken, event) = switch_first(state.three_stops);
        rows.push(MenuRow {
            value: Some(value.into()),
            spoken: format!("Show me first: {value}. {spoken}").into(),
            ..row("chat-three-stops", "Show me first", event)
        });
    }
    rows
}

/// The "+" at the left of the note box.
pub(crate) fn render_plus<F>(open: bool, theme: &CecilTheme, on_event: F) -> impl IntoElement
where
    F: Fn(DrawerEvent, &mut Window, &mut App) + 'static,
{
    div()
        .relative()
        .flex_shrink_0()
        .child(remember_place(PLUS_PLACE))
        .child(
            crate::cinema::button("note-plus", "+", theme)
                .size(crate::cinema::ButtonSize::Small)
                .width(36.0)
                .spoken("More options")
                .lit(if open { 0.9 } else { 0.0 })
                .on_click(move |_, window, cx| on_event(DrawerEvent::ToggleNoteMenu, window, cx)),
        )
}

/// The list, hung over its `relative` parent from the parent's left edge.
pub(crate) fn render_note_menu<F>(
    state: &AppState,
    moment: &str,
    theme: &CecilTheme,
    on_event: F,
) -> impl IntoElement + use<F>
where
    F: Fn(DrawerEvent, &mut Window, &mut App) + Clone + 'static,
{
    let rows = state.note_menu_open.then(|| menu_rows(state, moment));
    if state.note_menu_open {
        claim_control(ControlRole::ModelSwitcher, "chat-model-pill");
        if state.offers_show_first() {
            claim_control(ControlRole::ThreeStops, "chat-three-stops");
        }
    }
    let (theme, lit) = (*theme, state.note_menu_lit);
    presence_keep("note-menu", rows, move |rows, t| {
        let on_close = on_event.clone();
        let sheet = overlay_glass_sheet(&theme, 14.0, 0.0)
            // It lies on the conversation: none of its words may show through.
            .bg(sheet_fill(&theme).alpha(1.0))
            .id("note-menu-sheet")
            .role(Role::Menu)
            .aria_label("More options")
            .w(px(MENU_W))
            .p(px(PAD))
            .opacity(t)
            .occlude()
            .on_mouse_down_out(move |press, window, cx| {
                // The "+" closes it with its own click.
                let on_plus = place_on_screen(PLUS_PLACE)
                    .is_some_and(|place| place.contains(&press.position));
                if !on_plus {
                    on_close(DrawerEvent::CloseNoteMenu, window, cx);
                }
            })
            .children(
                rows.into_iter()
                    .enumerate()
                    .map(|(at, row)| render_row(row, lit == Some(at), &theme, on_event.clone())),
            );
        let rise = lerp(MotionSpec::ITEM_RISE_PX, 0.0, t);
        div().absolute().top_0().left_0().child(
            deferred(
                anchored()
                    .anchor(Anchor::BottomLeft)
                    .offset(point(px(0.0), px(rise - OVER_BOX)))
                    .snap_to_window_with_margin(px(8.0))
                    .child(sheet),
            )
            .with_priority(1),
        )
    })
}

fn render_row<F>(row: MenuRow, lit: bool, theme: &CecilTheme, on_event: F) -> impl IntoElement
where
    F: Fn(DrawerEvent, &mut Window, &mut App) + 'static,
{
    let event = row.event;
    div()
        .id(row.id)
        .debug_selector(|| row.id.into())
        .control(Role::MenuItem, row.spoken, theme)
        .relative()
        .w_full()
        .h(px(ROW_H))
        .px(px(12.0))
        .rounded(px(9.0))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .cursor_pointer()
        .bg(picked_fill(theme, if lit { 1.0 } else { 0.0 }))
        .text_size(px(15.0))
        .text_color(crate::cinema::ink(theme))
        .on_click(move |_, window, cx| on_event(event.clone(), window, cx))
        .child(crate::components::control_wash(9.0, false, theme))
        .child(
            div()
                .flex_shrink_0()
                .font_weight(FontWeight::SEMIBOLD)
                .child(row.label),
        )
        .children(
            row.value
                .map(|value| div().min_w(px(0.0)).truncate().child(value)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_has_what_fits_the_moment() {
        let ids = |state: &AppState| -> Vec<&'static str> {
            menu_rows(state, "0:23").iter().map(|row| row.id).collect()
        };
        let mut state = crate::fixtures::fixture("note-menu").expect("the fixture");
        for id in [
            "note-add-file",
            "chat-add-tool",
            "chat-comment-frame",
            "open-side-chat",
            "chat-model-pill",
        ] {
            assert!(ids(&state).contains(&id), "{id}");
        }
        state.stops_left = true;
        assert_eq!(ids(&state).last(), Some(&"chat-three-stops"));
        // An open side chat has its own way out.
        state.side_view.open = true;
        assert!(!ids(&state).contains(&"open-side-chat"));
    }
}
