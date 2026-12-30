//! The Alerts panel of Settings: each alert as it looks on the Mac, with its switch under it, then
//! what macOS allows.

use cecil_store::usage::UsageApp;
use gpui::{AnyElement, App, Corners, Div, FontWeight, Window, div, prelude::*, px};

use crate::cinema::{marker_fill, rest_glow};
use crate::mod_pictures::{Shot, cover, grounds};
use crate::reach::says;
use crate::settings::SettingsEvent;
use crate::settings_panels::{button, rows, setting_row, switch, word};
use crate::state::{AppState, NotifyState};
use crate::theme::CecilTheme;

/// Under this width the two alerts stand under each other.
const SIDE_BY_SIDE: f32 = 720.0;
const RADIUS: f32 = 18.0;

/// An alert the person can switch off.
struct Alert {
    id: &'static str,
    title: &'static str,
    when: &'static str,
    on: bool,
    event: SettingsEvent,
    /// What it could say, about which video, and who says it.
    says: (&'static str, &'static str, UsageApp),
    ground: Option<&'static Shot>,
}

pub(crate) fn alerts_panel<F>(state: &AppState, w: f32, theme: &CecilTheme, on_event: &F) -> Div
where
    F: Fn(SettingsEvent, &mut Window, &mut App) + Clone + 'static,
{
    let s = &state.settings;
    let [hills, forest] = grounds();
    let alerts = [
        Alert {
            id: "notify-needs-you",
            title: "When cecil needs you",
            when: "Also when a video is saved or fails.",
            on: s.notify_needs_you,
            event: SettingsEvent::ToggleNotifyNeedsYou,
            says: (
                "Which opening do you like?",
                "Dusk crossing",
                UsageApp::ClaudeCode,
            ),
            ground: hills,
        },
        Alert {
            id: "notify-quiet",
            title: "When an agent is done",
            when: "Each time it stops working.",
            on: s.notify_quiet,
            event: SettingsEvent::ToggleNotifyQuiet,
            says: ("I'm done. Have a look!", "Night side", UsageApp::Codex),
            ground: forest,
        },
    ];
    let side = w >= SIDE_BY_SIDE;
    let cards = alerts.map(|alert| {
        let card = alert_card(alert, theme, on_event);
        match side {
            true => card.flex_1().min_w(px(0.0)),
            false => card.w_full(),
        }
    });
    let mut list = rows()
        .child(
            div()
                .w_full()
                .flex()
                .when(!side, |el| el.flex_col())
                .gap(px(12.0))
                .children(cards),
        )
        .child(setting_row(
            "Alerts from cecil",
            Some("You only get these while in another app.".into()),
            permission(s.notify_permission, theme, on_event),
        ))
        .child(setting_row(
            "Trackpad taps",
            Some("A small tap under your finger when you pick or drop something.".into()),
            switch(
                "trackpad-taps",
                "Trackpad taps",
                s.trackpad_taps,
                SettingsEvent::ToggleTaps,
                theme,
                on_event,
            ),
        ));
    if cfg!(target_os = "macos") {
        let total = state.permissions.core_total_count();
        let allowed = state.permissions.core_allowed_count();
        let ready = state.permissions.all_core_ready();
        let (summary, label) = match (total, ready) {
            (0, _) => (
                "Screen, keyboard, microphone and folders.".to_string(),
                "Manage",
            ),
            (_, true) => ("cecil has all it needs.".to_string(), "Manage"),
            _ => (format!("{allowed} of {total} are on."), "Set up"),
        };
        list = list.child(setting_row(
            "Mac permissions",
            Some(summary.into()),
            button(
                "alerts-open-permissions",
                label,
                SettingsEvent::OpenPermissions,
                theme,
                on_event,
            ),
        ));
    }
    list
}

/// What macOS says about alerts, and the button that changes it.
fn permission<F>(state: NotifyState, theme: &CecilTheme, on_event: &F) -> AnyElement
where
    F: Fn(SettingsEvent, &mut Window, &mut App) + Clone + 'static,
{
    let ask = |label: &'static str, event| {
        button("notify-allow", label, event, theme, on_event).into_any_element()
    };
    match state {
        NotifyState::Allowed => word("Allowed").into_any_element(),
        NotifyState::Unavailable => word("Installed app only").into_any_element(),
        NotifyState::Ask => ask("Allow", SettingsEvent::RequestNotifyPermission),
        NotifyState::Denied => ask(
            "Open System Settings",
            SettingsEvent::OpenExternalInstall(
                "x-apple.systempreferences:com.apple.Notifications-Settings.extension".to_string(),
            ),
        ),
    }
}

fn alert_card<F>(alert: Alert, theme: &CecilTheme, on_event: &F) -> Div
where
    F: Fn(SettingsEvent, &mut Window, &mut App) + Clone + 'static,
{
    let (words, video, who) = alert.says;
    let top = Corners {
        top_left: px(RADIUS),
        top_right: px(RADIUS),
        ..Corners::default()
    };
    let bubble = div()
        .absolute()
        .top(px(22.0))
        .right(px(20.0))
        .left(px(56.0))
        .max_w(px(380.0))
        .h(px(82.0))
        .px(px(18.0))
        .flex()
        .items_center()
        .gap(px(14.0))
        .rounded(px(18.0))
        .bg(crate::overlays::sheet_fill(theme))
        .child(crate::mascots::still(who, theme).flex_shrink_0())
        .child(
            div()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(px(19.0))
                        .font_weight(FontWeight::BOLD)
                        .whitespace_nowrap()
                        .child(words),
                )
                .child(div().text_size(px(17.0)).child(video)),
        );
    let shown = if alert.on { 1.0 } else { 0.3 };
    let picture = crate::motion::tween(format!("{}-lit", alert.id), shown, move |t| {
        div()
            .relative()
            .h(px(176.0))
            .w_full()
            .opacity(t)
            .children(alert.ground.map(|ground| cover(ground, top)))
            .child(bubble)
    });
    let fill = match alert.on {
        true => marker_fill(rest_glow(theme), theme),
        false => theme.boxes.shade,
    };
    div()
        .flex()
        .flex_col()
        .rounded(px(RADIUS))
        .bg(fill)
        .child(picture)
        .child(
            div()
                .p(px(20.0))
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(24.0))
                                .font_weight(FontWeight::BOLD)
                                .child(says(alert.title)),
                        )
                        .child(div().text_size(px(17.0)).child(says(alert.when))),
                )
                .child(
                    switch(
                        alert.id,
                        alert.title,
                        alert.on,
                        alert.event,
                        theme,
                        on_event,
                    )
                    .w(px(116.0)),
                ),
        )
}
