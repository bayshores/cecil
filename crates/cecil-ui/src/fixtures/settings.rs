//! The Settings page and each of its panels.

use cecil_agent::connections::{AgentLink, CommandLink, Connections};
use cecil_agent::mods::ModState;
use cecil_agent::setup::SingleClient;
use cecil_agent::types::ServiceConfig;

use super::{home, usage};
use crate::state::{AppScreen, AppState, SettingsSection};

/// The page for `settings`, or with the panel `settings-<panel>` open.
pub(super) fn page(name: &str) -> AppState {
    settings(match name {
        "settings-video" => SettingsSection::Video,
        "settings-mods" => SettingsSection::Mods,
        "settings-news" => SettingsSection::Updates,
        "settings-storage" => SettingsSection::Storage,
        "settings-stops" => SettingsSection::AskFirst,
        "settings-alerts" => SettingsSection::Alerts,
        _ => SettingsSection::General,
    })
}

pub(super) fn settings(section: SettingsSection) -> AppState {
    let mut s = home();
    s.app_version = "0.2".into();
    s.screen = AppScreen::Settings(section);
    s.usage.week = usage::all_videos_report();
    s.connections = Some(Connections {
        agents: vec![
            (SingleClient::Claude, AgentLink::UpToDate),
            (SingleClient::Codex, AgentLink::UpToDate),
            (SingleClient::Agy, AgentLink::NotInstalled),
        ],
        command: CommandLink::UpToDate("/usr/local/bin/cecil".into()),
    });
    let here = [
        ModState::Out,
        ModState::Installed,
        ModState::Installed,
        ModState::Installing(43),
        ModState::Failed("GitHub did not answer. Check the internet connection.".into()),
    ];
    let nothing = std::env::temp_dir().join("cecil-without-mods");
    s.mods = cecil_agent::mods::list(&ServiceConfig::new(nothing));
    for (one, state) in s.mods.iter_mut().zip(here) {
        one.state = state;
    }
    s.settings.render_cache_used_bytes = 18_000_000_000;
    s.settings.preview_cache_used_bytes = 6_000_000_000;
    s.settings.frame_cache_used_bytes = 300_000_000;
    s.settings.kept_videos_bytes = 2_100_000_000;
    s.settings.render_cache_mb = 30_000;
    s.settings.preview_cache_mb = 10_000;
    s.settings.storage_used_label = "24.0 GB".into();
    s.settings.update_status = cecil_platform::UpdateStatus::UpToDate;
    s
}
