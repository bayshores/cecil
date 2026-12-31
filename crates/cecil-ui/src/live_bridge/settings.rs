//! What the person sets, and where it is saved.

use super::*;

/// Saves the theme, the background and the panel layout.
pub(super) async fn save_appearance(
    ctx: &mut CommandCtx<'_>,
    theme_mode: ThemeMode,
    stage_theme_id: String,
    dock_layout: DockLayout,
    scrim_pct: u8,
) {
    let mut next = ctx.service.dashboard_state().settings();
    next.appearance.pinned_stage_id = stage_theme_id.clone();
    next.appearance.dock_layout = dock_layout_to_schema(dock_layout);
    next.appearance.scrim_opacity = u64::from(scrim_pct.min(70));
    ctx.state.active_stage_theme_id = Some(stage_theme_id.clone());

    let save_dashboard = ctx.service.dashboard_state().replace_settings(next).await;
    let pref = match theme_mode {
        ThemeMode::Dark => ThemePreference::Dark,
        ThemeMode::Light => ThemePreference::Light,
    };
    let save_theme = write_persisted_ui_prefs(
        &ctx.service.config().data_dir,
        theme_mode,
        pref,
        Some(&stage_theme_id),
        None,
    );

    match (save_dashboard, save_theme) {
        (Ok(_), Ok(())) => {
            ctx.sync().await;
            ctx.say("Saved appearance settings.".to_string());
        }
        (Err(err), _) => {
            ctx.fail(format!("Could not save settings: {err}"));
        }
        (_, Err(err)) => {
            ctx.fail(err);
        }
    }
}

/// Remembers which What's new card was closed.
pub(super) fn mark_whats_new_seen(ctx: &mut CommandCtx<'_>, id: String) {
    if let Err(err) = save_whats_new_seen(&ctx.service.config().data_dir, &id) {
        ctx.fail(err);
    }
}

/// Keeps the panel sizes the person dragged.
pub(super) fn keep_panel_sizes(ctx: &mut CommandCtx<'_>, sizes: crate::state::PanelSizes) {
    if let Err(err) = save_panel_sizes(&ctx.service.config().data_dir, &sizes) {
        ctx.fail(err);
    }
}

/// Keeps what the person did in the permissions card.
pub(super) fn keep_permissions_prefs(ctx: &mut CommandCtx<'_>, perms: PermissionsPrefs) {
    if let Err(err) = save_permissions_prefs(&ctx.service.config().data_dir, &perms) {
        ctx.fail(err);
    }
}

/// Sends the kept model lists, and asks the apps whose list is old beside the bridge.
pub(super) async fn refresh_agent_models(ctx: &mut CommandCtx<'_>) {
    let path = ModelCache::path_in(&ctx.service.config().data_dir);
    let mut cache = ModelCache::load(&path);
    ctx.tell(LiveEvent::AgentModels(model_lists(&cache)));
    if ctx.service.config().no_outside || cecil_platform::is_outside_blocked() {
        return;
    }
    let now = now_secs();
    // The login shell's wide PATH, so a Finder-opened app still finds the agent apps.
    let agent_env = ctx.service.ready_probe().effective_env().await;
    let stale: Vec<(ProviderKind, PathBuf, BinaryKey)> = ProviderKind::ALL
        .iter()
        .filter_map(|&kind| {
            let program = cecil_agent::ready::find_provider(kind, &agent_env)?;
            let key = BinaryKey::of(&program)?;
            cache
                .needs_refresh(kind, &key, now)
                .then_some((kind, program, key))
        })
        .collect();
    let asking = Arc::clone(&ctx.state.asking_models);
    if stale.is_empty() || asking.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    // An empty private folder, so no app picks up a project's own settings or hooks.
    let cwd = ctx
        .service
        .config()
        .data_dir
        .join("agent")
        .join("models-ask");
    // The same wide PATH the agent runs with, so node-based apps start from Finder too.
    let path_env: BTreeMap<String, String> = agent_env
        .get("PATH")
        .map(|p| BTreeMap::from([("PATH".to_string(), p.clone())]))
        .unwrap_or_default();
    let queue = Arc::clone(ctx.queue);
    let notify = ctx.notify.clone();
    ctx.rt.spawn(async move {
        // One app at a time, each at low priority (`ask_models`).
        for (kind, program, key) in stale {
            let models = match ask_models(kind, &program, &cwd, &path_env).await {
                Ok(models) => models,
                // A failed ask keeps the last list and is tried again the next day.
                Err(_) => cache.list(kind),
            };
            cache.put(kind, key, now_secs(), models);
        }
        let _ = cache.save(&path);
        asking.store(false, std::sync::atomic::Ordering::SeqCst);
        push_event(&queue, &notify, LiveEvent::AgentModels(model_lists(&cache)));
    });
}

/// Saves every setting the window shows.
pub(super) async fn save(ctx: &mut CommandCtx<'_>, settings: Box<SettingsState>, rev: u64) {
    ctx.state.settings_rev = rev;
    let mut next = ctx.service.dashboard_state().settings();
    apply_ui_settings_to_schema(&settings, &mut next);
    ctx.state.active_stage_theme_id = Some(settings.stage_theme_id.clone());
    let save_dashboard = ctx.service.dashboard_state().replace_settings(next).await;
    let save_theme = write_persisted_ui_prefs(
        &ctx.service.config().data_dir,
        settings.theme_mode,
        settings.theme_preference,
        Some(&settings.stage_theme_id),
        Some(settings.auto_check_updates),
    );
    if let Some(updater) = &ctx.state.updater {
        updater.set_auto_check(settings.auto_check_updates);
    }
    match (save_dashboard, save_theme) {
        // No toast on success: the changed setting on screen is the confirmation.
        (Ok(_), Ok(())) => {
            ctx.sync().await;
        }
        (Err(err), _) => {
            // The window goes back to the settings that are saved.
            ctx.sync().await;
            ctx.fail(format!("Could not save settings: {err}"));
        }
        (_, Err(err)) => {
            ctx.fail(err);
        }
    }
}

pub(super) fn build_synced_settings(
    dash: &cecil_schema::DashboardSettings,
    data_dir: &Path,
    storage: &CachedStorageSnapshot,
    active_stage_theme_id: &str,
    persisted_theme_mode: Option<ThemeMode>,
    persisted_theme_preference: Option<ThemePreference>,
    share_links: &[ShareLinkItem],
) -> SettingsState {
    let mut s = SettingsState::default();
    if let Some(m) = persisted_theme_mode {
        s.theme_mode = m;
    }
    if let Some(p) = persisted_theme_preference {
        s.theme_preference = p;
    }
    s.app_icon = dash.appearance.app_icon;
    s.stage_theme_id = active_stage_theme_id.to_string();
    s.pinned_stage_id = dash.appearance.pinned_stage_id.clone();
    s.dock_layout = dock_layout_from_schema(dash.appearance.dock_layout);
    s.scrim_pct = dash.appearance.scrim_opacity.min(70) as u8;
    s.stage_mode = match dash.appearance.stage_mode {
        SchemaStageMode::Rotate => StageBackgroundMode::Rotate,
        SchemaStageMode::Pinned => StageBackgroundMode::Pinned,
        SchemaStageMode::Plain => StageBackgroundMode::Plain,
    };
    s.stage_motion = match dash.appearance.stage_motion {
        SchemaStageMotion::Ambient => StageMotionMode::Ambient,
        SchemaStageMotion::Still => StageMotionMode::Still,
    };
    s.easter_eggs = dash.appearance.easter_eggs;
    s.unlocked_stages = dash.appearance.unlocked_stages.clone();
    s.disabled_stages = dash.appearance.disabled_stages.clone();
    s.installed_stage_packs = storage.installed_stage_packs.clone();

    s.selected_agent_app = ProviderKind::parse(&dash.agents.app)
        .map(|p| p.label().to_string())
        .unwrap_or_else(|| "Claude Code".to_string());
    s.agent_tools_read = dash.agents.tools == AgentTools::Read;
    s.agent_models = dash.agents.models.clone();
    s.agent_efforts = dash.agents.efforts.clone();
    s.channels_enabled = dash.channels;
    s.web_media_search = dash.sounds.search;
    s.usage_from_terminal = dash.agents.usage_from_terminal;
    s.show_terminal_chat = dash.agents.show_terminal_chat;
    s.freesound_key = dash.sounds.freesound_key.clone().unwrap_or_default();

    let stop_enabled = |key: &str| {
        dash.approvals
            .get(key)
            .copied()
            .unwrap_or(ApprovalPolicy::Ask)
            == ApprovalPolicy::Ask
    };
    s.stop_on_storyboard = stop_enabled("checkpoint-board");
    s.stop_on_rough_cut = stop_enabled("checkpoint-rough");
    s.stop_on_color = stop_enabled("checkpoint-color");
    s.stop_on_sound = stop_enabled("checkpoint-sound");
    s.skip_board_under = dash.limits.skip_board_under as u32;
    s.skip_rough_under = dash.limits.skip_rough_under as u32;
    s.skip_color_under = dash.limits.skip_color_under as u32;
    s.skip_sound_under = dash.limits.skip_sound_under as u32;

    let pol_str = |key: &str| -> String {
        match dash
            .approvals
            .get(key)
            .copied()
            .unwrap_or(ApprovalPolicy::Ask)
        {
            ApprovalPolicy::Allow => "allow",
            ApprovalPolicy::Deny => "deny",
            ApprovalPolicy::Ask => "ask",
        }
        .to_string()
    };
    s.approval_final_render = pol_str("final-render");
    s.approval_large_import = pol_str("large-import");
    s.approval_delete_scene = pol_str("delete-scene");
    s.approval_delete_project = pol_str("delete-project");
    s.approval_overwrite_export = pol_str("overwrite-export");
    s.approval_share_link = pol_str("share-link");
    s.approval_crew_budget = pol_str("crew-budget");
    s.approval_film_site = pol_str("film-site");
    s.approval_film_app = pol_str("film-app");
    s.approval_film_risky = pol_str("film-risky");
    s.approval_draw_picture = pol_str("draw-picture");
    s.approval_listen = pol_str("listen");
    s.approval_watch = pol_str("watch");
    s.listener.clone_from(&dash.agents.listener);
    s.limit_final_render_frames = dash.limits.final_render_frames as u32;
    s.limit_import_mb = dash.limits.import_megabytes as u32;

    s.export_format = dash.exports.format;
    s.export_aspect = dash.exports.aspect.clone();
    s.export_resolution = dash.exports.resolution.clone();
    s.export_fps = dash.exports.fps.as_f64().round().max(1.0) as u32;
    s.export_folder = dash.exports.folder.clone();
    s.export_quality = match dash.exports.video_quality {
        VideoQuality::Small => "small",
        VideoQuality::Standard => "standard",
        VideoQuality::High => "high",
    }
    .to_string();
    s.export_encoder = match dash.exports.video_encoder {
        VideoEncoder::Auto => "auto".to_string(),
        VideoEncoder::Videotoolbox => "videotoolbox".to_string(),
        VideoEncoder::Software => "software".to_string(),
        other => format!("{other:?}").to_ascii_lowercase(),
    };
    s.max_helper_agents = dash.compute.max_helper_agents.clamp(1, 6);
    s.render_draft_size = dash.compute.draft_width as u16;
    s.preview_cache_enabled = dash.compute.preview_cache;
    s.frame_cache_mb = dash.compute.frame_cache_megabytes as u32;
    s.render_cache_mb = dash.compute.render_cache_megabytes as u32;
    s.preview_cache_mb = dash.compute.preview_cache_megabytes as u32;
    s.ffmpeg_ok = storage.ffmpeg_ok;
    s.ffprobe_ok = storage.ffprobe_ok;
    s.gifski_ok = storage.gifski_ok;

    s.notify_quiet = dash.notify.quiet;
    s.notify_needs_you = dash.notify.needs_you;
    s.trackpad_taps = dash.notify.taps;
    cecil_platform::set_taps_wanted(s.trackpad_taps);

    s.storage_path = data_dir.display().to_string();
    s.storage_used_label = format_bytes(storage.storage_bytes);
    s.preview_cache_used_bytes = storage.caches.previews;
    s.frame_cache_used_bytes = storage.caches.frames;
    s.render_cache_used_bytes = storage.caches.drafts;
    s.kept_videos_bytes = storage.caches.kept_videos;
    s.share_links = share_links.to_vec();
    s
}

pub(super) fn apply_ui_settings_to_schema(
    ui: &SettingsState,
    dst: &mut cecil_schema::DashboardSettings,
) {
    dst.appearance.app_icon = ui.app_icon;
    dst.appearance.pinned_stage_id = ui.pinned_stage_id.clone();
    dst.appearance.dock_layout = dock_layout_to_schema(ui.dock_layout);
    dst.appearance.scrim_opacity = u64::from(ui.scrim_pct.min(70));
    dst.appearance.stage_mode = match ui.stage_mode {
        StageBackgroundMode::Rotate => SchemaStageMode::Rotate,
        StageBackgroundMode::Pinned => SchemaStageMode::Pinned,
        StageBackgroundMode::Plain => SchemaStageMode::Plain,
    };
    dst.appearance.stage_motion = match ui.stage_motion {
        StageMotionMode::Ambient => SchemaStageMotion::Ambient,
        StageMotionMode::Still => SchemaStageMotion::Still,
    };
    dst.appearance.easter_eggs = ui.easter_eggs;
    dst.appearance.unlocked_stages = ui.unlocked_stages.clone();
    dst.appearance.disabled_stages = ui.disabled_stages.clone();

    dst.agents.app = match ui.selected_agent_app.to_ascii_lowercase().as_str() {
        s if s.contains("codex") => "codex".to_string(),
        s if s.contains("antigravity") || s.contains("agy") => "agy".to_string(),
        _ => "claude-code".to_string(),
    };
    dst.agents.tools = if ui.agent_tools_read {
        AgentTools::Read
    } else {
        AgentTools::Cecil
    };
    dst.agents.models = ui.agent_models.clone();
    dst.agents.efforts = ui.agent_efforts.clone();
    dst.channels = ui.channels_enabled;

    let set_stop =
        |map: &mut std::collections::BTreeMap<String, ApprovalPolicy>, key: &str, on: bool| {
            map.insert(
                key.to_string(),
                if on {
                    ApprovalPolicy::Ask
                } else {
                    ApprovalPolicy::Allow
                },
            );
        };
    set_stop(
        &mut dst.approvals,
        "checkpoint-board",
        ui.stop_on_storyboard,
    );
    set_stop(&mut dst.approvals, "checkpoint-rough", ui.stop_on_rough_cut);
    set_stop(&mut dst.approvals, "checkpoint-color", ui.stop_on_color);
    set_stop(&mut dst.approvals, "checkpoint-sound", ui.stop_on_sound);

    let parse_pol = |raw: &str| match raw {
        "allow" => ApprovalPolicy::Allow,
        "deny" => ApprovalPolicy::Deny,
        _ => ApprovalPolicy::Ask,
    };
    dst.approvals.insert(
        "final-render".to_string(),
        parse_pol(&ui.approval_final_render),
    );
    dst.approvals.insert(
        "large-import".to_string(),
        parse_pol(&ui.approval_large_import),
    );
    dst.approvals.insert(
        "delete-scene".to_string(),
        parse_pol(&ui.approval_delete_scene),
    );
    dst.approvals.insert(
        "delete-project".to_string(),
        parse_pol(&ui.approval_delete_project),
    );
    dst.approvals.insert(
        "overwrite-export".to_string(),
        parse_pol(&ui.approval_overwrite_export),
    );
    dst.approvals
        .insert("share-link".to_string(), parse_pol(&ui.approval_share_link));
    dst.approvals.insert(
        "crew-budget".to_string(),
        parse_pol(&ui.approval_crew_budget),
    );
    for (kind, policy) in [
        ("film-site", &ui.approval_film_site),
        ("film-app", &ui.approval_film_app),
        ("film-risky", &ui.approval_film_risky),
        ("draw-picture", &ui.approval_draw_picture),
        ("listen", &ui.approval_listen),
        ("watch", &ui.approval_watch),
    ] {
        dst.approvals.insert(kind.to_string(), parse_pol(policy));
    }

    dst.limits.skip_board_under = u64::from(ui.skip_board_under).min(3600);
    dst.limits.skip_rough_under = u64::from(ui.skip_rough_under).min(3600);
    dst.limits.skip_color_under = u64::from(ui.skip_color_under).min(3600);
    dst.limits.skip_sound_under = u64::from(ui.skip_sound_under).min(3600);
    dst.limits.final_render_frames = u64::from(ui.limit_final_render_frames.clamp(1, 100_000));
    dst.limits.import_megabytes = u64::from(ui.limit_import_mb.clamp(1, 100_000));

    dst.exports.format = ui.export_format;
    dst.exports.aspect = ui.export_aspect.clone();
    dst.exports.resolution = ui.export_resolution.clone();
    dst.exports.fps =
        FrameRate::from_f64(f64::from(ui.export_fps.max(1))).unwrap_or(FrameRate::FPS_30);
    dst.exports.folder = ui.export_folder.clone();
    dst.exports.video_quality = match ui.export_quality.to_ascii_lowercase().as_str() {
        "small" | "smaller" => VideoQuality::Small,
        "high" => VideoQuality::High,
        _ => VideoQuality::Standard,
    };
    dst.exports.video_encoder = match ui.export_encoder.to_ascii_lowercase().as_str() {
        "software" | "software (cpu)" => VideoEncoder::Software,
        "videotoolbox" | "apple" | "apple hardware" => VideoEncoder::Videotoolbox,
        _ => VideoEncoder::Auto,
    };

    dst.compute.max_helper_agents = ui.max_helper_agents.clamp(1, 6);
    dst.compute.draft_width = u32::from(ui.render_draft_size);
    dst.compute.preview_cache = ui.preview_cache_enabled;
    dst.compute.frame_cache_megabytes = u64::from(ui.frame_cache_mb.clamp(64, 65536));
    dst.compute.render_cache_megabytes = u64::from(ui.render_cache_mb.clamp(64, 65536));
    dst.compute.preview_cache_megabytes = u64::from(ui.preview_cache_mb.clamp(64, 65536));

    dst.notify.quiet = ui.notify_quiet;
    dst.notify.needs_you = ui.notify_needs_you;
    dst.notify.taps = ui.trackpad_taps;
    dst.sounds.search = ui.web_media_search;
    dst.agents.usage_from_terminal = ui.usage_from_terminal;
    dst.agents.show_terminal_chat = ui.show_terminal_chat;
    dst.agents.listener.clone_from(&ui.listener);
    if !ui.freesound_key.trim().is_empty() {
        dst.sounds.freesound_key = Some(ui.freesound_key.trim().to_string());
    }
}

fn dock_layout_to_schema(dock: DockLayout) -> DockLayoutId {
    match dock {
        DockLayout::TahoeGlass => DockLayoutId::TahoeGlass,
        DockLayout::SplitIslands => DockLayoutId::SplitIslands,
        DockLayout::TwoTierConsole => DockLayoutId::TwoTierConsole,
        DockLayout::SculptedCradle => DockLayoutId::SculptedCradle,
        DockLayout::WhisperRail => DockLayoutId::WhisperRail,
    }
}

/// The newest What's new day the person closed, if any.
pub fn read_whats_new_seen(data_dir: &Path) -> Option<String> {
    read_ui_prefs_file(data_dir)?
        .whats_new_seen
        .filter(|id| !id.trim().is_empty())
}

/// Keeps `id` as the newest What's new day the person has seen; the other preferences stay.
pub fn save_whats_new_seen(data_dir: &Path, id: &str) -> Result<(), String> {
    let path = data_dir.join("agent").join("ui-prefs.json");
    let mut prefs = read_ui_prefs_file(data_dir).unwrap_or_default();
    prefs.whats_new_seen = Some(id.to_string());
    let bytes = serde_json::to_vec(&prefs).map_err(|e| format!("encode ui-prefs failed: {e}"))?;
    write_atomic_fast(&path, &bytes, FILE_MODE)
        .map(|_| ())
        .map_err(|e| format!("save ui-prefs failed: {e}"))
}

/// Reads the user's saved editor panel sizes, if any.
pub fn read_panel_sizes(data_dir: &Path) -> crate::state::PanelSizes {
    read_ui_prefs_file(data_dir)
        .and_then(|prefs| prefs.panel_sizes)
        .unwrap_or_default()
}

/// Keeps `sizes` in `<data_dir>/agent/ui-prefs.json`; the other preferences stay.
pub fn save_panel_sizes(data_dir: &Path, sizes: &crate::state::PanelSizes) -> Result<(), String> {
    let path = data_dir.join("agent").join("ui-prefs.json");
    let mut prefs = read_ui_prefs_file(data_dir).unwrap_or_default();
    prefs.panel_sizes = Some(*sizes);
    let bytes = serde_json::to_vec(&prefs).map_err(|e| format!("encode ui-prefs failed: {e}"))?;
    write_atomic_fast(&path, &bytes, FILE_MODE)
        .map(|_| ())
        .map_err(|e| format!("save ui-prefs failed: {e}"))
}

/// The video that was on screen when cecil stopped without the person quitting it: an update, or
/// a restart of the Mac.
pub fn read_place(data_dir: &Path) -> Option<String> {
    read_ui_prefs_file(data_dir)?.video_on_screen
}

/// Keeps the video on screen in `<data_dir>/agent/ui-prefs.json`; the other preferences stay.
pub fn save_place(data_dir: &Path, video: Option<String>) -> Result<(), String> {
    let path = data_dir.join("agent").join("ui-prefs.json");
    let mut prefs = read_ui_prefs_file(data_dir).unwrap_or_default();
    prefs.video_on_screen = video;
    let bytes = serde_json::to_vec(&prefs).map_err(|e| format!("encode ui-prefs failed: {e}"))?;
    write_atomic_fast(&path, &bytes, FILE_MODE)
        .map(|_| ())
        .map_err(|e| format!("save ui-prefs failed: {e}"))
}

/// The version of each video the person had in front of them last.
pub fn read_seen_versions(data_dir: &Path) -> crate::away::SeenVersions {
    read_ui_prefs_file(data_dir)
        .map(|prefs| prefs.seen_versions)
        .unwrap_or_default()
}

/// Keeps `seen` of `video` in `<data_dir>/agent/ui-prefs.json`; the other preferences stay.
pub fn save_seen_version(
    data_dir: &Path,
    video: String,
    seen: crate::away::SeenVersion,
) -> Result<(), String> {
    let path = data_dir.join("agent").join("ui-prefs.json");
    let mut prefs = read_ui_prefs_file(data_dir).unwrap_or_default();
    crate::away::keep_seen(&mut prefs.seen_versions, video, seen);
    let bytes = serde_json::to_vec(&prefs).map_err(|e| format!("encode ui-prefs failed: {e}"))?;
    write_atomic_fast(&path, &bytes, FILE_MODE)
        .map(|_| ())
        .map_err(|e| format!("save ui-prefs failed: {e}"))
}

/// Reads saved macOS permissions onboarding preferences, if any.
pub fn read_permissions_prefs(data_dir: &Path) -> PermissionsPrefs {
    read_ui_prefs_file(data_dir)
        .and_then(|prefs| prefs.permissions)
        .unwrap_or_default()
}

/// Keeps `perms` in `<data_dir>/agent/ui-prefs.json`; the other preferences stay.
pub fn save_permissions_prefs(data_dir: &Path, perms: &PermissionsPrefs) -> Result<(), String> {
    let path = data_dir.join("agent").join("ui-prefs.json");
    let mut prefs = read_ui_prefs_file(data_dir).unwrap_or_default();
    prefs.permissions = Some(perms.clone());
    let bytes = serde_json::to_vec(&prefs).map_err(|e| format!("encode ui-prefs failed: {e}"))?;
    write_atomic_fast(&path, &bytes, FILE_MODE)
        .map(|_| ())
        .map_err(|e| format!("save ui-prefs failed: {e}"))
}

pub(super) const MAX_DISMISSED_NEEDS: usize = 128;

/// Reads dismissed waiting-card targets from `<data_dir>/agent/ui-prefs.json`.
pub fn read_dismissed_needs(data_dir: &Path) -> Vec<crate::state::DecisionTarget> {
    read_ui_prefs_file(data_dir)
        .map(|prefs| prefs.dismissed_needs)
        .unwrap_or_default()
}

/// Saves `target` as dismissed in `<data_dir>/agent/ui-prefs.json`, capped oldest-first.
pub fn save_dismissed_need(
    data_dir: &Path,
    target: &crate::state::DecisionTarget,
) -> Result<Vec<crate::state::DecisionTarget>, String> {
    let path = data_dir.join("agent").join("ui-prefs.json");
    let mut prefs = read_ui_prefs_file(data_dir).unwrap_or_default();
    prefs.dismissed_needs.retain(|item| item != target);
    prefs.dismissed_needs.push(target.clone());
    if prefs.dismissed_needs.len() > MAX_DISMISSED_NEEDS {
        let drop = prefs.dismissed_needs.len() - MAX_DISMISSED_NEEDS;
        prefs.dismissed_needs.drain(0..drop);
    }
    let bytes = serde_json::to_vec(&prefs).map_err(|e| format!("encode ui-prefs failed: {e}"))?;
    write_atomic_fast(&path, &bytes, FILE_MODE)
        .map(|_| prefs.dismissed_needs)
        .map_err(|e| format!("save ui-prefs failed: {e}"))
}

/// Hides a waiting card across syncs and restarts, then resyncs the workspace.
pub(super) async fn dismiss_need(ctx: &mut CommandCtx<'_>, target: crate::state::DecisionTarget) {
    let data_dir = ctx.service.config().data_dir.clone();
    if let Err(err) = ctx.state.record_dismissed_need(&data_dir, target) {
        ctx.fail(err);
    }
    ctx.sync().await;
}

pub(super) fn write_persisted_ui_prefs(
    data_dir: &Path,
    mode: ThemeMode,
    pref: ThemePreference,
    active_stage_theme_id: Option<&str>,
    auto_check_updates: Option<bool>,
) -> Result<(), String> {
    let path = data_dir.join("agent").join("ui-prefs.json");
    let existing = read_ui_prefs_file(data_dir).unwrap_or_default();
    let stage_id = active_stage_theme_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or(existing.active_stage_theme_id);
    let prefs = UiPrefsFile {
        theme: Some(match mode {
            ThemeMode::Light => "light".to_string(),
            ThemeMode::Dark => "dark".to_string(),
        }),
        theme_preference: Some(match pref {
            ThemePreference::Light => "light".to_string(),
            ThemePreference::Dark => "dark".to_string(),
            ThemePreference::System => "system".to_string(),
        }),
        active_stage_theme_id: stage_id,
        auto_check_updates: auto_check_updates.or(existing.auto_check_updates),
        whats_new_seen: existing.whats_new_seen,
        panel_sizes: existing.panel_sizes,
        video_on_screen: existing.video_on_screen,
        seen_versions: existing.seen_versions,
        permissions: existing.permissions,
        dismissed_needs: existing.dismissed_needs,
    };
    let bytes = serde_json::to_vec(&prefs).map_err(|e| format!("encode ui-prefs failed: {e}"))?;
    write_atomic_fast(&path, &bytes, FILE_MODE)
        .map_err(|e| format!("save ui-prefs failed: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use cecil_agent::ServiceConfig;

    use super::super::tests::{TempDir, wait_for_sync_until};
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn save_settings_preserves_rotate_mode_stage_theme_across_syncs() {
        let temp = TempDir::new("rotate-stage");
        let mut cfg = ServiceConfig::new(&temp.path);
        cfg.no_outside = true;
        let service = Arc::new(AgentService::open(cfg).expect("open AgentService"));

        let bridge =
            LiveDesktopBridge::start(Arc::clone(&service), tokio::runtime::Handle::current());
        let mut wake = bridge.subscribe_wake();

        let settings = SettingsState {
            stage_mode: StageBackgroundMode::Rotate,
            pinned_stage_id: "rain-glass".to_string(),
            stage_theme_id: "mist-pine".to_string(),
            ..SettingsState::default()
        };

        bridge.send(UiCommand::SaveSettings {
            settings: Box::new(settings),
            rev: 7,
        });
        let (patch, _) =
            wait_for_sync_until(&bridge, &mut wake, |p, _| p.stage_theme_id == "mist-pine").await;
        assert_eq!(patch.settings_rev, 7);
        assert_eq!(patch.stage_theme_id, "mist-pine");
        assert_eq!(patch.synced_settings.stage_theme_id, "mist-pine");
        assert_eq!(patch.synced_settings.pinned_stage_id, "rain-glass");
    }

    #[test]
    fn panel_sizes_persist_and_survive_ui_prefs_updates() {
        let dir = std::env::temp_dir().join(format!("cecil-panel-sizes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        assert_eq!(read_panel_sizes(&dir), crate::state::PanelSizes::default());

        let saved = crate::state::PanelSizes {
            drawer_width: Some(520.0),
            timeline_height: Some(380.0),
            stacked_drawer_height: Some(310.0),
        };
        save_place(&dir, Some("p1".into())).expect("save the place");
        save_panel_sizes(&dir, &saved).expect("save panel sizes");
        assert_eq!(read_place(&dir).as_deref(), Some("p1"));
        assert_eq!(read_panel_sizes(&dir), saved);

        // Saving theme/settings prefs must never erase panel_sizes.
        write_persisted_ui_prefs(
            &dir,
            ThemeMode::Light,
            ThemePreference::Light,
            Some("still-water"),
            Some(false),
        )
        .expect("write ui prefs");
        assert_eq!(read_panel_sizes(&dir), saved);
        assert_eq!(read_persisted_theme_mode(&dir), Some(ThemeMode::Light));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn permissions_prefs_persist_and_survive_ui_prefs_updates() {
        let dir = std::env::temp_dir().join(format!("cecil-perm-prefs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        assert_eq!(read_permissions_prefs(&dir), PermissionsPrefs::default());

        let saved = PermissionsPrefs {
            dismissed: true,
            checked_folders: vec!["desktop".to_string(), "downloads".to_string()],
        };
        save_permissions_prefs(&dir, &saved).expect("save permissions prefs");
        assert_eq!(read_permissions_prefs(&dir), saved);

        // Saving theme/settings prefs must never erase permissions prefs.
        write_persisted_ui_prefs(
            &dir,
            ThemeMode::Dark,
            ThemePreference::Dark,
            Some("rain-glass"),
            Some(true),
        )
        .expect("write ui prefs");
        assert_eq!(read_permissions_prefs(&dir), saved);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dismissed_needs_persist_bound_size_and_survive_ui_prefs_updates() {
        use crate::state::DecisionTarget;
        let dir =
            std::env::temp_dir().join(format!("cecil-dismissed-needs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        assert!(read_dismissed_needs(&dir).is_empty());

        let first = DecisionTarget::new("p0", "C0");
        save_dismissed_need(&dir, &first).expect("save first");
        save_dismissed_need(&dir, &first).expect("dedup first");
        assert_eq!(read_dismissed_needs(&dir), vec![first.clone()]);

        for i in 1..=MAX_DISMISSED_NEEDS {
            let target = DecisionTarget::new(format!("p{i}"), format!("C{i}"));
            save_dismissed_need(&dir, &target).expect("save capped item");
        }
        let stored = read_dismissed_needs(&dir);
        assert_eq!(stored.len(), MAX_DISMISSED_NEEDS);
        assert!(!stored.contains(&first));
        assert_eq!(stored.first(), Some(&DecisionTarget::new("p1", "C1")));
        assert_eq!(
            stored.last(),
            Some(&DecisionTarget::new(
                format!("p{MAX_DISMISSED_NEEDS}"),
                format!("C{MAX_DISMISSED_NEEDS}"),
            ))
        );

        write_persisted_ui_prefs(
            &dir,
            ThemeMode::Dark,
            ThemePreference::Dark,
            Some("rain-glass"),
            Some(true),
        )
        .expect("write ui prefs");
        assert_eq!(read_dismissed_needs(&dir), stored);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_preview_width_and_the_agent_picked_last_survive_saving() {
        let storage = CachedStorageSnapshot {
            measured_at: Instant::now(),
            storage_bytes: 0,
            caches: Default::default(),
            installed_stage_packs: Vec::new(),
            ffmpeg_ok: true,
            ffprobe_ok: true,
            gifski_ok: true,
        };
        let data_dir = Path::new("/tmp/cecil-width-roundtrip");
        let agents = ["Claude Code", "Codex", "Antigravity"];
        for (width, agent) in [480, 640, 960].into_iter().zip(agents) {
            let ui = SettingsState {
                render_draft_size: width,
                selected_agent_app: agent.to_string(),
                ..SettingsState::default()
            };

            let mut dash = cecil_schema::DashboardSettings::default();
            apply_ui_settings_to_schema(&ui, &mut dash);

            let synced = build_synced_settings(
                &dash,
                data_dir,
                &storage,
                "concrete",
                Some(ThemeMode::Dark),
                Some(ThemePreference::Dark),
                &[],
            );
            assert_eq!(synced.render_draft_size, width);
            assert_eq!(synced.selected_agent_app, agent);
        }
    }
}
