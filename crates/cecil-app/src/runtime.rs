//! Background runtime host for the native macOS GPUI desktop app.
//!
//! Opens `AgentService`, hosts the local loopback `cecil-server` (writing `runtime.json`
//! so `cecil` CLI / MCP agents automatically discover the running desktop session), starts
//! the live `LiveDesktopBridge`, and projects real persisted workspace state into
//! `cecil_ui::AppState` with zero fake seeded projects.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use cecil_agent::{AgentService, ServiceConfig};
use cecil_platform::DisplayAccessibilityState;
use cecil_schema::Document;
use cecil_server::{RunningServer, ServerConfig, ServerOptions};
use cecil_ui::live_bridge::{LiveDesktopBridge, build_clean_empty_state, build_workspace_snapshot};
use cecil_ui::{AppState, StageMode, ThemeMode, ThemePreference};

/// Live desktop session holding the in-process `AgentService`, background HTTP/SSE server,
/// live UI bridge, and dedicated Tokio runtime thread.
pub struct DesktopRuntime {
    pub service: Arc<AgentService>,
    pub live_bridge: LiveDesktopBridge,
    _server: Option<RunningServer>,
    _tokio_rt: tokio::runtime::Runtime,
}

impl DesktopRuntime {
    /// Opens `AgentService` for `data_dir`, binds the local loopback HTTP/SSE server,
    /// and starts the live GPUI-to-`AgentService` bridge.
    pub fn start(data_dir: PathBuf) -> Result<Self, String> {
        Self::start_with_config(ServiceConfig::new(data_dir))
    }

    /// Opens `AgentService` using an explicit `ServiceConfig` (useful for offline tests).
    pub fn start_with_config(config: ServiceConfig) -> Result<Self, String> {
        Self::start_inner(config, true)
    }

    /// Opens the workspace for an offscreen check (`--snapshot --drive --data-dir`): no local
    /// server, so the address file of a cecil that is already open stays untouched.
    pub fn start_offscreen(data_dir: PathBuf) -> Result<Self, String> {
        Self::start_inner(ServiceConfig::new(data_dir), false)
    }

    fn start_inner(config: ServiceConfig, serve: bool) -> Result<Self, String> {
        let service = Arc::new(
            AgentService::open(config)
                .map_err(|err| format!("open cecil workspace failed: {err}"))?,
        );

        if serve {
            service.chat().own_runs();
            service.side_chats().own_runs();
        }

        let tokio_rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_stack_size(cecil_agent::WORKER_STACK)
            .enable_all()
            .build()
            .map_err(|err| format!("create desktop tokio runtime failed: {err}"))?;

        let server_cfg = ServerConfig {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            token: None,
            cors_origin: None,
        };
        let server_opts = ServerOptions {
            write_runtime_json: true,
            ..ServerOptions::default()
        };

        let server = if !serve {
            None
        } else {
            match tokio_rt.block_on(cecil_server::spawn_server(
                Arc::clone(&service),
                server_cfg,
                server_opts,
            )) {
                Ok(running) => Some(running),
                Err(err) => {
                    eprintln!("cecil-app: local loopback server warning: {err}");
                    None
                }
            }
        };

        if serve {
            let service = Arc::clone(&service);
            tokio_rt.spawn(async move { service.forget_filmed_pages().await });
        }

        let live_bridge = LiveDesktopBridge::start(Arc::clone(&service), tokio_rt.handle().clone());

        Ok(Self {
            service,
            live_bridge,
            _server: server,
            _tokio_rt: tokio_rt,
        })
    }

    /// Loads the real persisted workspace state, saved appearance preferences, and optional
    /// active `Document` into a clean `AppState` (never seeding fake demo projects).
    pub fn build_initial_state(
        &self,
        a11y: DisplayAccessibilityState,
        theme_override: Option<ThemeMode>,
    ) -> (AppState, Option<Document>) {
        let storage_path = self.service.config().data_dir.display().to_string();
        let mut state = build_clean_empty_state(&a11y, theme_override, storage_path);

        let (snapshot, active_doc) = self
            ._tokio_rt
            .block_on(build_workspace_snapshot(&self.service));
        snapshot.apply_to(&mut state);
        // cecil opens on Home. The last video is loaded, and one click away.
        state.stage_mode = StageMode::NewVideo;
        state.drawer_open = false;
        state.timeline_open = false;

        // What's new shows once a day of changes is newer than the one the person closed. A
        // first launch with no videos marks today's as seen, so only later days show.
        let data_dir = &self.service.config().data_dir;
        state.panel_sizes = cecil_ui::read_panel_sizes(data_dir);
        state.seen_versions = cecil_ui::read_seen_versions(data_dir);
        let perm_prefs = cecil_ui::read_permissions_prefs(data_dir);
        state.permissions_prompt_dismissed = perm_prefs.dismissed;
        state.permissions_folders_checked = perm_prefs
            .checked_folders
            .iter()
            .filter_map(|id| cecil_platform::FolderKind::from_id(id))
            .collect();
        state.permissions_can_relaunch = cecil_platform::running_app_bundle().is_some();
        if cfg!(target_os = "macos") && !cecil_platform::is_outside_blocked() {
            state.permissions =
                cecil_platform::check_permissions(&state.permissions_folders_checked);
            state.settings.screen_rec_ok = state.permissions.screen_recording.is_ready();
        }
        let seen = cecil_ui::read_whats_new_seen(data_dir);
        state.whats_new_card =
            cecil_ui::whats_new::card_due(seen.as_deref(), !state.projects.is_empty());
        if seen.is_none()
            && !state.whats_new_card
            && let Some(day) = cecil_ui::whats_new::newest()
        {
            let _ = cecil_ui::save_whats_new_seen(data_dir, &day.id);
        }

        // Explicit CLI `--theme` override takes precedence over persisted preference.
        if let Some(explicit_theme) = theme_override {
            state.settings.theme_mode = explicit_theme;
            state.settings.theme_preference = match explicit_theme {
                ThemeMode::Dark => ThemePreference::Dark,
                ThemeMode::Light => ThemePreference::Light,
            };
        }

        (state, active_doc)
    }

    /// The video that was on screen when an update or a restart ended cecil. `None` after the
    /// person quit it, and after a crash, as the video may be what it crashed on.
    pub fn place_to_open(&self, state: &AppState) -> Option<String> {
        let there = |id: &String| state.projects.iter().any(|p| p.id == *id && !p.trashed);
        (cecil_ui::read_place(&self.service.config().data_dir))
            .filter(|_| state.crash_log.is_none())
            .filter(there)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cecil_ui::DockLayout;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_workspace_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "cecil-runtime-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp workspace dir");
        dir
    }

    fn start_test_runtime(dir: &PathBuf) -> DesktopRuntime {
        let mut cfg = ServiceConfig::new(dir);
        cfg.no_outside = true;
        DesktopRuntime::start_with_config(cfg).expect("start test runtime")
    }

    #[test]
    fn empty_workspace_starts_clean_in_new_video_mode_with_zero_fake_projects() {
        let dir = temp_workspace_dir("empty");
        let rt = start_test_runtime(&dir);
        let a11y = DisplayAccessibilityState {
            reduce_motion: true,
            reduce_transparency: false,
            is_dark_appearance: true,
            ..DisplayAccessibilityState::default()
        };

        let (state, active_doc) = rt.build_initial_state(a11y, None);
        assert!(active_doc.is_none());
        assert_eq!(state.stage_mode, StageMode::NewVideo);
        assert!(state.projects.is_empty());
        assert!(state.chat_messages.is_empty());
        assert!(state.layers.is_empty());
        assert!(state.renders.is_empty());
        assert!(state.settings.reduce_motion);
        assert_eq!(state.settings.stage_theme_id, "rain-glass");
        assert_eq!(state.settings.dock_layout, DockLayout::TahoeGlass);
        // A first launch with no videos skips What's new and keeps its day as seen.
        assert!(!state.whats_new_card);
        assert_eq!(
            cecil_ui::read_whats_new_seen(&dir).as_deref(),
            cecil_ui::whats_new::newest().map(|day| day.id.as_str())
        );

        drop(rt);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_loads_persisted_appearance_and_real_project_document() {
        let dir = temp_workspace_dir("persisted");
        {
            let rt = start_test_runtime(&dir);
            let mut wake = rt.live_bridge.subscribe_wake();
            rt.live_bridge.send(cecil_ui::UiCommand::CreateProject {
                prompt: "Studio intro reel".to_string(),
                aspect_label: "16:9 1080p".to_string(),
                fps: 30,
                starter: None,
                attachments: Vec::new(),
            });
            rt.live_bridge.send(cecil_ui::UiCommand::SaveAppearance {
                theme_mode: ThemeMode::Light,
                stage_theme_id: "still-water".to_string(),
                dock_layout: DockLayout::WhisperRail,
                scrim_pct: 40,
            });
            // Wait until both project and appearance settings are persisted.
            rt._tokio_rt.block_on(async {
                for _ in 0..30 {
                    for ev in rt.live_bridge.drain_events() {
                        if let cecil_ui::LiveEvent::WorkspaceSynced { state_patch, .. } = ev
                            && state_patch.stage_theme_id == "still-water"
                            && !state_patch.projects.is_empty()
                        {
                            return;
                        }
                    }
                    let _ =
                        tokio::time::timeout(std::time::Duration::from_millis(150), wake.recv())
                            .await;
                }
            });
        }

        // Reopen from disk as a fresh desktop launch and verify real persistence.
        let rt2 = start_test_runtime(&dir);
        let a11y = DisplayAccessibilityState {
            reduce_motion: false,
            reduce_transparency: false,
            is_dark_appearance: true,
            ..DisplayAccessibilityState::default()
        };
        let (state, active_doc) = rt2.build_initial_state(a11y, None);
        assert!(active_doc.is_some());
        // cecil opens on Home, with the last video loaded.
        assert_eq!(state.stage_mode, StageMode::NewVideo);
        assert!(!state.drawer_open);
        assert_eq!(state.projects.len(), 1);
        assert_eq!(state.project.title, "Studio intro reel");
        // The video that was on screen comes back, and one that is gone does not.
        assert_eq!(rt2.place_to_open(&state), None);
        for (kept, opens) in [(state.project.id.as_str(), true), ("gone", false)] {
            cecil_ui::save_place(&dir, Some(kept.to_string())).expect("save the place");
            let place = rt2.place_to_open(&state);
            assert_eq!(place.as_deref(), opens.then_some(kept));
        }
        assert_eq!(state.brief_summary, "Studio intro reel");
        assert_eq!(state.settings.stage_theme_id, "still-water");
        assert_eq!(state.settings.dock_layout, DockLayout::WhisperRail);
        assert_eq!(state.settings.scrim_pct, 40);
        assert_eq!(state.settings.theme_mode, ThemeMode::Light);

        // Explicit CLI `--theme dark` override must update both theme_mode and theme_preference.
        let (overridden, _) = rt2.build_initial_state(a11y, Some(ThemeMode::Dark));
        assert_eq!(overridden.settings.theme_mode, ThemeMode::Dark);
        assert_eq!(overridden.settings.theme_preference, ThemePreference::Dark);

        drop(rt2);
        let _ = fs::remove_dir_all(&dir);
    }
}
