//! Consolidated native GPUI desktop UI for cecil (`crates/cecil-ui`).
//!
//! Architecture: 1 Morphing Stage ("Your video", whose Home holds the projects) + 1 Slim 3-View
//! Drawer + the Settings screen + Lightweight Utility Overlays + `CecilWorkspaceView`.

mod agent_picker;
mod agent_watcher;
mod app_icons;
mod approval_words;
pub mod away;
mod change_view;
mod chat_edits;
mod chat_fold;
mod choice_clips;
mod cinema;
mod components;
mod crew_pictures;
mod crew_says;
mod crew_walk;
mod decision;
pub mod desk;
mod desk_cards;
mod desk_view;
mod drawer;
pub mod drive;
pub mod export_menu;
pub mod fixtures;
mod home_cards;
mod home_shelf;
mod home_tools;
mod icon_button;
mod icons;
pub mod input;
pub mod lanes;
mod lens;
pub mod lettering;
pub mod light_field;
mod line_in_view;
pub mod live_bridge;
pub mod markdown;
mod mascot_art;
mod mascot_work;
mod mascots;
mod message_goes;
mod message_menu;
mod mix_choices;
mod mod_pictures;
pub mod model_switch;
mod motion;
pub mod new_video;
pub mod notices;
pub mod open_video;
pub mod overlays;
mod panel_problem;
mod panel_team;
mod path_marks;
pub mod permissions;
mod projects;
mod prompt_hint;
pub mod quick_ask;
pub mod reach;
pub mod recorder_popover;
mod reference;
pub mod rewind_inline;
mod said_in;
#[cfg(test)]
mod screen_reader;
pub mod select_text;
pub mod settings;
mod settings_agents;
mod settings_alerts;
mod settings_faces;
mod settings_mods;
mod settings_mods_panel;
mod settings_panels;
mod settings_rules;
mod settings_storage;
mod settings_tiles;
pub mod settings_usage;
pub mod shell;
mod shoot_address;
mod shoot_buttons;
mod shoot_row;
mod shoot_strips;
pub mod shot_pictures;
mod show_first;
pub mod side_chat;
pub mod situation;
pub mod slash_menu;
pub mod sound_waves;
mod spot_message;
mod stage;
mod stage_board;
mod stage_choices;
mod stage_drawings;
mod stage_film;
mod stage_follow;
pub mod stage_frames;
mod stage_shoot;
mod stage_song;
pub mod stage_sound;
mod stage_word;
pub mod state;
pub mod statusbar;
pub mod swarm_sheet;
pub mod theme;
pub mod timeline;
mod timeline_glide;
mod timeline_paint;
pub mod tool_browser;
pub mod topbar;
pub mod turn_review;
pub mod ui_rules;
pub mod undo_ask;
pub mod viewing_log;
mod waiting_notes;
pub mod whats_new;
mod work_box;

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::Path;
use std::sync::Arc;

use gpui::{App, AppContext, HeadlessAppContext, Render, px, size};
use thiserror::Error;

pub use drive::{DriveStep, drive_live, drive_workspace, drive_workspace_with, parse_drive_script};
pub use fixtures::FixturePictures;
pub use input::{
    ActiveTextField, TextKeyOutcome, apply_key_down, caret_at_end, caret_pos, cut_selected,
    drag_to, focus_changed, input_border_color, paste_into, render_editable_line,
    render_editable_multiline, select_all, selected_text, selection_range, stop_drag, text_caret,
};
pub use live_bridge::{
    LiveDesktopBridge, LiveEvent, PermissionsPrefs, UiCommand, WorkspaceSyncPayload,
    build_clean_empty_state, build_workspace_snapshot, read_panel_sizes, read_permissions_prefs,
    read_place, read_seen_versions, read_whats_new_seen, save_panel_sizes, save_permissions_prefs,
    save_place, save_whats_new_seen,
};
pub use new_video::{
    PromptFocusHandler, clear_stage_theme_asset_cache, load_stage_theme_assets_by_id,
    locate_stage_theme_loop_path,
};
pub use overlays::{
    OverlayEvent, PaletteCommand, filter_palette_commands, palette_commands, render_overlay,
    render_overlay_interactive, render_overlay_with,
};
pub use settings::{SettingsEvent, render_settings, render_settings_with};
pub use shell::{
    CecilWorkspaceView, GoCrewOrAgents, register_workspace_keybindings, rgba_to_render_image,
};
pub use state::{
    AboutCecil, ActiveRender, ActivityTurn, AppScreen, AppState, ChatMessage, CheckForUpdates,
    CheckSeverity, CloseOverlay, CloseWindow, CopyText, CrewMember, CutText, DecisionKind,
    DecisionOption, DecisionPayload, DockLayout, DrawerTab, GoProjects, GoSettings, GoYourVideo,
    HideApp, HideOtherApps, InspectedFrame, InstalledStagePack, LayerKind, MediaItem,
    MinimizeWindow, NeedsItem, NewVideoPopover, NoteRow, NoteStatus, NotesView, OpenLicenses,
    OpenPalette, OpenPermissions, OpenProjectPage, OpenReleaseNotes, OpenTools, OverlayState,
    PanelSizes, PasteText, PinnedStageNote, ProjectMeta, ProjectsFilter, QualityCheck,
    QueuedChatItem, ReactionKind, ReactionMark, RedoTurn, ReferencePayload, RenderRecord,
    STAGE_THEMES, SceneSummary, SelectAll, SettingsSection, SettingsState, ShareLinkItem,
    ShowAllApps, StageBackgroundMode, StageMode, StageMotionMode, StageThemeMeta, StartRender,
    StepBack, StepForward, StopCheckpoint, StoppedEdit, StoryboardShot, TimelineLayer,
    ToggleDrawer, ToggleFollowAgent, ToggleFullScreen, TogglePlay, ToggleShortcuts, ToggleTheme,
    ToggleTimeline, ToolCallItem, UiSnapshot, UndoTurn, ViewerComment, VoiceState, WorkStep,
    ZoomWindow, format_agent_label, format_short_time, format_timecode, stage_theme_by_id,
};
pub use statusbar::render_status_toast;
pub use theme::{
    Breakpoint, BundledFonts, CecilTheme, FONT_CODE_MONO, FONT_DISPLAY, FONT_MONO, FONT_UI_SANS,
    Geometry, ThemeMode, ThemePreference, hex, hexa, register_bundled_fonts,
};
pub use timeline::TimelineEvent;
pub use topbar::{TopbarEvent, render_page_strip, render_panel_head, render_title_pill};

/// Errors returned by `cecil-ui` rendering and offscreen snapshot helpers.
#[derive(Debug, Error)]
pub enum UiError {
    #[error("invalid snapshot dimensions: {width}x{height}")]
    InvalidDimensions { width: u32, height: u32 },

    #[error("headless GPUI window failed: {0}")]
    HeadlessWindow(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("png encoding error: {0}")]
    Png(String),
}

/// Renders `CecilWorkspaceView` offscreen through Metal (`HeadlessAppContext` +
/// `MetalHeadlessRenderer`) for the given `AppState` and logical `width x height`, writing a
/// Retina PNG to `out_path` without opening any visible window or stealing focus.
///
/// Must be called on the macOS main thread.
pub fn capture_workspace_png(
    state: AppState,
    width: u32,
    height: u32,
    out_path: &Path,
) -> Result<(), UiError> {
    capture_workspace_png_with(state, width, height, out_path, FixturePictures::default())
}

/// The same, with the `--picture` files as the stage frame, posters and shot pictures.
pub fn capture_workspace_png_with(
    state: AppState,
    width: u32,
    height: u32,
    out_path: &Path,
    pictures: FixturePictures,
) -> Result<(), UiError> {
    if width == 0 || height == 0 {
        return Err(UiError::InvalidDimensions { width, height });
    }
    capture_headless_png(width as f32, height as f32, out_path, move |fonts, cx| {
        register_workspace_keybindings(cx);
        let mut view = CecilWorkspaceView::new(state, fonts, None, cx);
        pictures.apply(&mut view, cx);
        view
    })
    .map(|_| ())
    .map_err(UiError::HeadlessWindow)
}

/// Renders any GPUI `Render` view offscreen through Metal (`HeadlessAppContext` +
/// `MetalHeadlessRenderer`) and writes an RGBA PNG to `output_path` without opening an NSWindow
/// or stealing focus.
///
/// Must be called on the macOS main thread.
pub fn capture_headless_png<V: Render + 'static>(
    width: f32,
    height: f32,
    output_path: &Path,
    build_view: impl FnOnce(BundledFonts, &mut gpui::Context<V>) -> V + 'static,
) -> Result<(u32, u32), String> {
    let text_system = gpui_platform::current_platform(true).text_system();
    let mut cx = HeadlessAppContext::with_platform(text_system, Arc::new(()), || {
        gpui_platform::current_headless_renderer()
    });

    // A still picture shows every surface settled, not the first frame of its entrance.
    cx.update(|cx| cx.set_reduce_motion(true));

    let window = cx
        .open_window(size(px(width), px(height)), move |_, cx: &mut App| {
            let fonts = register_bundled_fonts(cx);
            cx.new(|cx| build_view(fonts, cx))
        })
        .map_err(|err| format!("open headless GPUI window failed: {err}"))?;

    cx.update_window(window.into(), |_, window, cx| {
        window.draw(cx).clear(cx);
    })
    .map_err(|err| format!("draw headless GPUI scene failed: {err}"))?;

    let image = cx
        .capture_screenshot(window.into())
        .map_err(|err| format!("capture Metal headless screenshot failed: {err}"))?;

    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|err| format!("create snapshot directory failed: {err}"))?;
    }

    let (w, h) = (image.width(), image.height());
    let file = File::create(output_path).map_err(|err| format!("create PNG file failed: {err}"))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|err| format!("write PNG header failed: {err}"))?;
    writer
        .write_image_data(image.as_raw())
        .map_err(|err| format!("write PNG pixels failed: {err}"))?;

    Ok((w, h))
}
