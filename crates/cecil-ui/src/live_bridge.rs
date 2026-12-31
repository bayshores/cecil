//! Live Desktop-to-`AgentService` bridge for the native GPUI app (`crates/cecil-ui`).
//!
//! Connects UI commands directly to real `AgentService` verb calls (`project`, `edit`,
//! `history`, `notes`, `render`, `check`), `cecil_store` persistence (`dashboard_state`,
//! `shares`, `pruner`), and `cecil_platform` integrations (`reveal_in_finder`,
//! `SparkleUpdater`). Subscribes to `AgentService::subscribe_events()` so external
//! CLI / MCP agent calls (`claude`, `codex`, `agy`) update the open desktop window
//! immediately with zero busy polling.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cecil_agent::approval_mode::{release_waiting, set_approval_mode};
use cecil_agent::chat::{ChatRole, ChatRunState, QueuedClaim, QueuedMessage};
use cecil_agent::check::handle_check;
use cecil_agent::connections::{ConnectOutcome, ConnectionManager, Connections};
use cecil_agent::look::ShotPicturePainter;
use cecil_agent::making::WatchedFolder;
use cecil_agent::media_import::import_for_project;
use cecil_agent::provider_models::{BinaryKey, ModelCache, ask_models, now_secs};
use cecil_agent::providers::{
    ChatStreamEvent, McpServerSpec, ProviderConfig, ProviderKind, ProviderToolsMode,
    run_provider_turn,
};
use cecil_agent::ready::resolve_login_path;
use cecil_agent::service::THE_APP;
use cecil_agent::setup::{SetupClient, SetupOptions, SingleClient, home_data_dir};
use cecil_agent::stops::{StopDecision, StopStatus, answer_in_app, parse_stops, waiting_stop};
use cecil_agent::tries::list_tries;
use cecil_agent::{AgentError, AgentService, CallerContext, ToolVerb};
use cecil_platform::{
    AppUpdater, AppUpdaterState, DEFAULT_STARTUP_DELAY_MS, DisplayAccessibilityState,
    PlatformError, UpdateStatus, running_app_bundle,
};
use cecil_schema::{
    AgentTools, ApprovalMode, ApprovalPolicy, DashboardSettings, DockLayoutId, Document, FrameRate,
    LayerType, StageMode as SchemaStageMode, StageMotion as SchemaStageMotion, ThreeStops,
    VideoEncoder, VideoQuality,
};
use cecil_store::{
    AccessRole, AgentState, CachePruner, DraftRenderPruneOptions, EXPORT_ANYWAY, FILE_MODE,
    read_runtime_file, write_atomic_fast,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::sync::{broadcast, mpsc};

use crate::approval_words::{approval_question, film_ask, may_always_allow};
use crate::export_menu::ExportChoice;
use crate::lanes::{HeldPart, SpokenLine, TimelineLanes};
use crate::notices::{NoticeChange, NoticeSource, NoticeStep, NoticeView, Notices};
use crate::state::{
    ActiveRender, ActivityTurn, AppState, BoardView, CREW_RECENT_SHOWN, ChatMessage, CheckSeverity,
    CrewCallChip, CrewMember, DecisionKind, DecisionOption, DecisionPayload, DecisionTarget,
    DockLayout, EditState, FilmedVideo, FoundRef, InspectedFrame, InstalledStagePack, LayerKind,
    MediaItem, MessageFile, NeedsItem, NoteRow, NoteStatus, NotesView, OpenVideo, PinnedStageNote,
    PlanProgress, PlanStepItem, ProjectMeta, QualityCheck, QueuedChatItem, REACTION_MARK_LAG_SECS,
    ReactionKind, ReactionMark, RenderRecord, SavedRefView, SceneSummary, SettingsState,
    ShareLinkItem, SideChat, StageBackgroundMode, StageMode, StageMotionMode, StopCheckpoint,
    StoppedEdit, StoryboardShot, StudyingView, TimelineLayer, ToolCallItem, ViewerComment,
    VoiceState, WorkStep, approval_mode_name, format_moment, format_short_time,
};
use crate::theme::{ThemeMode, ThemePreference};

mod at_work;
pub(crate) mod board_screen;
mod chat;
mod chat_feed;
mod connections;
mod decisions;
mod engine_call;
mod helper_message;
pub use helper_message::HelperMessage;
mod material;
mod mods;
mod needs;
mod notes;
mod outside;
mod project_title;
mod projects;
mod quick_answers;
mod recorder;
mod renders;
mod settings;
mod shares;
mod shoot;
mod side_chat;
mod song;
mod stage_packs;
mod stop_words;
mod storage;
mod timeline;
mod undo_words;
mod updates;
mod usage;
mod work_place;
pub use usage::UsageRead;
mod waiting;

pub use board_screen::{BoardWork, VersionPart};
use cecil_agent::ideas_stop::ShowsNext;
use cecil_agent::stops::StopKind;
pub(crate) use chat::with_frame_tag;
use chat::{AgentStart, Outgoing};
use chat_feed::{call_steps, project_chat_messages};
use connections::{ConnectionJob, ConnectionWork};
use decisions::{AnswerWork, answer_decision_live, release_beside};
use engine_call::ask_engine;
use needs::{
    CachedElsewhereNeeds, notes_needs, notes_stop_ask, pending_approvals, project_needs_items,
    value_id,
};
pub use renders::RenderOutcome;
use renders::{cancel_render, forward_render_event, start_render};
use settings::build_synced_settings;
pub use settings::{
    read_dismissed_needs, read_panel_sizes, read_permissions_prefs, read_place, read_seen_versions,
    read_whats_new_seen, save_dismissed_need, save_panel_sizes, save_permissions_prefs, save_place,
    save_seen_version, save_whats_new_seen,
};
pub use side_chat::SideChatCommand;
pub(crate) use stop_words::{stop_headline, stop_person_lines};
pub use updates::apply_update_state;
use updates::start_updater;

/// Maximum queued `LiveEvent` items buffered before dropping oldest unread events.
const MAX_QUEUED_EVENTS: usize = 256;

/// Maximum cached `(project_id, revision)` quality check lists kept in memory.
const MAX_CHECK_CACHE_ENTRIES: usize = 16;

/// Maximum cached `(project_id -> (revision, ProjectMeta))` entries kept in memory.
const MAX_PROJECT_META_CACHE_ENTRIES: usize = 64;

/// Minimum interval between full `data_dir` disk usage scans when nothing dirtied storage.
const STORAGE_SCAN_TTL: Duration = Duration::from_secs(30);

/// Commands sent from GPUI controls into the live background Tokio bridge.
#[derive(Clone, Debug, PartialEq)]
pub enum UiCommand {
    /// The person closed the What's new card for this day (YYYY-MM-DD).
    MarkWhatsNewSeen(String),
    /// Saves the user's dragged panel sizes in the app's UI preferences.
    SavePanelSizes(crate::state::PanelSizes),
    /// The video on screen, `None` on Home: where cecil opens after a restart.
    KeepPlace(Option<String>),
    /// The version of a video the person had in front of them last.
    KeepSeen(String, crate::away::SeenVersion),
    /// Saves the macOS permissions onboarding dismissal and checked folder list.
    SavePermissionsPrefs(PermissionsPrefs),
    /// Hides a waiting review card from the side panel, dock badge, and notifications.
    DismissNeedsItem(crate::state::DecisionTarget),
    /// The agent menu opened: send each app's kept model list, and ask the apps whose list is
    /// missing, a day old or from an older binary, in the background.
    RefreshAgentModels,
    CreateProject {
        prompt: String,
        aspect_label: String,
        fps: u32,
        starter: Option<String>,
        attachments: Vec<String>,
    },
    OpenProject {
        project_id: String,
    },
    DuplicateProject {
        project_id: String,
    },
    TrashProject {
        project_id: String,
    },
    DeleteProjectForever {
        project_id: String,
    },
    RestoreProject {
        project_id: String,
    },
    SendChat {
        text: String,
        frame_time: Option<f64>,
    },
    /// Queue a prompt to run automatically once the active agent turn finishes.
    QueueChat {
        text: String,
        frame_time: Option<f64>,
        range: Option<(f64, f64)>,
        spot: Option<(i64, i64)>,
    },
    /// Interrupt the active turn and immediately steer the agent with this prompt.
    SteerChat {
        text: String,
        frame_time: Option<f64>,
        range: Option<(f64, f64)>,
        spot: Option<(i64, i64)>,
        /// The pause of the camera from before this moment ends once the message is saved.
        go_on: Option<Instant>,
    },
    /// Promote a queued prompt to run now (steering if the agent is working).
    SendQueuedChatNow {
        queued_id: String,
    },
    /// Remove a queued prompt without sending it.
    RemoveQueuedChat {
        queued_id: String,
    },
    /// Hold a queued prompt while the person edits it: nothing queued is sent meanwhile.
    HoldQueuedChat {
        queued_id: String,
    },
    /// End the edit of the held prompt, with its new words, or as it was (`None`).
    ReleaseQueuedChat {
        text: Option<String>,
    },
    /// Move a queued prompt to another place in the line, 0 first.
    MoveQueuedChat {
        queued_id: String,
        to: usize,
    },
    /// A message about the stretch of time the person pointed at on the timeline.
    SendRangeMessage {
        text: String,
        start: f64,
        end: f64,
    },
    /// Rewind the open project's chat, video, or both back to before `message_id`.
    RewindChat {
        message_id: String,
        scope: crate::state::RewindScope,
    },
    StopAgent,
    /// Stops one helper by its agent id. The agent that started it goes on.
    StopHelper(String),
    /// Approves the active project's draft plan so the agent may tick steps done and build.
    ApprovePlan,
    /// Start the agent app again on the open video's last message (after it was not found).
    RetryAgent,
    /// Look up what an undo would take back, and ask the person about it (`LiveEvent::AskUndo`).
    AskUndo,
    UndoLastEdit,
    /// Take back one turn the person reviewed, newest or older (`history` undo of that turn).
    RevertTurn {
        turn_id: String,
    },
    /// Bring back the edit the last undo removed.
    RedoLastEdit,
    ToggleHold {
        held: bool,
    },
    /// Hold agent writes with the person's note for them ("hold keep the logo").
    HoldWithMessage {
        note: String,
    },
    /// The person's answer on a note, a stopped edit or a material need (`notes` actions
    /// `resolve`, `reopen`, `always`, `stopped`, `needs`).
    NoteAction {
        action: NoteActionKind,
    },
    /// The person marks a found sound effect use or no (`library {topic:"inspire",
    /// name:"use <id>"}` or `"no <id>"`): a use is kept as their sound taste, a no counts in
    /// this project only.
    MarkSound {
        id: String,
        used: bool,
    },
    StartRender {
        choice: ExportChoice,
        /// The file to write, without a format's ending; `None` writes into cecil's own folder.
        out: Option<String>,
    },
    /// Stops the render the window shows: `job_id`, or while that is not known yet (empty) the
    /// one that runs for `project_id`.
    CancelRender {
        job_id: String,
        project_id: String,
    },
    /// Answers one waiting question. An answer whose `target` no longer waits is refused.
    AnswerDecision {
        target: DecisionTarget,
        kind: DecisionKind,
        /// The option picked, counted from 0.
        choice_index: Option<usize>,
        /// Yes, or no with `Some(false)`. `None` with no `choice_index` leaves a round of
        /// options to the agent; for a stop or an approval it is refused.
        approved: Option<bool>,
        /// Yes to this approval and to every later one of its kind ("Always allow"): the rule is
        /// saved with the answer. Only an approval reads it.
        always: bool,
        note: Option<String>,
    },
    /// Answers a question that takes several with the options `picks`, counted from 0.
    UseAnswers {
        target: DecisionTarget,
        picks: Vec<usize>,
    },
    /// The files the person chose for a question about missing material.
    GiveMaterial(DecisionTarget, Vec<MessageFile>),
    /// Asks an answered quick question again.
    AskAgain(DecisionTarget),
    /// A permission was answered beside the bridge or outside the window: keep the address of a
    /// share link it made, and show what changed.
    KeepShareLinks,
    /// Switches between Ask and Auto. The next `WorkspaceSynced` says which mode is saved.
    SetApprovalMode {
        mode: ApprovalMode,
        /// The project shown at the click: Auto lets go on what waits there, and nowhere else.
        project_id: Option<String>,
    },
    /// The switch "Show me first", for every video. The next `WorkspaceSynced` says what is saved.
    SetThreeStops {
        stops: ThreeStops,
        /// The project shown at the click: off lets go on what waits there, and nowhere else.
        project_id: Option<String>,
    },
    /// What the person does with a shot of the storyboard that waits for an answer.
    Board {
        project_id: String,
        shot: String,
        work: BoardWork,
    },
    /// A good or bad mark on the viewing log; made while playing, it covers the seconds before.
    MarkReaction {
        time_secs: f64,
        kind: ReactionKind,
        playing: bool,
        scene_id: Option<String>,
    },
    /// A batch of the viewing log (played, again, skip, pause, through) for one project.
    LogViewing {
        project_id: String,
        entries: Vec<Value>,
    },
    /// A frame note pinned on a spot of the picture (`x`, `y` in scene pixels).
    SendSpotMessage {
        text: String,
        time: f64,
        x: i64,
        y: i64,
    },
    /// The person's Stop on the top bar's recording button: the agent is told at its next step.
    StopRecording,
    /// Probes macOS Screen Recording permission and open windows/displays.
    ProbeRecorder,
    /// Starts a screen recording from the topbar popover.
    StartRecording {
        target: Value,
        audio: bool,
        mic: bool,
        name: Option<String>,
    },
    /// Pauses or resumes the active screen recording.
    PauseResumeRecording {
        pause: bool,
    },
    /// Drops a named cue mark into the active screen recording.
    MarkRecording {
        label: String,
    },
    /// Dismisses the last saved recording notice inside the popover.
    DismissLastRecording,
    /// Safely switches the active chat thread's provider, model, effort, or session.
    SwitchChatModel {
        provider: String,
        model: Option<String>,
        effort: Option<String>,
        reset_session: bool,
        stop_active: bool,
    },
    /// Something in a side chat of the open video.
    SideChat(SideChatCommand),
    /// Words typed while `question` waits: the agent works out whether they answer it.
    WriteBack {
        question: DecisionTarget,
        text: String,
    },
    /// A message about the part of the video that helper `agent` works on.
    TellHelper(HelperMessage),
    CreateShare {
        role: String,
        label: String,
    },
    RevokeShare {
        share_id: String,
    },
    SaveAppearance {
        theme_mode: ThemeMode,
        stage_theme_id: String,
        dock_layout: DockLayout,
        scrim_pct: u8,
    },
    SaveSettings {
        settings: Box<SettingsState>,
        /// The window's count of settings changes at this save; syncs carry it back
        /// (`WorkspaceSyncPayload::settings_rev`).
        rev: u64,
    },
    InstallStageThemeFolder {
        path: String,
    },
    UninstallStageTheme {
        id: String,
    },
    InstallCuratedStageTheme {
        id: String,
        repo: String,
        path: String,
    },
    RevealInFinder {
        path: String,
    },
    ClearCaches,
    ClearCacheTarget {
        target: String,
    },
    CheckForUpdates,
    /// The person asked for the update the last check found.
    DownloadUpdate,
    /// The person asked to quit, install the downloaded update and open cecil again.
    RestartToUpdate,
    /// Look again at the agents and the `cecil` command on this Mac.
    ReadConnections,
    /// The person asked to connect this agent, or to bring it up to date.
    ConnectAgent(SingleClient),
    /// The person asked for the `cecil` command in Terminal.
    InstallCommand,
    /// Look at the mods, and keep looking while one is on its way.
    ReadMods,
    /// Read what the agents used, and again when there is more; `None` stops that.
    WatchUsage(Option<cecil_agent::usage_report::Ask>),
    /// The person asked for this mod.
    InstallMod(&'static str),
    /// The person asked to take this mod off the computer.
    RemoveMod(&'static str),
    RefreshAll,
    /// Direct user modification on the timeline (Layers, Sound, or Film shots).
    TimelineEdit(cecil_agent::timeline_edit::TimelineEditOp),
}

/// The person's answers in the notes lifecycle, each one `notes` call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoteActionKind {
    /// "Looks good" (or done): the message is closed.
    Resolve { id: String },
    /// "Not yet": the message goes back to the agent.
    Reopen { id: String },
    /// The message holds for every later edit, or not.
    Always { id: String, on: bool },
    /// A stopped edit: keep what it would remove, or let the agent remove it.
    Stopped { id: String, keep: bool },
}

impl NoteActionKind {
    /// The `notes` call input for this answer.
    pub fn input(&self, project_id: &str) -> Value {
        match self {
            Self::Resolve { id } => json!({ "action": "resolve", "id": id, "project": project_id }),
            Self::Reopen { id } => json!({ "action": "reopen", "id": id, "project": project_id }),
            Self::Always { id, on } => {
                json!({ "action": "always", "id": id, "on": on, "project": project_id })
            }
            Self::Stopped { id, keep } => json!({
                "action": "stopped", "id": id, "project": project_id,
                "answer": if *keep { "keep" } else { "let" },
            }),
        }
    }

    /// The short line flashed after it is saved.
    fn done_words(&self) -> String {
        match self {
            Self::Resolve { .. } => "Marked done.".to_string(),
            Self::Reopen { .. } => "Reopened.".to_string(),
            Self::Always { on, .. } => if *on {
                "Rule pinned for future edits."
            } else {
                "Rule unpinned."
            }
            .to_string(),
            Self::Stopped { keep: true, .. } => "Kept.".to_string(),
            Self::Stopped { keep: false, .. } => "Allowed edit.".to_string(),
        }
    }
}

/// Complete live workspace projection applied to `AppState` on startup and on every sync.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceSyncPayload {
    pub projects: Vec<ProjectMeta>,
    pub active_project: Option<ProjectMeta>,
    pub layers: Vec<TimelineLayer>,
    /// The open video's spoken sentences, read once per revision.
    pub spoken: Vec<SpokenLine>,
    /// The parts the agents hold now.
    pub held_parts: Vec<HeldPart>,
    /// The first scene's lanes (a window on another scene builds its own).
    pub lanes: TimelineLanes,
    pub scenes: Vec<SceneSummary>,
    pub agent_next: Option<crate::state::AgentNext>,
    /// The next stop of a new video, for the line under the agent's work.
    pub shows_next: Option<ShowsNext>,
    /// What the agent draws for the open video, the newest first.
    pub making: Vec<cecil_agent::making::Work>,
    /// "Show me first" still changes something for this video.
    pub stops_left: bool,
    pub brief_summary: String,
    pub plan_steps: Vec<String>,
    pub live_steps: Vec<WorkStep>,
    /// What the agent opened this turn, for the stage before the first picture.
    pub desk: Vec<crate::desk::DeskEntry>,
    pub plan_progress: Option<PlanProgress>,
    pub chat_messages: Vec<ChatMessage>,
    /// The kept side chats of this video, newest first.
    pub side_chats: Vec<SideChat>,
    pub queued_messages: Vec<QueuedChatItem>,
    pub activity_turns: Vec<ActivityTurn>,
    pub crew: Vec<CrewMember>,
    /// Helpers that were done a moment ago.
    pub crew_leaving: Vec<CrewMember>,
    /// `None` until this revision has been checked.
    pub checks: Option<Vec<QualityCheck>>,
    pub stops: Vec<StopCheckpoint>,
    pub needs_items: Vec<NeedsItem>,
    pub agent_works_on: Option<String>,
    pub notes_view: NotesView,
    /// Open notes pinned on a spot of the frame.
    pub stage_notes: Vec<PinnedStageNote>,
    /// The person's saved good and bad marks.
    pub reactions: Vec<ReactionMark>,
    pub viewer_comments: Vec<ViewerComment>,
    pub media: Vec<MediaItem>,
    pub studying: StudyingView,
    pub renders: Vec<RenderRecord>,
    pub storyboard: Vec<StoryboardShot>,
    pub cuts: Vec<f64>,
    pub decision: Option<DecisionPayload>,
    pub voice: VoiceState,
    /// The agent app (its name) that was not found for the open video's last message.
    pub agent_missing: Option<String>,
    pub held: bool,
    /// Seconds the screen recording has run, while one runs (`project {action:"record"}`).
    pub recording_secs: Option<u64>,
    /// Live snapshot of the screen recorder (active/paused/clock/marks/last saved).
    pub recording_snapshot: cecil_agent::recorder::RecordingSnapshot,
    /// cecil films a page or an app for the open video.
    pub filming: Option<cecil_agent::shoot_screen::ShootScreen>,
    /// The last shoot, once it is over.
    pub shoot_end: Option<cecil_agent::shoot_screen::ShootEnd>,
    /// Provider key that owns the active chat thread (`claude-code`, `codex`, `agy`).
    pub active_chat_provider: Option<String>,
    /// True when the active chat thread holds a CLI resume session id.
    pub active_chat_has_session: bool,
    /// Message count in the active chat thread.
    pub active_chat_message_count: usize,
    /// The team that an older cecil started on the open project.
    pub swarm_session: Option<cecil_agent::swarm::SwarmSession>,
    pub share_links: Vec<ShareLinkItem>,
    pub last_created_share_url: Option<String>,
    pub stage_theme_id: String,
    pub dock_layout: DockLayout,
    pub scrim_pct: u8,
    pub persisted_theme_mode: Option<ThemeMode>,
    pub persisted_theme_preference: Option<ThemePreference>,
    pub storage_path: String,
    pub storage_used_label: String,
    pub stop_on_storyboard: bool,
    pub stop_on_rough_cut: bool,
    pub stop_on_color: bool,
    pub stop_on_sound: bool,
    pub selected_agent_app: String,
    pub synced_settings: SettingsState,
    /// The saved mode: Ask, or Auto.
    pub approval_mode: ApprovalMode,
    /// The saved switch "Show me first".
    pub three_stops: ThreeStops,
    /// The storyboard, or a new look, the person decides about.
    pub board: Option<BoardView>,
    /// The `rev` of the last `UiCommand::SaveSettings` this snapshot includes (0 before any).
    pub settings_rev: u64,
}

impl WorkspaceSyncPayload {
    /// `apply_to`, but keeps the window's own settings when it has changed them since the save
    /// this snapshot includes (`local_settings_rev` is newer). Without this, the reply to an older
    /// save would undo what the person just set, for example while dragging a slider.
    pub fn apply_keeping_newer_settings(&self, state: &mut AppState, local_settings_rev: u64) {
        let newer_local = (self.settings_rev < local_settings_rev).then(|| state.settings.clone());
        self.apply_to(state);
        if let Some(local) = newer_local {
            state.settings = local;
        }
    }

    /// Applies this live workspace snapshot onto an existing `AppState` without discarding
    /// local UI navigation state unless a project opened, closed, or entered a decision gate.
    pub fn apply_to(&self, state: &mut AppState) {
        let project = self.active_project.as_ref();
        let switched_project = project.is_none_or(|open| open.id != state.project.id);
        if switched_project {
            state.video =
                project.map_or_else(OpenVideo::empty, |open| OpenVideo::opened(open.clone()));
        }
        state.projects = self.projects.clone();
        state.held = self.held;
        state.approval_mode = self.approval_mode;
        state.three_stops = self.three_stops;
        let filmed = |screen: &cecil_agent::shoot_screen::ShootScreen| FilmedVideo {
            project: screen.project.clone(),
            signs_in: screen.now == cecil_agent::shoot_screen::ShootNow::SigningIn,
        };
        state.filmed_video = self.filming.as_ref().map(filmed);
        state.agent_missing = self.agent_missing.clone();
        // A clip cecil films of a page is the filming screen's, not the recorder's.
        let own = !self.recording_snapshot.take;
        let snapshot = own.then(|| self.recording_snapshot.clone());
        let snapshot = snapshot.unwrap_or_default();
        let clock = self.recording_secs.filter(|_| own);
        state.recording = clock.is_some() || snapshot.active;
        state.recording_elapsed_secs = if snapshot.active {
            snapshot.elapsed_secs
        } else {
            clock.unwrap_or(0)
        };
        state.recorder_snapshot = snapshot;
        state.active_chat_provider = self.active_chat_provider.clone();
        state.active_chat_has_session = self.active_chat_has_session;
        state.active_chat_message_count = self.active_chat_message_count;
        state.swarm_session = self.swarm_session.clone();

        let prev_reduce_motion = state.settings.reduce_motion;
        let prev_reduce_transparency = state.settings.reduce_transparency;
        let prev_increase_contrast = state.settings.increase_contrast;

        state.settings = self.synced_settings.clone();
        state.settings.reduce_motion = prev_reduce_motion;
        state.settings.reduce_transparency = prev_reduce_transparency;
        state.settings.increase_contrast = prev_increase_contrast;

        state.settings.share_links = self.share_links.clone();
        state.settings.stage_theme_id = self.stage_theme_id.clone();
        state.settings.dock_layout = self.dock_layout;
        state.settings.scrim_pct = self.scrim_pct;
        if let Some(theme_mode) = self.persisted_theme_mode {
            state.settings.theme_mode = theme_mode;
        }
        if let Some(pref) = self.persisted_theme_preference {
            state.settings.theme_preference = pref;
        }
        state.settings.storage_path = self.storage_path.clone();
        state.settings.storage_used_label = self.storage_used_label.clone();
        state.settings.stop_on_storyboard = self.stop_on_storyboard;
        state.settings.stop_on_rough_cut = self.stop_on_rough_cut;
        state.settings.stop_on_color = self.stop_on_color;
        state.settings.stop_on_sound = self.stop_on_sound;
        state.settings.selected_agent_app = self.selected_agent_app.clone();
        state.studying = self.studying.clone();
        if let Some(url) = &self.last_created_share_url {
            state.share_last_created_url = Some(url.clone());
        }

        state.crew = self.crew.clone();
        state.crew_leaving = self.crew_leaving.clone();
        state.agent_works_on.clone_from(&self.agent_works_on);
        // Stops waiting in other projects still need the person, unless dismissed.
        state.needs_items = self
            .needs_items
            .iter()
            .filter(|need| !state.dismissed_needs.contains(&need.target()))
            .cloned()
            .collect();
        // The question about an undo stays while the edit it asks about is still the last one.
        let same = project.is_some_and(|open| !switched_project && open.rev == state.project.rev);
        let asked = state.voice.inline_confirm_prompt.take().filter(|_| same);
        state.voice = self.voice.clone();
        state.voice.inline_confirm_prompt = asked;

        if let Some(proj) = project {
            let prev_selected_layers: Vec<String> = (state.layers.iter())
                .filter(|l| l.selected)
                .map(|l| l.id.clone())
                .collect();
            let prev_selected_shots: Vec<String> = (state.storyboard.iter())
                .filter(|s| s.selected)
                .map(|s| s.id.clone())
                .collect();

            state.project = proj.clone();
            let shoot = self.filming.clone();
            state.filming = shoot.filter(|screen| screen.project == proj.id);
            state.layers = self.layers.clone();
            state.spoken = self.spoken.clone();
            state.held_parts = self.held_parts.clone();
            state.lanes = self.lanes.clone();
            if !prev_selected_layers.is_empty()
                && state
                    .layers
                    .iter()
                    .any(|l| prev_selected_layers.iter().any(|id| id == &l.id))
            {
                for layer in &mut state.layers {
                    layer.selected = prev_selected_layers.iter().any(|id| id == &layer.id);
                }
            }
            state.scenes = self.scenes.clone();
            state.agent_next = self.agent_next;
            state.shows_next = self.shows_next;
            state.making.clone_from(&self.making);
            state.stops_left = self.stops_left;
            state.brief_summary = self.brief_summary.clone();
            state.plan_steps = self.plan_steps.clone();
            state.live_steps = self.live_steps.clone();
            state.desk = self.desk.clone();
            state.plan_progress = self.plan_progress.clone();
            state.chat_messages = self.chat_messages.clone();
            state.side_chats = self.side_chats.clone();
            state.queued_messages = self.queued_messages.clone();
            state.activity_turns = self.activity_turns.clone();
            state.checks = self.checks.clone();
            state.stops = self.stops.clone();
            state.notes_view = self.notes_view.clone();
            state.stage_notes = self.stage_notes.clone();
            state.reactions = self.reactions.clone();
            state.viewer_comments = self.viewer_comments.clone();
            state.media = self.media.clone();
            state.renders = self.renders.clone();
            state.storyboard = self.storyboard.clone();
            state.cuts = self.cuts.clone();
            if (state.storyboard.iter()).any(|shot| prev_selected_shots.contains(&shot.id)) {
                for shot in &mut state.storyboard {
                    shot.selected = prev_selected_shots.contains(&shot.id);
                }
            }
            // A question the window already knows does not pull the person off Home.
            let known_decision = matches!((&state.decision, &self.decision), (Some(old), Some(new))
                    if old.kind == new.kind && old.question == new.question);
            state.follow_decision(self.decision.clone());
            state.follow_reading();
            state.follow_board(self.board.clone());

            let max_t = proj.duration_secs.max(0.0);
            if state.active_scene_index > 0 {
                // The window follows its own scene; `CecilWorkspaceView` projects it again.
                state.active_scene_index = state
                    .active_scene_index
                    .min(state.scenes.len().saturating_sub(1));
            } else if state.playhead_secs > max_t {
                state.playhead_secs = max_t;
            }

            if let Some(dec) = &self.decision {
                if state.stage_mode != StageMode::NewVideo || !known_decision {
                    state.stage_mode = StageMode::Decision(dec.kind);
                }
                if !known_decision && state.asks_in_panel() {
                    state.drawer_open = true;
                }
            } else if matches!(state.stage_mode, StageMode::Decision(_))
                || (state.stage_mode == StageMode::NewVideo && switched_project)
            {
                state.stage_mode = StageMode::Live;
                state.drawer_open = true;
            }
        } else {
            state.stage_mode = StageMode::NewVideo;
            state.drawer_open = false;
            state.timeline_open = false;
        }
        state.follow_shoot_end(self.shoot_end.clone());
    }
}

/// Live events emitted from the background Tokio bridge to the GPUI workspace view.
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum LiveEvent {
    WorkspaceSynced {
        state_patch: WorkspaceSyncPayload,
        active_document: Option<Document>,
    },
    StatusFlash(String),
    /// Asks the person about undoing the last edit of this video.
    AskUndo {
        project_id: String,
        question: crate::undo_ask::UndoQuestion,
    },
    /// Restores a rewound note's text back into the chat composer and focuses it.
    RestoreDraft(String),
    /// A message that could not be sent: its words go back into the chat box.
    MessageBack(String),
    RenderProgress(ActiveRender),
    /// The engine's own count of the render that runs now.
    RenderFrames {
        project_id: String,
        /// The engine's id of the render, as in `RenderEnded`.
        job_id: String,
        done: u64,
        total: u64,
        secs_left: Option<u64>,
    },
    /// A render ended, of the open video or of another one (`project_id`).
    RenderEnded {
        project_id: String,
        /// The engine's id of the render: two of one video can run at once.
        job_id: String,
        outcome: RenderOutcome,
    },
    ErrorFlash(String),
    /// Files for the message reached the media of this video.
    MessageFiles {
        project_id: String,
        files: Vec<MessageFile>,
    },
    /// The updater moved on (a check ended, a download percent, an error).
    UpdateChanged(AppUpdaterState),
    /// The agents and the `cecil` command were looked at, at launch or after a change.
    ConnectionsChanged(Connections),
    /// The mods and how far the ones on their way are.
    ModsChanged(Vec<cecil_agent::mods::Mod>),
    /// What the agents used: the last seven days of all videos, and what was asked about.
    UsageChanged(UsageRead),
    /// Each installed agent app's own models and effort levels, by app (`claude-code`, `codex`,
    /// `agy`).
    AgentModels(BTreeMap<String, crate::state::AgentModelList>),
    /// Opens this video: its agent goes on after a restart of the app.
    OpenVideo(String),
    /// The downloaded update installs as soon as this app has quit: quit now.
    QuitForUpdate,
    /// The waveform peaks of a sound clip's file (`None`: outside the library, or no sound).
    SoundPeaks {
        src: String,
        peaks: Option<Arc<cecil_audio::AudioPeaksSidecar>>,
        /// The song's measured beats, in seconds into the file.
        beats: Vec<f64>,
    },
    /// What cecil does with the song an agent asked for in this video.
    SongWork {
        project_id: String,
        now: cecil_agent::song_work::SongNow,
    },
    /// Where the sections of the song `src` begin (in its seconds), and their kinds.
    SongSections {
        src: String,
        sections: Vec<(f64, String)>,
    },
    /// The picture for a video in the videos list is ready (`path` is `None` when it has no
    /// picture: every sampled frame was blank, or it could not be made).
    ListPoster {
        project_id: String,
        rev: u64,
        path: Option<PathBuf>,
    },
    /// Small pictures of the open video's shots were made: the next draw collects them.
    ShotPictures,
    /// The pictures of what a change did; none when it cannot be seen.
    ChangePictures {
        ask: crate::change_view::ChangeAsk,
        shows: cecil_agent::change_pictures::ChangeShown,
        pairs: Vec<crate::change_view::ChangePair>,
    },
    /// The film or the picture of one version of a storyboard's shot.
    Version {
        shot: String,
        letter: char,
        part: VersionPart,
    },
    /// Results of probing macOS Screen Recording permissions and capture targets.
    RecorderProbe {
        screen_permission: Option<bool>,
        windows: Vec<crate::state::RecorderTargetOption>,
        displays: Vec<crate::state::RecorderTargetOption>,
        error: Option<String>,
    },
}

/// Persisted macOS permissions onboarding state (`<data_dir>/agent/ui-prefs.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionsPrefs {
    /// True once the user finished or skipped the launch permissions flow.
    #[serde(default)]
    pub dismissed: bool,
    /// Folder ids (`"desktop"`, `"documents"`, `"downloads"`) already probed by the user.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checked_folders: Vec<String>,
}

/// Lightweight persisted UI preference file (`<data_dir>/agent/ui-prefs.json`) for fields
/// not stored inside `DashboardSettings` (theme override and active Rotate-mode stage edition).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UiPrefsFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    theme: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    theme_preference: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    active_stage_theme_id: Option<String>,
    /// The "Check automatically" switch for updates; on when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    auto_check_updates: Option<bool>,
    /// The newest What's new day the person closed (YYYY-MM-DD).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    whats_new_seen: Option<String>,
    /// User-adjusted editor panel sizes (in logical pixels).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    panel_sizes: Option<crate::state::PanelSizes>,
    /// The video that was on screen last; absent on Home and after the person quit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    video_on_screen: Option<String>,
    /// The version of each video the person had in front of them last (bounded oldest-first).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    seen_versions: crate::away::SeenVersions,
    /// macOS permissions onboarding dismissal and previously probed folders.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    permissions: Option<PermissionsPrefs>,
    /// Waiting cards dismissed from the drawer (bounded oldest-first).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    dismissed_needs: Vec<crate::state::DecisionTarget>,
}

/// Live event-driven bridge between GPUI (`CecilWorkspaceView`) and `AgentService`.
#[derive(Clone)]
pub struct LiveDesktopBridge {
    service: Arc<AgentService>,
    rt: tokio::runtime::Handle,
    cmd_tx: mpsc::UnboundedSender<UiCommand>,
    event_rx: Arc<Mutex<VecDeque<LiveEvent>>>,
    notify_tx: broadcast::Sender<()>,
    shot_painter: ShotPicturePainter,
}

#[cfg(test)]
impl LiveDesktopBridge {
    /// Lightweight test bridge that captures outgoing `UiCommand`s without running background tasks.
    pub(crate) fn new_test_capture(
        service: Arc<AgentService>,
        rt: tokio::runtime::Handle,
    ) -> (Self, mpsc::UnboundedReceiver<UiCommand>) {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (notify_tx, _) = broadcast::channel(8);
        (
            Self {
                shot_painter: ShotPicturePainter::start(service.media()),
                service,
                rt,
                cmd_tx,
                event_rx: Arc::new(Mutex::new(VecDeque::new())),
                notify_tx,
            },
            cmd_rx,
        )
    }

    /// As when the engine says `event`: the window reads what it brings with its next events.
    pub(crate) async fn hear(&self, event: Value) {
        let jobs = self.service.render_jobs();
        forward_render_event(&event, jobs, &self.event_rx, &self.notify_tx).await;
    }

    /// As when the bridge tells the window `event`.
    pub(crate) fn tell(&self, event: LiveEvent) {
        push_event(&self.event_rx, &self.notify_tx, event);
    }
}

#[derive(Clone, Debug)]
struct CachedStorageSnapshot {
    measured_at: Instant,
    storage_bytes: u64,
    caches: cecil_store::CacheSizes,
    installed_stage_packs: Vec<InstalledStagePack>,
    ffmpeg_ok: bool,
    ffprobe_ok: bool,
    gifski_ok: bool,
}

#[derive(Clone, Debug)]
struct CachedProjectDimensions {
    rev: u64,
    width: u32,
    height: u32,
    fps: u32,
    duration_secs: f64,
    aspect_label: String,
}

struct BridgeRuntimeState {
    /// The queued message the person edits now.
    held_message: Option<QueuedClaim>,
    /// Findings by project and revision; `None` for a revision that could not be checked.
    check_cache: VecDeque<CheckedRevision>,
    /// Checks the open video beside the bridge; `None` for a one-off snapshot.
    check_worker: Option<CheckWorker>,
    /// Spoken sentences by project and revision (at most `MAX_CHECK_CACHE_ENTRIES`, oldest out).
    spoken_cache: VecDeque<((String, u64), Vec<SpokenLine>)>,
    /// The open video as it was when its approved storyboard was asked about.
    before_build: Option<board_screen::BeforeBuild>,
    /// When an agent that rests leaves the list.
    agent_leaves: Option<Instant>,
    places: work_place::Places,
    /// The storyboard's film as it was last asked about.
    asked_film: Option<board_screen::AskedFilm>,
    project_meta_cache: HashMap<String, CachedProjectDimensions>,
    storage_cache: Option<CachedStorageSnapshot>,
    storage_dirty: bool,
    session_share_urls: HashMap<String, String>,
    last_created_share_url: Option<String>,
    active_stage_theme_id: Option<String>,
    /// `rev` of the last `UiCommand::SaveSettings` handled.
    settings_rev: u64,
    /// The app's updater; `None` for a one-off snapshot that never checks.
    updater: Option<Arc<AppUpdater>>,
    /// The agents and the `cecil` command; `None` for a one-off snapshot.
    links: Option<ConnectionWork>,
    /// Tells the window how far the mods are; a newer look takes its place.
    mods_watch: Option<tokio::task::AbortHandle>,
    usage_watch: Option<tokio::task::AbortHandle>,
    /// Lets work beside the bridge send a command back to it; `None` for a one-off snapshot. Weak:
    /// it must not keep the bridge running after the window let go of it.
    cmd_tx: Option<mpsc::WeakUnboundedSender<UiCommand>>,
    /// Each other project's waiting questions, keyed by its agent-state file's size and modified
    /// time.
    elsewhere_needs: HashMap<String, CachedElsewhereNeeds>,
    /// Waiting cards dismissed from the drawer, loaded lazily from `ui-prefs.json`.
    dismissed_needs: Option<Vec<crate::state::DecisionTarget>>,
    /// What the system notifications have told so far.
    notices: Notices,
    /// Notifications to post or take away after the current command or event.
    notice_outbox: NoticeChange,
    /// When macOS was asked whether cecil may notify, until it answers.
    notice_asked_at: Option<Instant>,
    /// Renders the person started in the window (at most `MAX_ASKED_RENDERS`, oldest dropped).
    asked_renders: VecDeque<String>,
    /// Projects whose last message found no agent app to run it, with that app's name (at most
    /// `MAX_ELSEWHERE_ENTRIES`, cleared when full; one leaves when a turn starts there).
    agent_missing: HashMap<String, String>,
    /// True while a background task asks the agent apps for their models (one at a time).
    asking_models: Arc<std::sync::atomic::AtomicBool>,
    /// The desk's file previews, kept by path, size and modified time.
    desk_files: crate::desk::FileCache,
    /// When the desk first saw a song or reference.
    desk_seen: crate::desk::SeenClock,
    /// Bounded cache of measured waveform bars for `DeskItem::Sound` keyed by path, size and mtime.
    desk_sound_peaks: DeskSoundPeaksCache,
    /// Non-blocking background peak extractor for desk audio files without a `.peaks` sidecar yet.
    desk_peaks_worker: Option<DeskPeaksWorker>,
    /// The folder an agent draws into with its own tools.
    drawing_folder: Option<WatchedFolder>,
    /// Bounded cache of saved reference strips and sound marks under `inspire/` keyed by file mtime.
    studying_cache: StudyingCache,
}

/// Checks one revision at a time away from the bridge's own task: a long film takes many seconds,
/// and the timeline, the chat and every click wait for that task.
struct CheckWorker {
    service: Arc<AgentService>,
    rt: tokio::runtime::Handle,
    done: mpsc::UnboundedSender<CheckedRevision>,
    running: bool,
}

/// A project's id and revision with its findings (`None` when it could not be checked).
type CheckedRevision = ((String, u64), Option<Vec<QualityCheck>>);

impl CheckWorker {
    /// Starts a check unless one runs. The sync after that one asks again for the newest revision.
    fn schedule(&mut self, project_id: &str, rev: u64) {
        if std::mem::replace(&mut self.running, true) {
            return;
        }
        let key = (project_id.to_string(), rev);
        let service = Arc::clone(&self.service);
        let done = self.done.clone();
        let rt = self.rt.clone();
        self.rt.spawn(async move {
            let project_id = key.0.clone();
            let checks = tokio::task::spawn_blocking(move || {
                rt.block_on(Box::pin(run_readonly_checks(&service, &project_id)))
            })
            .await
            .ok()
            .flatten();
            let _ = done.send((key, checks));
        });
    }
}

/// Maximum number of desk sound waveform peak entries kept in memory.
const MAX_DESK_SOUND_PEAKS: usize = 32;

/// Non-blocking background worker that runs `cecil_agent::audio_peaks::sound_peaks` (off the
/// 2-worker Tokio runtime via `spawn_blocking`, one decode at a time, low OS priority) when a
/// desk audio file has no `.peaks` sidecar on disk yet.
#[derive(Clone)]
struct DeskPeaksWorker {
    service: Arc<AgentService>,
    rt: tokio::runtime::Handle,
    queue: Arc<Mutex<VecDeque<LiveEvent>>>,
    notify: broadcast::Sender<()>,
    in_flight: Arc<Mutex<HashSet<String>>>,
}

impl DeskPeaksWorker {
    fn new(
        service: &Arc<AgentService>,
        rt: &tokio::runtime::Handle,
        queue: &Arc<Mutex<VecDeque<LiveEvent>>>,
        notify: &broadcast::Sender<()>,
    ) -> Self {
        Self {
            service: Arc::clone(service),
            rt: rt.clone(),
            queue: Arc::clone(queue),
            notify: notify.clone(),
            in_flight: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    fn schedule(&self, src: String) {
        {
            let Ok(mut set) = self.in_flight.lock() else {
                return;
            };
            if set.contains(&src) || set.len() >= MAX_DESK_SOUND_PEAKS {
                return;
            }
            set.insert(src.clone());
        }
        let service = Arc::clone(&self.service);
        let queue = Arc::clone(&self.queue);
        let notify = self.notify.clone();
        let in_flight = Arc::clone(&self.in_flight);
        self.rt.spawn(async move {
            let (peaks, beats) =
                cecil_agent::audio_peaks::sound_peaks_and_beats(&service, &src).await;
            let peaks = peaks.map(Arc::new);
            if let Ok(mut set) = in_flight.lock() {
                set.remove(&src);
            }
            push_event(&queue, &notify, LiveEvent::SoundPeaks { src, peaks, beats });
        });
    }
}

#[derive(Clone, Debug, PartialEq)]
enum PeaksLookup {
    /// Fresh sidecar read (or cached); empty means no audio or unavailable sidecar.
    Ready(Vec<f32>),
    /// Managed audio file exists on disk with no fresh `.peaks` sidecar yet; decode async.
    NeedsAsync,
    /// Missing file, symlink escaping `data_dir`, or macOS-guarded folder.
    Blocked,
}

#[derive(Clone, Debug)]
struct CachedDeskSoundPeaks {
    path: PathBuf,
    len: u64,
    modified: Option<SystemTime>,
    bars: Vec<f32>,
}

/// Bounded cache for measured waveform peaks shown on the stage's desk (`DeskItem::Sound`).
/// Keyed by `(path, size, mtime)`, canonicalizes paths to block symlink escapes and macOS-guarded
/// folders, and never runs blocking audio decodes on the Tokio sync path.
#[derive(Default)]
struct DeskSoundPeaksCache {
    entries: VecDeque<CachedDeskSoundPeaks>,
}

impl DeskSoundPeaksCache {
    fn get_cached(&self, path: &Path, len: u64, modified: Option<SystemTime>) -> Option<Vec<f32>> {
        self.entries
            .iter()
            .find(|e| e.path == path && e.len == len && e.modified == modified)
            .map(|e| e.bars.clone())
    }

    fn put(&mut self, path: PathBuf, len: u64, modified: Option<SystemTime>, bars: Vec<f32>) {
        self.entries.retain(|e| e.path != path);
        self.entries.push_back(CachedDeskSoundPeaks {
            path,
            len,
            modified,
            bars,
        });
        while self.entries.len() > MAX_DESK_SOUND_PEAKS {
            self.entries.pop_front();
        }
    }

    /// Reads real measured waveform bars (`0.0..=1.0`) from `<media_path>.peaks` when fresh and
    /// safely confined inside `data_dir` outside macOS-guarded folders. Never blocks on audio
    /// decoding: returns `PeaksLookup::NeedsAsync` when no fresh `.peaks` sidecar exists yet.
    fn peaks_for(&mut self, data_dir: &Path, media_path: &Path) -> PeaksLookup {
        let Some(canon_data_dir) = canonical_dir_outside_guarded(data_dir) else {
            return PeaksLookup::Blocked;
        };
        let Some(canon_media) = canonical_file_within(&canon_data_dir, media_path) else {
            return PeaksLookup::Blocked;
        };
        let Ok(media_meta) = std::fs::metadata(&canon_media) else {
            return PeaksLookup::Blocked;
        };
        let media_mtime = media_meta.modified().ok();

        let sidecar_raw = PathBuf::from(format!("{}.peaks", canon_media.display()));
        let Some(canon_sidecar) = canonical_file_within(&canon_data_dir, &sidecar_raw) else {
            return PeaksLookup::NeedsAsync;
        };
        let Ok(sc_meta) = std::fs::metadata(&canon_sidecar) else {
            return PeaksLookup::NeedsAsync;
        };
        let sc_len = sc_meta.len();
        let sc_mtime = sc_meta.modified().ok();
        let fresh = match (sc_mtime, media_mtime) {
            (Some(s), Some(m)) => s >= m,
            _ => true,
        };
        if !fresh {
            return PeaksLookup::NeedsAsync;
        }
        if let Some(hit) = self.get_cached(&canon_sidecar, sc_len, sc_mtime) {
            return PeaksLookup::Ready(hit);
        }
        let bars = read_peaks_sidecar_bars(&canon_sidecar).unwrap_or_default();
        self.put(canon_sidecar, sc_len, sc_mtime, bars.clone());
        PeaksLookup::Ready(bars)
    }
}

fn canonical_dir_outside_guarded(dir: &Path) -> Option<PathBuf> {
    let canon = fs::canonicalize(dir).ok()?;
    let text = canon.to_string_lossy();
    cecil_agent::tool_target::protected_places(&text)
        .is_empty()
        .then_some(canon)
}

fn canonical_file_within(canon_root: &Path, candidate: &Path) -> Option<PathBuf> {
    let canon = fs::canonicalize(candidate).ok()?;
    if !canon.is_file() || !canon.starts_with(canon_root) {
        return None;
    }
    let text = canon.to_string_lossy();
    cecil_agent::tool_target::protected_places(&text)
        .is_empty()
        .then_some(canon)
}

fn read_peaks_sidecar_bars(sidecar_path: &Path) -> Option<Vec<f32>> {
    let bytes = std::fs::read(sidecar_path).ok()?;
    let env: cecil_audio::AudioPeaksEnvelope = serde_json::from_slice(&bytes).ok()?;
    if !env.data.available || env.data.peaks.is_empty() {
        return None;
    }
    Some(crate::desk::wave_bars(
        &env.data.peaks,
        crate::desk::WAVE_BARS,
    ))
}

/// Maximum number of saved reference metadata entries kept in memory.
const MAX_STUDYING_REF_CACHE: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(FileStamp {
        len: meta.len(),
        modified: meta.modified().ok(),
    })
}

fn dir_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path)
        .ok()
        .filter(|m| m.is_dir())
        .and_then(|m| m.modified().ok())
}

#[derive(Clone, Debug)]
struct CachedStudyingRef {
    id: String,
    record_stamp: Option<FileStamp>,
    strips_dir_mtime: Option<SystemTime>,
    key_strips_dir_mtime: Option<SystemTime>,
    title: Option<String>,
    strip_path: Option<String>,
}

#[derive(Clone, Debug)]
struct CachedSoundMarks {
    project: String,
    sound_ids: Vec<String>,
    taste_stamp: Option<FileStamp>,
    record_stamps: Vec<Option<FileStamp>>,
    marks: Vec<(bool, Option<bool>)>,
}

/// Bounded cache for `studying_view_cached` so repeated bridge ticks do zero extra JSON parses
/// when reference records and strip folders under `inspire/` have not changed.
#[derive(Default)]
struct StudyingCache {
    refs: VecDeque<CachedStudyingRef>,
    sound_marks: Option<CachedSoundMarks>,
    #[cfg(test)]
    record_parses: usize,
}

impl StudyingCache {
    fn resolve_ref(
        &mut self,
        data_dir: &Path,
        id: &str,
        key: Option<&str>,
    ) -> (Option<String>, Option<String>) {
        let safe_id = safe_ref_name(id);
        let record_path = data_dir
            .join("inspire")
            .join("records")
            .join(format!("{safe_id}.json"));
        let strips_dir = data_dir.join("inspire").join("strips").join(&safe_id);
        let key_strips_dir = key
            .map(safe_ref_name)
            .filter(|k| k != &safe_id)
            .map(|k| data_dir.join("inspire").join("strips").join(k));

        let record_stamp = file_stamp(&record_path);
        let strips_dir_mtime = dir_mtime(&strips_dir);
        let key_strips_dir_mtime = key_strips_dir.as_deref().and_then(dir_mtime);

        if let Some(hit) = self.refs.iter().find(|entry| {
            entry.id == id
                && entry.record_stamp == record_stamp
                && entry.strips_dir_mtime == strips_dir_mtime
                && entry.key_strips_dir_mtime == key_strips_dir_mtime
                && entry
                    .strip_path
                    .as_deref()
                    .is_none_or(|p| Path::new(p).is_file())
        }) {
            return (hit.title.clone(), hit.strip_path.clone());
        }

        let (title, strip_path) = parse_ref_title_and_strip(
            data_dir,
            &record_path,
            &strips_dir,
            key_strips_dir.as_deref(),
            #[cfg(test)]
            &mut self.record_parses,
        );

        self.refs.retain(|e| e.id != id);
        self.refs.push_back(CachedStudyingRef {
            id: id.to_string(),
            record_stamp,
            strips_dir_mtime,
            key_strips_dir_mtime,
            title: title.clone(),
            strip_path: strip_path.clone(),
        });
        while self.refs.len() > MAX_STUDYING_REF_CACHE {
            self.refs.pop_front();
        }
        (title, strip_path)
    }

    fn sound_marks_for(
        &mut self,
        data_dir: &Path,
        project: &str,
        sound_ids: &[String],
    ) -> Vec<(bool, Option<bool>)> {
        if sound_ids.is_empty() {
            return Vec::new();
        }
        let taste_stamp = file_stamp(&data_dir.join("sound-taste.json"));
        let sounds_dir = data_dir.join("inspire").join("sounds");
        let record_stamps: Vec<Option<FileStamp>> = sound_ids
            .iter()
            .map(|id| {
                let stem = id.strip_prefix("yt:").unwrap_or(id);
                let safe = safe_ref_name(stem);
                file_stamp(&sounds_dir.join(format!("{safe}.json")))
            })
            .collect();
        if let Some(cached) = &self.sound_marks
            && cached.project == project
            && cached.sound_ids == sound_ids
            && cached.taste_stamp == taste_stamp
            && cached.record_stamps == record_stamps
        {
            return cached.marks.clone();
        }
        let marks = cecil_agent::inspire::sound_marks(data_dir, project, sound_ids);
        self.sound_marks = Some(CachedSoundMarks {
            project: project.to_string(),
            sound_ids: sound_ids.to_vec(),
            taste_stamp,
            record_stamps,
            marks: marks.clone(),
        });
        marks
    }
}

fn safe_ref_name(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

fn is_strip_image_path(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    matches!(ext.as_deref(), Some("jpg" | "jpeg" | "png" | "webp"))
}

fn first_strip_in_dir(canon_data_dir: &Path, dir: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_strip_image_path(p))
        .filter_map(|p| canonical_file_within(canon_data_dir, &p))
        .collect();
    files.sort();
    files.into_iter().next()
}

fn has_parent_dir_component(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
}

fn validated_strip_path(canon_data_dir: &Path, candidate: &Path) -> Option<PathBuf> {
    if !is_strip_image_path(candidate) {
        return None;
    }
    let canon = canonical_file_within(canon_data_dir, candidate)?;
    is_strip_image_path(&canon).then_some(canon)
}

fn resolve_strip_candidate(
    data_dir: &Path,
    canon_data_dir: &Path,
    strips_dir: &Path,
    raw_file: &str,
) -> Option<PathBuf> {
    let trimmed = raw_file.trim();
    if trimmed.is_empty() {
        return None;
    }
    let direct = PathBuf::from(trimmed);
    if direct.is_absolute() {
        if let Some(valid) = validated_strip_path(canon_data_dir, &direct) {
            return Some(valid);
        }
        // Relocated data_dir fallback: look up only the file's basename inside `strips_dir`.
        if let Some(file_name) = direct.file_name() {
            return validated_strip_path(canon_data_dir, &strips_dir.join(file_name));
        }
        return None;
    }
    if has_parent_dir_component(&direct) {
        return None;
    }
    if let Some(valid) = validated_strip_path(canon_data_dir, &data_dir.join(&direct)) {
        return Some(valid);
    }
    if let Some(valid) = validated_strip_path(canon_data_dir, &strips_dir.join(&direct)) {
        return Some(valid);
    }
    direct
        .file_name()
        .and_then(|name| validated_strip_path(canon_data_dir, &strips_dir.join(name)))
}

fn parse_ref_title_and_strip(
    data_dir: &Path,
    record_path: &Path,
    strips_dir: &Path,
    key_strips_dir: Option<&Path>,
    #[cfg(test)] record_parses: &mut usize,
) -> (Option<String>, Option<String>) {
    #[derive(Deserialize)]
    struct MinimalStrip {
        #[serde(default)]
        file: String,
    }
    #[derive(Deserialize)]
    struct MinimalRefRecord {
        #[serde(default)]
        title: String,
        #[serde(default)]
        strips: Vec<MinimalStrip>,
    }

    let canon_data_dir = canonical_dir_outside_guarded(data_dir);
    let mut title = None;
    let mut strip = None;

    if let Ok(bytes) = fs::read(record_path) {
        #[cfg(test)]
        {
            *record_parses += 1;
        }
        if let Ok(rec) = serde_json::from_slice::<MinimalRefRecord>(&bytes) {
            let trimmed = rec.title.trim();
            if !trimmed.is_empty() {
                title = Some(trimmed.to_string());
            }
            if let Some(ref canon_root) = canon_data_dir {
                strip = rec.strips.iter().find_map(|s| {
                    resolve_strip_candidate(data_dir, canon_root, strips_dir, &s.file)
                });
            }
        }
    }

    if strip.is_none()
        && let Some(ref canon_root) = canon_data_dir
    {
        strip = first_strip_in_dir(canon_root, strips_dir)
            .or_else(|| key_strips_dir.and_then(|d| first_strip_in_dir(canon_root, d)));
    }

    (title, strip.map(|p| p.display().to_string()))
}

/// Maximum other projects whose waiting questions are remembered (cleared when full).
const MAX_ELSEWHERE_ENTRIES: usize = 256;

/// The most renders remembered as started in the window.
const MAX_ASKED_RENDERS: usize = 16;

/// The longest a notification waits for its picture.
const NOTICE_PICTURE_WAIT: Duration = Duration::from_secs(4);

impl BridgeRuntimeState {
    /// Remembers whether `project_id`'s note found its agent app, for the Notes panel's row.
    fn note_agent_start(&mut self, project_id: &str, start: &AgentStart) {
        match start {
            AgentStart::Missing(label) => {
                if self.agent_missing.len() >= MAX_ELSEWHERE_ENTRIES {
                    self.agent_missing.clear();
                }
                self.agent_missing
                    .insert(project_id.to_string(), label.clone());
            }
            AgentStart::Started(_) | AgentStart::Outside(_) | AgentStart::Off => {
                self.agent_missing.remove(project_id);
            }
        }
    }

    fn new() -> Self {
        Self {
            held_message: None,
            elsewhere_needs: HashMap::new(),
            dismissed_needs: None,
            notices: Notices::default(),
            notice_outbox: NoticeChange::default(),
            notice_asked_at: None,
            asked_renders: VecDeque::new(),
            agent_missing: HashMap::new(),
            asking_models: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            settings_rev: 0,
            check_cache: VecDeque::new(),
            check_worker: None,
            cmd_tx: None,
            spoken_cache: VecDeque::new(),
            before_build: None,
            agent_leaves: None,
            places: Default::default(),
            asked_film: None,
            project_meta_cache: HashMap::new(),
            storage_cache: None,
            storage_dirty: true,
            session_share_urls: HashMap::new(),
            last_created_share_url: None,
            active_stage_theme_id: None,
            updater: None,
            links: None,
            mods_watch: None,
            usage_watch: None,
            desk_files: Default::default(),
            desk_seen: Default::default(),
            desk_sound_peaks: Default::default(),
            desk_peaks_worker: None,
            drawing_folder: None,
            studying_cache: Default::default(),
        }
    }

    fn mark_storage_dirty(&mut self) {
        self.storage_dirty = true;
    }

    fn storage_snapshot(&mut self, data_dir: &Path) -> CachedStorageSnapshot {
        let fresh = self
            .storage_cache
            .as_ref()
            .filter(|c| !self.storage_dirty && c.measured_at.elapsed() < STORAGE_SCAN_TTL);
        if let Some(cached) = fresh {
            return cached.clone();
        }
        let snap = CachedStorageSnapshot {
            measured_at: Instant::now(),
            storage_bytes: directory_size_bytes(data_dir),
            caches: CachePruner::new(data_dir).sizes(),
            installed_stage_packs: scan_installed_stage_packs(data_dir),
            ffmpeg_ok: media_tool_ready("ffmpeg"),
            ffprobe_ok: media_tool_ready("ffprobe"),
            gifski_ok: command_exists_in_path("gifski"),
        };
        self.storage_cache = Some(snap.clone());
        self.storage_dirty = false;
        snap
    }

    fn get_cached_project_dims(
        &self,
        project_id: &str,
        rev: u64,
    ) -> Option<&CachedProjectDimensions> {
        self.project_meta_cache
            .get(project_id)
            .filter(|entry| entry.rev == rev)
    }

    fn insert_cached_project_dims(&mut self, project_id: String, dims: CachedProjectDimensions) {
        if self.project_meta_cache.len() >= MAX_PROJECT_META_CACHE_ENTRIES
            && !self.project_meta_cache.contains_key(&project_id)
            && let Some(evict_key) = self.project_meta_cache.keys().next().cloned()
        {
            self.project_meta_cache.remove(&evict_key);
        }
        self.project_meta_cache.insert(project_id, dims);
    }

    /// The findings of this revision, once known. Asks for the check when nobody has.
    fn checks_of(&mut self, project_id: &str, rev: u64) -> Option<Vec<QualityCheck>> {
        let kept = self
            .check_cache
            .iter()
            .find(|((pid, r), _)| pid == project_id && *r == rev);
        if let Some((_, checks)) = kept {
            return checks.clone();
        }
        if let Some(worker) = &mut self.check_worker {
            worker.schedule(project_id, rev);
        }
        None
    }

    /// Keeps a finished check, so the next one may start.
    fn keep_checks(&mut self, checked: CheckedRevision) {
        if let Some(worker) = &mut self.check_worker {
            worker.running = false;
        }
        while self.check_cache.len() >= MAX_CHECK_CACHE_ENTRIES {
            self.check_cache.pop_front();
        }
        self.check_cache.push_back(checked);
    }

    fn get_cached_spoken(&self, project_id: &str, rev: u64) -> Option<Vec<SpokenLine>> {
        self.spoken_cache
            .iter()
            .find(|((pid, r), _)| pid == project_id && *r == rev)
            .map(|(_, lines)| lines.clone())
    }

    fn insert_cached_spoken(&mut self, project_id: String, rev: u64, lines: Vec<SpokenLine>) {
        self.spoken_cache
            .retain(|((pid, r), _)| !(pid == &project_id && *r == rev));
        while self.spoken_cache.len() >= MAX_CHECK_CACHE_ENTRIES {
            self.spoken_cache.pop_front();
        }
        self.spoken_cache.push_back(((project_id, rev), lines));
    }
}

/// The open video's spoken sentences for the voice lane, from its voices' kept transcripts.
fn spoken_lines(service: &AgentService, doc: &Document, brief: Option<&Value>) -> Vec<SpokenLine> {
    cecil_agent::voice_lane::spoken_sentences(service, doc, brief)
        .into_iter()
        .map(|s| SpokenLine {
            scene_id: s.scene_id,
            block: crate::lanes::LaneBlock {
                start: s.start,
                end: s.end,
                text: s.text,
                layer_id: s.layer_id,
            },
        })
        .collect()
}

impl LiveDesktopBridge {
    /// Starts the single background Tokio bridge task subscribed to both `UiCommand`s
    /// and live `AgentService::subscribe_events()`.
    pub fn start(service: Arc<AgentService>, rt: tokio::runtime::Handle) -> Self {
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<UiCommand>();
        let (notify_tx, _) = broadcast::channel::<()>(64);
        let event_queue: Arc<Mutex<VecDeque<LiveEvent>>> = Arc::new(Mutex::new(VecDeque::new()));

        let svc_bg = Arc::clone(&service);
        let queue_bg = Arc::clone(&event_queue);
        let notify_bg = notify_tx.clone();
        let rt_bg = rt.clone();
        let commands_back = cmd_tx.downgrade();

        rt.spawn(async move {
            svc_bg.app_seen(1);
            let mut agent_events = svc_bg.subscribe_events();
            let mut bridge_state = BridgeRuntimeState::new();
            let updater = start_updater(&svc_bg, &rt_bg, &queue_bg, &notify_bg);
            bridge_state.updater = Some(updater);
            let links = ConnectionWork::new(&svc_bg, &queue_bg, &notify_bg);
            rt_bg.spawn(links.clone().run(ConnectionJob::Launch));
            bridge_state.links = Some(links);
            bridge_state.cmd_tx = Some(commands_back);
            bridge_state.desk_peaks_worker =
                Some(DeskPeaksWorker::new(&svc_bg, &rt_bg, &queue_bg, &notify_bg));
            let (checks_done, mut checked) = mpsc::unbounded_channel();
            bridge_state.check_worker = Some(CheckWorker {
                service: Arc::clone(&svc_bg),
                rt: rt_bg.clone(),
                done: checks_done,
                running: false,
            });
            // The kept model lists, so the agent button names a chosen model before the menu
            // opens (one small file read; no agent app is asked here).
            let kept = ModelCache::load(&ModelCache::path_in(&svc_bg.config().data_dir));
            push_event(
                &queue_bg,
                &notify_bg,
                LiveEvent::AgentModels(model_lists(&kept)),
            );
            // What already waits when cecil opens is not told in a notification.
            let waiting = waiting_at_launch(&svc_bg, &mut bridge_state).await;
            bridge_state.notices.observe(
                &NoticeView {
                    projects: &[],
                    needs: &waiting,
                    crew: &[],
                    held: false,
                    open_project_id: "",
                },
                Instant::now(),
            );
            chat::carry_on_after_restart(&mut CommandCtx {
                service: &svc_bg,
                rt: &rt_bg,
                state: &mut bridge_state,
                queue: &queue_bg,
                notify: &notify_bg,
            })
            .await;

            loop {
                let quiet_at = bridge_state.notices.quiet_at();
                let leaves = bridge_state.agent_leaves;
                tokio::select! {
                    // Only while an agent has just stopped: an idle app sets no timer.
                    () = tokio::time::sleep_until(quiet_at.unwrap_or_else(Instant::now).into()),
                        if quiet_at.is_some() =>
                    {
                        let due = bridge_state.notices.due_quiet(Instant::now());
                        bridge_state.notice_outbox.post.extend(due);
                    }
                    // Once, when an agent that called lately has been silent for long.
                    () = tokio::time::sleep_until(leaves.unwrap_or_else(Instant::now).into()),
                        if leaves.is_some() =>
                    {
                        bridge_state.agent_leaves = None;
                        emit_full_sync(&svc_bg, &mut bridge_state, &queue_bg, &notify_bg).await;
                    }
                    // Only while macOS asks whether cecil may tell what already waits here.
                    () = tokio::time::sleep(NOTICE_PERMISSION_POLL),
                        if !bridge_state.notice_outbox.post.is_empty() => {}
                    // Only for a while after an agent named a folder for its drawings.
                    () = tokio::time::sleep(DRAWING_FOLDER_POLL),
                        if bridge_state.drawing_folder.is_some() =>
                    {
                        let watched = &mut bridge_state.drawing_folder;
                        watched.take_if(|folder| folder.rests());
                        if watched.as_ref().is_some_and(WatchedFolder::changed) {
                            emit_full_sync(&svc_bg, &mut bridge_state, &queue_bg, &notify_bg).await;
                        }
                    }
                    maybe_cmd = cmd_rx.recv() => {
                        let Some(cmd) = maybe_cmd else {
                            break;
                        };
                        // Kept on the heap: the command's calls run deep (renders, checks).
                        Box::pin(handle_ui_command(
                            &svc_bg,
                            &rt_bg,
                            cmd,
                            &mut bridge_state,
                            &queue_bg,
                            &notify_bg,
                        ))
                        .await;
                        // Drain self-emitted service events already accounted for by
                        // handle_ui_command's sync while forwarding any render updates.
                        while let Ok(ev) = agent_events.try_recv() {
                            song::tell_work(&ev, &queue_bg, &notify_bg);
                            forward_render_event(&ev, svc_bg.render_jobs(), &queue_bg, &notify_bg).await;
                            tell_export(&svc_bg, &mut bridge_state, &ev).await;
                        }
                    }
                    Some(revision) = checked.recv() => {
                        bridge_state.keep_checks(revision);
                        emit_full_sync(&svc_bg, &mut bridge_state, &queue_bg, &notify_bg).await;
                    }
                    event_res = agent_events.recv() => {
                        match event_res {
                            // It comes several times a second and changes nothing that is saved.
                            Ok(event) if song::tell_work(&event, &queue_bg, &notify_bg) => {}
                            Ok(event) => {
                                forward_render_event(&event, svc_bg.render_jobs(), &queue_bg, &notify_bg).await;
                                tell_export(&svc_bg, &mut bridge_state, &event).await;
                                // Coalesce bursts of simultaneous service events into one sync.
                                while let Ok(extra) = agent_events.try_recv() {
                                    song::tell_work(&extra, &queue_bg, &notify_bg);
                                    forward_render_event(&extra, svc_bg.render_jobs(), &queue_bg, &notify_bg).await;
                                    tell_export(&svc_bg, &mut bridge_state, &extra).await;
                                }
                                emit_full_sync(&svc_bg, &mut bridge_state, &queue_bg, &notify_bg)
                                    .await;
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => {
                                emit_full_sync(&svc_bg, &mut bridge_state, &queue_bg, &notify_bg)
                                    .await;
                            }
                            Err(broadcast::error::RecvError::Closed) => {
                                break;
                            }
                        }
                    }
                }
                send_notices(&svc_bg, &rt_bg, &mut bridge_state);
            }

            svc_bg.app_seen(-1);
        });

        Self {
            shot_painter: ShotPicturePainter::start(service.media()),
            service,
            rt,
            cmd_tx,
            event_rx: event_queue,
            notify_tx,
        }
    }

    /// Sends a `UiCommand` to the background Tokio bridge (non-blocking, safe on GPUI main thread).
    pub fn send(&self, cmd: UiCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    /// Carries out a click on a notification, with or without a window. `open` is called with a
    /// project id when cecil should come forward on that project: a click on the notification
    /// itself, an answer whose question no longer waits, and anything that did not work. The id
    /// is empty when the notification names no project.
    pub fn answer_notice(
        &self,
        answer: cecil_platform::notify::NotifyAnswer,
        open: impl FnOnce(String) + Send + 'static,
    ) {
        let service = Arc::clone(&self.service);
        let cmd_tx = self.cmd_tx.clone();
        let (rt, queue) = (self.rt.clone(), Arc::clone(&self.event_rx));
        let notify = self.notify_tx.clone();
        self.rt.spawn(async move {
            let Some(step) = crate::notices::read_answer(&answer) else {
                open(String::new());
                return;
            };
            let project_id = step.project_id().to_string();
            let done = match step {
                NoticeStep::Open { .. } => false,
                NoticeStep::Play { path, .. } => cecil_platform::open_file(&path).is_ok(),
                NoticeStep::ShowInFinder { path, .. } => {
                    cecil_platform::reveal_in_finder(&path).is_ok()
                }
                NoticeStep::Answer {
                    target,
                    kind,
                    choice_index,
                    approved,
                    note,
                } => {
                    let answered = Box::pin(answer_decision_live(
                        &service,
                        &target,
                        kind,
                        choice_index,
                        approved,
                        false,
                        note,
                    ))
                    .await;
                    if answered.is_ok() && kind == DecisionKind::Approval && approved == Some(true)
                    {
                        let _ = cmd_tx.send(UiCommand::KeepShareLinks);
                    }
                    if answered.is_ok()
                        && matches!(kind, DecisionKind::Stop | DecisionKind::RoughCut)
                    {
                        release_beside(&service, &rt, project_id.clone(), &queue, &notify);
                    }
                    answered.is_ok()
                }
            };
            if !done {
                open(project_id);
            }
        });
    }

    /// Asks for the picture of one video in the videos list. It runs beside the command
    /// queue, so a slow render never holds up a click; the answer is `LiveEvent::ListPoster`.
    /// The shell sends one request at a time, for videos on screen only.
    pub fn request_list_poster(&self, project_id: String, rev: u64) {
        let service = Arc::clone(&self.service);
        let queue = Arc::clone(&self.event_rx);
        let notify = self.notify_tx.clone();
        self.rt.spawn(async move {
            let path = cecil_agent::look::list_poster(&service, &project_id)
                .await
                .ok()
                .flatten();
            push_event(
                &queue,
                &notify,
                LiveEvent::ListPoster {
                    project_id,
                    rev,
                    path,
                },
            );
        });
    }

    /// Makes the small pictures `desk` asks for on one low-priority thread
    /// (`shot_pictures::ShotPictures::plan` starts one job at a time). Each
    /// `LiveEvent::ShotPictures` redraws the window, at most five times a second.
    pub fn request_shot_pictures(
        &self,
        document: Arc<Document>,
        desk: crate::shot_pictures::PictureDesk,
    ) {
        const REDRAW_EVERY: Duration = Duration::from_millis(200);
        let queue = Arc::clone(&self.event_rx);
        let notify = self.notify_tx.clone();
        let (asks, asked) = (desk.clone(), Arc::clone(&document));
        let answers = JobEnd {
            desk: desk.clone(),
            wake: Box::new(move || push_event(&queue, &notify, LiveEvent::ShotPictures)),
        };
        let shown = Arc::clone(&document);
        let mut told = Instant::now();
        self.shot_painter.paint(
            document,
            move || asks.next(&asked),
            move |ask, answer| {
                answers.desk.answer(&shown, ask, answer);
                if told.elapsed() >= REDRAW_EVERY {
                    told = Instant::now();
                    (answers.wake)();
                }
            },
        );
    }

    /// Makes the two pictures of what changed between the versions in `ask`, on the same thread as
    /// the shot pictures.
    pub fn request_change_pictures(
        &self,
        ask: crate::change_view::ChangeAsk,
        shows: cecil_agent::change_pictures::ChangeShown,
    ) {
        let service = Arc::clone(&self.service);
        let queue = Arc::clone(&self.event_rx);
        let notify = self.notify_tx.clone();
        let painter = self.shot_painter.clone();
        self.rt.spawn(async move {
            let version = async |rev| {
                let found = service
                    .store()
                    .get_project_revision(&ask.project_id, rev)
                    .await;
                found.ok().flatten().map(Arc::new)
            };
            // An old version that is not kept any more has no "before" to show.
            let (Some(before), Some(after)) =
                (version(ask.before_rev).await, version(ask.after_rev).await)
            else {
                let pairs = Vec::new();
                push_event(
                    &queue,
                    &notify,
                    LiveEvent::ChangePictures { ask, shows, pairs },
                );
                return;
            };
            painter.paint_change(before, after, shows, move |made| {
                let pairs = made.into_iter();
                let pairs = pairs.filter_map(crate::change_view::ChangePair::from_pictures);
                let pairs = pairs.collect();
                push_event(
                    &queue,
                    &notify,
                    LiveEvent::ChangePictures { ask, shows, pairs },
                );
            });
        });
    }

    /// Brings files into the open video's media, beside the command queue: a long clip that has
    /// to be converted never holds up a click.
    pub fn import_files(&self, paths: Vec<PathBuf>, wanted: FilesFor) {
        let service = Arc::clone(&self.service);
        let queue = Arc::clone(&self.event_rx);
        let notify = self.notify_tx.clone();
        let commands = self.cmd_tx.clone();
        self.rt.spawn(async move {
            let Some(project_id) = service.current_project().read() else {
                let text = "Create or open a video before adding files.".to_string();
                push_event(&queue, &notify, LiveEvent::ErrorFlash(text));
                return;
            };
            let added = add_files(&service, &project_id, &paths).await;
            let count = added.files.len();
            match wanted {
                _ if count == 0 => {}
                FilesFor::Media => {}
                FilesFor::AgentNow => {
                    // After the turn that runs now, or right away without one.
                    let _ = commands.send(UiCommand::QueueChat {
                        text: format!("Use these files in this video: {}", named(&added.files)),
                        frame_time: None,
                        range: None,
                        spot: None,
                    });
                }
                FilesFor::Question(target) => {
                    let _ = commands.send(UiCommand::GiveMaterial(target, added.files));
                }
                FilesFor::Message => {
                    let files = added.files;
                    push_event(
                        &queue,
                        &notify,
                        LiveEvent::MessageFiles { project_id, files },
                    );
                }
            }
            let event = match added.refusal {
                Some(refusal) => LiveEvent::ErrorFlash(refusal),
                None => LiveEvent::StatusFlash(match count {
                    1 => "Added 1 file.".to_string(),
                    n => format!("Added {n} files."),
                }),
            };
            push_event(&queue, &notify, event);
        });
    }

    /// Drains all pending `LiveEvent`s accumulated since the last UI wake.
    pub fn drain_events(&self) -> Vec<LiveEvent> {
        let Ok(mut guard) = self.event_rx.lock() else {
            return Vec::new();
        };
        guard.drain(..).collect()
    }

    /// Subscribes to zero-poll wake notifications fired whenever a `LiveEvent` is queued.
    pub fn subscribe_wake(&self) -> broadcast::Receiver<()> {
        self.notify_tx.subscribe()
    }

    /// Accesses the backing `AgentService`.
    pub fn service(&self) -> &Arc<AgentService> {
        &self.service
    }

    /// Accesses the Tokio runtime handle driving this bridge.
    pub fn runtime_handle(&self) -> &tokio::runtime::Handle {
        &self.rt
    }
}

/// Builds a genuinely clean, empty real `AppState` with zero seeded projects, zero fake
/// chat messages, and zero placeholder renders.
pub fn build_clean_empty_state(
    a11y: &DisplayAccessibilityState,
    theme_override: Option<ThemeMode>,
    storage_path: String,
) -> AppState {
    let theme_mode = theme_override.unwrap_or(if a11y.is_dark_appearance {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    });

    let theme_preference = match theme_override {
        Some(ThemeMode::Dark) => ThemePreference::Dark,
        Some(ThemeMode::Light) => ThemePreference::Light,
        None => ThemePreference::System,
    };

    let settings = SettingsState {
        theme_mode,
        theme_preference,
        reduce_motion: a11y.reduce_motion,
        reduce_transparency: a11y.reduce_transparency,
        increase_contrast: a11y.increase_contrast,
        storage_path,
        storage_used_label: "0 MB".to_string(),
        ..SettingsState::default()
    };

    AppState::fresh(settings)
}

/// Builds a complete live `WorkspaceSyncPayload` and optional active `Document` directly from
/// persisted `AgentService` / `cecil_store` state. Used both on desktop launch and live syncs.
pub async fn build_workspace_snapshot(
    service: &AgentService,
) -> (WorkspaceSyncPayload, Option<Document>) {
    let mut ephemeral = BridgeRuntimeState::new();
    build_workspace_snapshot_inner(service, &mut ephemeral).await
}

/// Maps a persisted `Document` + revision into `ProjectMeta`.
pub fn project_meta_from_document(doc: &Document, rev: u64) -> ProjectMeta {
    project_meta_for_scene(doc, rev, 0)
}

/// Like [`project_meta_from_document`], sized and timed by scene `scene_index`.
pub fn project_meta_for_scene(doc: &Document, rev: u64, scene_index: usize) -> ProjectMeta {
    let scene = doc.scenes.get(scene_index).or(doc.scenes.first());
    let width = scene
        .map(|s| s.width.round().max(1.0) as u32)
        .unwrap_or(1920);
    let height = scene
        .map(|s| s.height.round().max(1.0) as u32)
        .unwrap_or(1080);
    let duration_secs = scene.map(|s| s.duration.max(0.1)).unwrap_or(1.0);
    let fps = doc
        .fps
        .map(|f| f.as_f64().round().max(1.0) as u32)
        .unwrap_or(30);
    let aspect_label = format_aspect_label(width, height);

    ProjectMeta {
        id: doc.id.clone(),
        title: if doc.name.trim().is_empty() {
            "Untitled video".to_string()
        } else {
            doc.name.clone()
        },
        width,
        height,
        fps,
        duration_secs,
        rev,
        updated_label: "Just now".to_string(),
        aspect_label,
        trashed: false,
        folder: None,
        broken: false,
    }
}

/// Projects the first scene's layers from a `Document` into `TimelineLayer` rows.
pub fn timeline_layers_from_document(doc: &Document) -> Vec<TimelineLayer> {
    timeline_layers_for_scene(doc, 0)
}

/// Projects scene `scene_index`'s layers into `TimelineLayer` rows (none past the last scene).
pub fn timeline_layers_for_scene(doc: &Document, scene_index: usize) -> Vec<TimelineLayer> {
    let Some(scene) = doc.scenes.get(scene_index) else {
        return Vec::new();
    };
    let (scene_dur, board) = (scene.duration.max(0.1), doc.board.as_ref());
    scene
        .layers
        .iter()
        .enumerate()
        .map(|(idx, layer)| {
            let kind = match layer.layer_type {
                LayerType::Text => LayerKind::Text,
                LayerType::Video => LayerKind::Video,
                LayerType::Audio => LayerKind::Audio,
                LayerType::Script => {
                    if layer.src.ends_with(".riv") {
                        LayerKind::VectorRig
                    } else {
                        LayerKind::Scene3D
                    }
                }
                _ => LayerKind::Shape,
            };
            let (start_secs, end_secs) =
                cecil_agent::timeline_edit::layer_time_span(layer, scene_dur);
            TimelineLayer {
                id: layer.id.clone(),
                name: crate::lanes::layer_label(layer, idx + 1, board),
                kind,
                start_secs,
                end_secs,
                // What has no lane of its own is not picked: Delete would take it unseen.
                selected: idx == 0 && !crate::lanes::repeats_shot(layer, board, scene_dur),
                muted: !layer.visible,
                active_agent_index: None,
                changed: false,
                frame_box: layer_frame_box(layer, scene.width, scene.height),
            }
        })
        .collect()
}

/// A layer's saved box as fractions of its scene (left, top, width, height). Sound has no box,
/// and a grouped child is placed by its group, so neither gets one here.
fn layer_frame_box(layer: &cecil_schema::Layer, scene_w: f64, scene_h: f64) -> Option<[f32; 4]> {
    if layer.layer_type == LayerType::Audio
        || layer.parent_id.is_some()
        || scene_w <= 0.0
        || scene_h <= 0.0
        || layer.width <= 0.0
        || layer.height <= 0.0
    {
        return None;
    }
    let w = layer.width * layer.scale_x.abs();
    let h = layer.height * layer.scale_y.abs();
    // Scale grows the box around its middle.
    let left = layer.x + (layer.width - w) / 2.0;
    let top = layer.y + (layer.height - h) / 2.0;
    Some([
        (left / scene_w) as f32,
        (top / scene_h) as f32,
        (w / scene_w) as f32,
        (h / scene_h) as f32,
    ])
}

fn read_ui_prefs_file(data_dir: &Path) -> Option<UiPrefsFile> {
    let path = data_dir.join("agent").join("ui-prefs.json");
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Reads persisted light/dark theme override from `<data_dir>/agent/ui-prefs.json` if present.
pub fn read_persisted_theme_mode(data_dir: &Path) -> Option<ThemeMode> {
    let prefs = read_ui_prefs_file(data_dir)?;
    match prefs.theme.as_deref() {
        Some("light") => Some(ThemeMode::Light),
        Some("dark") => Some(ThemeMode::Dark),
        _ => None,
    }
}

pub fn read_persisted_theme_preference(data_dir: &Path) -> Option<ThemePreference> {
    let prefs = read_ui_prefs_file(data_dir)?;
    match prefs.theme_preference.as_deref().or(prefs.theme.as_deref()) {
        Some("light") => Some(ThemePreference::Light),
        Some("dark") => Some(ThemePreference::Dark),
        Some("system") => Some(ThemePreference::System),
        _ => None,
    }
}

fn read_persisted_stage_theme_id(data_dir: &Path) -> Option<String> {
    let prefs = read_ui_prefs_file(data_dir)?;
    prefs
        .active_stage_theme_id
        .filter(|id| !id.trim().is_empty())
}

/// The saved "Check automatically" switch for updates (on unless the person turned it off).
fn read_persisted_auto_check(data_dir: &Path) -> bool {
    read_ui_prefs_file(data_dir)
        .and_then(|prefs| prefs.auto_check_updates)
        .unwrap_or(true)
}

/// Tells the window when a shot pictures job is over, however it ended.
struct JobEnd {
    desk: crate::shot_pictures::PictureDesk,
    wake: Box<dyn Fn() + Send>,
}

impl Drop for JobEnd {
    fn drop(&mut self) {
        self.desk.job_ended();
        (self.wake)();
    }
}

fn push_event(
    queue: &Arc<Mutex<VecDeque<LiveEvent>>>,
    notify: &broadcast::Sender<()>,
    event: LiveEvent,
) {
    if let Ok(mut guard) = queue.lock() {
        while guard.len() >= MAX_QUEUED_EVENTS {
            guard.pop_front();
        }
        guard.push_back(event);
    }
    let _ = notify.send(());
}

/// What the files a person gives an open video are for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilesFor {
    /// Its media, and nothing else happens.
    Media,
    /// The agent is asked to use them, after what it does now.
    AgentNow,
    /// The message being written: they go to the agent with it.
    Message,
    /// The answer to a question about missing material.
    Question(DecisionTarget),
}

/// Files as an agent needs them: each name with its address in the media library.
pub(crate) fn named(files: &[MessageFile]) -> String {
    let files: Vec<String> = files
        .iter()
        .map(|file| format!("{} ({})", file.name, file.src))
        .collect();
    files.join(", ")
}

/// The message as the agent gets it: its words, then the files that go with it.
pub(crate) fn message_with_files(words: &str, files: &[MessageFile]) -> String {
    match (words.is_empty(), files.is_empty()) {
        (_, true) => words.to_string(),
        (true, false) => format!("Use these files in this video: {}", named(files)),
        (false, false) => format!("{words}\nAttached files: {}", named(files)),
    }
}

/// A message as people read it: its files by name, without their addresses (`named`).
pub(crate) fn without_addresses(text: &str) -> Cow<'_, str> {
    if !text.contains(" (/api/media/") {
        return Cow::Borrowed(text);
    }
    let mut shown = String::new();
    let mut rest = text;
    while let Some((before, address)) = rest.split_once(" (/api/media/") {
        let Some((id, after)) = address.split_once(')') else {
            break;
        };
        shown.push_str(before);
        if id.contains(char::is_whitespace) {
            shown.push_str(&format!(" (/api/media/{id})"));
        }
        rest = after;
    }
    Cow::Owned(shown + rest)
}

/// What became of files a person gave a video.
#[derive(Default)]
struct AddedFiles {
    files: Vec<MessageFile>,
    /// The files that could not be added and why, in one sentence.
    refusal: Option<String>,
}

async fn add_files(service: &AgentService, project_id: &str, paths: &[PathBuf]) -> AddedFiles {
    let mut added = AddedFiles::default();
    let mut refused = Vec::new();
    for path in paths {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        match import_for_project(service, path, None, Some(project_id.to_string())).await {
            Ok(made) => {
                added.files.push(MessageFile {
                    name: name.to_string(),
                    src: made.record.src.unwrap_or_default(),
                });
            }
            Err(error) => refused.push(format!("{name} was not added: {error}")),
        }
    }
    if !refused.is_empty() {
        added.refusal = Some(refused.join(" "));
    }
    added
}

fn desktop_caller(project_id: Option<String>) -> CallerContext {
    CallerContext {
        channel: "desktop".to_string(),
        agent_name: Some(THE_APP.to_string()),
        client: Some("cecil-app".to_string()),
        project_id,
        allow_held: true,
        force_stop: true,
        ..CallerContext::default()
    }
}

async fn emit_full_sync(
    service: &AgentService,
    bridge_state: &mut BridgeRuntimeState,
    queue: &Arc<Mutex<VecDeque<LiveEvent>>>,
    notify: &broadcast::Sender<()>,
) {
    let (state_patch, active_document) =
        Box::pin(build_workspace_snapshot_inner(service, bridge_state)).await;
    let change = bridge_state.notices.observe(
        &NoticeView {
            projects: &state_patch.projects,
            needs: &state_patch.needs_items,
            crew: &state_patch.crew,
            held: state_patch.held,
            open_project_id: state_patch
                .active_project
                .as_ref()
                .map_or("", |p| p.id.as_str()),
        },
        Instant::now(),
    );
    bridge_state.notice_outbox.post.extend(change.post);
    bridge_state.notice_outbox.answered.extend(change.answered);
    push_event(
        queue,
        notify,
        LiveEvent::WorkspaceSynced {
            state_patch,
            active_document,
        },
    );
}

/// How often the folder an agent draws into is looked at.
const DRAWING_FOLDER_POLL: Duration = Duration::from_secs(1);

/// Everything that waits for the person as cecil opens, in every project.
async fn waiting_at_launch(
    service: &AgentService,
    bridge_state: &mut BridgeRuntimeState,
) -> Vec<NeedsItem> {
    let projects = service.store().list_projects().await.unwrap_or_default();
    let mut out = pending_approvals(service, None);
    for project in &projects {
        let path = service.agent_state().state_file_path(&project.id);
        out.extend(bridge_state.elsewhere_needs(&path, &project.id));
    }
    // What the open video also lists: material an agent asked for and edits it may not make.
    let open_id = service
        .current_project()
        .read()
        .or_else(|| projects.first().map(|p| p.id.clone()));
    if let Some(pid) = open_id
        && let Ok(state) = service.agent_state().read(&pid).await
    {
        out.extend(notes_needs(&pid, &project_notes_view(&state, &[])));
    }
    let dismissed = bridge_state.dismissed_needs(&service.config().data_dir);
    if !dismissed.is_empty() {
        out.retain(|need| !dismissed.contains(&need.target()));
    }
    out
}

/// Posts what the last command or event brought and takes answered questions away. Nothing is
/// posted with its setting off, without macOS's permission, or while cecil is the front app.
const NOTICE_PERMISSION_POLL: Duration = Duration::from_secs(1);
/// How long a notice waits for the person to answer macOS.
const NOTICE_WAITS: Duration = Duration::from_secs(300);

fn send_notices(
    service: &Arc<AgentService>,
    rt: &tokio::runtime::Handle,
    bridge_state: &mut BridgeRuntimeState,
) {
    use cecil_platform::notify;
    let mut out = std::mem::take(&mut bridge_state.notice_outbox);
    notify::withdraw_notifications(&out.answered);
    if out.post.is_empty() {
        return;
    }
    let wanted = service.dashboard_state().settings().notify;
    out.post
        .retain(|notice| notice_wanted(notice.kind, &wanted));
    if out.post.is_empty() {
        return;
    }
    // The first thing worth telling is when macOS asks the person whether cecil may; what is to
    // be told waits here for the answer.
    let permission = notify::notification_permission();
    if out.waits_for(permission) {
        let asked = bridge_state.notice_asked_at;
        if permission == notify::NotifyPermission::NotAsked && asked.is_none() {
            notify::request_notifications();
        }
        let asked = *bridge_state
            .notice_asked_at
            .get_or_insert_with(Instant::now);
        if asked.elapsed() < NOTICE_WAITS {
            bridge_state.notice_outbox.post = out.post;
        }
        return;
    }
    bridge_state.notice_asked_at = None;
    if !notify::can_notify() {
        return;
    }
    let service = Arc::clone(service);
    rt.spawn(async move {
        for mut notice in out.post {
            // The film as the videos list shows it: kept per revision, so mostly a file lookup.
            if notice.kind != notify::NotifyKind::Quiet
                && let Some(source) = NoticeSource::read(&notice.source)
            {
                let poster = cecil_agent::look::list_poster(&service, source.project_id());
                notice.picture = tokio::time::timeout(NOTICE_PICTURE_WAIT, poster)
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .flatten();
            }
            notify::post_notification(notice);
        }
    });
}

/// Questions, saved films and failed renders follow one switch, on unless the person turned it
/// off. A finished agent that needs nothing has its own.
fn notice_wanted(
    kind: cecil_platform::notify::NotifyKind,
    wanted: &cecil_schema::NotifySettings,
) -> bool {
    match kind {
        cecil_platform::notify::NotifyKind::Quiet => wanted.quiet,
        _ => wanted.needs_you,
    }
}

/// Queues the notification a finished or failed render brings, if it is one the person waits for.
async fn tell_export(service: &AgentService, bridge_state: &mut BridgeRuntimeState, event: &Value) {
    let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
    if !matches!(kind, "render_completed" | "render_failed") {
        return;
    }
    let text = |key: &str| event.get(key).and_then(Value::as_str).unwrap_or("");
    let (job_id, project_id) = (text("jobId"), text("projectId"));
    let asked_here = bridge_state.asked_renders.iter().any(|id| id == job_id);
    let job = service.render_jobs().read().await.get(job_id).cloned();
    let project = service
        .store()
        .get_project_readonly(project_id)
        .await
        .ok()
        .flatten();
    let name = project.as_ref().map_or("", |p| p.document.name.as_str());
    let renders_dir = CachePruner::new(&service.config().data_dir).renders_dir();
    let notice = export_notice(event, job.as_ref(), name, &renders_dir, asked_here);
    bridge_state.notice_outbox.post.extend(notice);
}

/// The notification of a render that ended. An agent's own draft tells nothing: only a final
/// render, one saved outside cecil's renders folder, and one the person started count.
fn export_notice(
    event: &Value,
    job: Option<&Value>,
    project: &str,
    renders_dir: &Path,
    asked_here: bool,
) -> Option<cecil_platform::notify::Notification> {
    let text = |from: &Value, key: &str| {
        from.get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let project_id = text(event, "projectId");
    let job = job.unwrap_or(&Value::Null);
    if job.get("previewFast").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let mut path = PathBuf::from(text(event, "outputPath"));
    if path.as_os_str().is_empty() {
        path = PathBuf::from(text(job, "outputPath"));
    }
    let outside = !path.as_os_str().is_empty() && !path.starts_with(renders_dir);
    if !(asked_here || outside || text(job, "quality") == "final") {
        return None;
    }
    if text(event, "type") == "render_failed" {
        let error = text(event, "error");
        return Some(crate::notices::failed_notice(&project_id, project, &error));
    }
    if path.as_os_str().is_empty() {
        return None;
    }
    let folder = path
        .parent()
        .filter(|_| outside)
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned());
    let secs = event
        .get("durationSecs")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    Some(crate::notices::saved_notice(
        &project_id,
        project,
        &path,
        folder.as_deref(),
        secs,
    ))
}

fn event_words(event: &Value, key: &str) -> String {
    let words = event.get(key).and_then(Value::as_str);
    words.unwrap_or_default().to_string()
}

/// What one command of the window works with.
struct CommandCtx<'a> {
    service: &'a AgentService,
    rt: &'a tokio::runtime::Handle,
    state: &'a mut BridgeRuntimeState,
    queue: &'a Arc<Mutex<VecDeque<LiveEvent>>>,
    notify: &'a broadcast::Sender<()>,
}

impl CommandCtx<'_> {
    /// Sends the window everything as it is now.
    async fn sync(&mut self) {
        emit_full_sync(self.service, self.state, self.queue, self.notify).await;
    }

    fn tell(&self, event: LiveEvent) {
        push_event(self.queue, self.notify, event);
    }

    fn say(&self, text: String) {
        self.tell(LiveEvent::StatusFlash(text));
    }

    fn fail(&self, text: String) {
        self.tell(LiveEvent::ErrorFlash(text));
    }
}

/// Hands each command to its topic. One that takes long runs beside the bridge there, so it never
/// holds up the next click.
async fn handle_ui_command(
    service: &AgentService,
    rt: &tokio::runtime::Handle,
    cmd: UiCommand,
    bridge_state: &mut BridgeRuntimeState,
    queue: &Arc<Mutex<VecDeque<LiveEvent>>>,
    notify: &broadcast::Sender<()>,
) {
    let mut ctx = CommandCtx {
        service,
        rt,
        state: bridge_state,
        queue,
        notify,
    };
    match cmd {
        UiCommand::CreateProject {
            prompt,
            aspect_label,
            fps,
            starter,
            attachments,
        } => projects::create(&mut ctx, prompt, aspect_label, fps, starter, attachments).await,
        UiCommand::OpenProject { project_id } => projects::open(&mut ctx, project_id).await,
        UiCommand::DuplicateProject { project_id } => {
            projects::duplicate(&mut ctx, project_id).await
        }
        UiCommand::TrashProject { project_id } => projects::trash(&mut ctx, project_id).await,
        UiCommand::DeleteProjectForever { project_id } => {
            projects::delete_forever(&mut ctx, project_id).await
        }
        UiCommand::RestoreProject { project_id } => projects::restore(&mut ctx, project_id).await,

        UiCommand::SendChat { text, frame_time } => {
            let message = Outgoing {
                text: &text,
                frame_time,
                ..Outgoing::default()
            };
            chat::send(&mut ctx, message).await;
        }
        UiCommand::SendRangeMessage { text, start, end } => {
            let message = Outgoing {
                text: &text,
                range: Some((start, end)),
                ..Outgoing::default()
            };
            chat::send(&mut ctx, message).await;
        }
        UiCommand::SendSpotMessage { text, time, x, y } => {
            let message = Outgoing {
                text: &text,
                frame_time: Some(time),
                spot: Some((x, y)),
                ..Outgoing::default()
            };
            chat::send(&mut ctx, message).await;
        }
        UiCommand::SteerChat {
            text,
            frame_time,
            range,
            spot,
            go_on,
        } => {
            let message = Outgoing {
                text: &text,
                frame_time,
                range,
                spot,
                steer: true,
                go_on,
                ..Outgoing::default()
            };
            chat::send(&mut ctx, message).await;
        }
        UiCommand::QueueChat {
            text,
            frame_time,
            range,
            spot,
        } => {
            let message = Outgoing {
                text: &text,
                frame_time,
                range,
                spot,
                ..Outgoing::default()
            };
            chat::queue(&mut ctx, message).await;
        }
        UiCommand::SendQueuedChatNow { queued_id } => {
            waiting::send_queued_now(&mut ctx, queued_id).await
        }
        UiCommand::RemoveQueuedChat { queued_id } => {
            waiting::remove_queued(&mut ctx, queued_id).await
        }
        UiCommand::HoldQueuedChat { queued_id } => waiting::hold_queued(&mut ctx, &queued_id).await,
        UiCommand::ReleaseQueuedChat { text } => waiting::release_queued(&mut ctx, text).await,
        UiCommand::MoveQueuedChat { queued_id, to } => {
            waiting::move_queued(&mut ctx, &queued_id, to).await
        }
        UiCommand::RetryAgent => chat::retry_agent(&mut ctx).await,
        UiCommand::RewindChat { message_id, scope } => {
            chat::rewind(&mut ctx, &message_id, scope).await
        }
        UiCommand::StopAgent => chat::stop_agent(&mut ctx).await,
        UiCommand::StopHelper(agent) => chat::stop_helper(&mut ctx, &agent).await,
        UiCommand::TellHelper(note) => Box::pin(helper_message::tell(&mut ctx, &note)).await,
        UiCommand::SideChat(command) => side_chat::run(&mut ctx, command).await,
        UiCommand::WriteBack { question, text } => {
            Box::pin(chat::write_back(&mut ctx, &question, &text)).await;
        }
        UiCommand::SwitchChatModel {
            provider,
            model,
            effort,
            reset_session,
            stop_active,
        } => {
            chat::switch_model(
                &mut ctx,
                provider,
                model,
                effort,
                reset_session,
                stop_active,
            )
            .await
        }

        UiCommand::ApprovePlan => decisions::approve_plan(&mut ctx).await,
        UiCommand::UseAnswers { target, picks } => {
            quick_answers::use_several(&mut ctx, target, picks).await;
        }
        UiCommand::GiveMaterial(target, files) => material::give(&mut ctx, target, files).await,
        UiCommand::AskAgain(target) => quick_answers::ask_again(&mut ctx, target).await,
        UiCommand::AnswerDecision {
            target,
            kind,
            choice_index,
            approved,
            always,
            note,
        } => {
            let answer = AnswerWork {
                target,
                kind,
                choice_index,
                approved,
                always,
                note,
            };
            decisions::answer(&mut ctx, answer).await;
        }
        UiCommand::SetApprovalMode { mode, project_id } => {
            decisions::set_mode(&mut ctx, mode, project_id).await
        }
        UiCommand::SetThreeStops { stops, project_id } => {
            board_screen::set_stops(&mut ctx, stops, project_id).await
        }
        UiCommand::Board {
            project_id,
            shot,
            work,
        } => board_screen::work(&mut ctx, project_id, shot, work).await,

        UiCommand::AskUndo => undo_words::ask(&mut ctx).await,
        UiCommand::UndoLastEdit => timeline::undo(&mut ctx, None).await,
        UiCommand::RevertTurn { turn_id } => timeline::undo(&mut ctx, Some(turn_id)).await,
        UiCommand::RedoLastEdit => timeline::redo(&mut ctx).await,
        UiCommand::TimelineEdit(op) => timeline::edit(&mut ctx, op).await,

        UiCommand::ToggleHold { held } => notes::toggle_hold(&mut ctx, held).await,
        UiCommand::HoldWithMessage { note } => notes::hold_with_message(&mut ctx, note).await,
        UiCommand::NoteAction { action } => notes::act_on_note(&mut ctx, action).await,
        UiCommand::MarkSound { id, used } => notes::mark_sound(&mut ctx, id, used).await,
        UiCommand::MarkReaction {
            time_secs,
            kind,
            playing,
            scene_id,
        } => notes::mark_reaction(&mut ctx, time_secs, kind, playing, scene_id).await,
        UiCommand::LogViewing {
            project_id,
            entries,
        } => notes::log_viewing(&mut ctx, project_id, entries).await,

        UiCommand::StartRender { choice, out } => start_render(&mut ctx, choice, out).await,
        UiCommand::CancelRender { job_id, project_id } => {
            cancel_render(&mut ctx, job_id, project_id).await
        }

        UiCommand::StopRecording => recorder::stop(&mut ctx).await,
        UiCommand::ProbeRecorder => recorder::probe(&mut ctx).await,
        UiCommand::StartRecording {
            target,
            audio,
            mic,
            name,
        } => recorder::start(&mut ctx, target, audio, mic, name).await,
        UiCommand::PauseResumeRecording { pause } => {
            recorder::pause_or_resume(&mut ctx, pause).await
        }
        UiCommand::MarkRecording { label } => recorder::mark(&mut ctx, label).await,
        UiCommand::DismissLastRecording => recorder::dismiss_last(&mut ctx).await,

        UiCommand::CreateShare { role, label } => shares::create(&mut ctx, role, label).await,
        UiCommand::RevokeShare { share_id } => shares::revoke(&mut ctx, share_id).await,
        UiCommand::KeepShareLinks => shares::keep_allowed(&mut ctx).await,

        UiCommand::SaveAppearance {
            theme_mode,
            stage_theme_id,
            dock_layout,
            scrim_pct,
        } => {
            settings::save_appearance(&mut ctx, theme_mode, stage_theme_id, dock_layout, scrim_pct)
                .await
        }
        UiCommand::SaveSettings { settings, rev } => settings::save(&mut ctx, settings, rev).await,
        UiCommand::MarkWhatsNewSeen(id) => settings::mark_whats_new_seen(&mut ctx, id),
        UiCommand::SavePanelSizes(sizes) => settings::keep_panel_sizes(&mut ctx, sizes),
        UiCommand::KeepPlace(video) => {
            if let Err(err) = save_place(&ctx.service.config().data_dir, video) {
                ctx.fail(err);
            }
        }
        UiCommand::KeepSeen(video, seen) => {
            if let Err(err) = save_seen_version(&ctx.service.config().data_dir, video, seen) {
                ctx.fail(err);
            }
        }
        UiCommand::SavePermissionsPrefs(perms) => settings::keep_permissions_prefs(&mut ctx, perms),
        UiCommand::DismissNeedsItem(target) => settings::dismiss_need(&mut ctx, target).await,
        UiCommand::RefreshAgentModels => settings::refresh_agent_models(&mut ctx).await,

        UiCommand::InstallStageThemeFolder { path } => {
            stage_packs::install_folder(&mut ctx, path).await
        }
        UiCommand::UninstallStageTheme { id } => stage_packs::uninstall(&mut ctx, id).await,
        UiCommand::InstallCuratedStageTheme { id, repo, path } => {
            stage_packs::install_curated(&ctx, id, repo, path)
        }

        UiCommand::ClearCacheTarget { target } => storage::clear_one(&mut ctx, target).await,
        UiCommand::ClearCaches => storage::clear_all(&mut ctx).await,
        UiCommand::RevealInFinder { path } => storage::reveal(&mut ctx, path),

        UiCommand::CheckForUpdates => updates::check(&mut ctx).await,
        UiCommand::DownloadUpdate => updates::download(&mut ctx).await,
        UiCommand::RestartToUpdate => updates::restart(&mut ctx),

        UiCommand::ReadConnections => connections::run(&ctx, ConnectionJob::Read),
        UiCommand::ConnectAgent(client) => connections::run(&ctx, ConnectionJob::Connect(client)),
        UiCommand::InstallCommand => connections::run(&ctx, ConnectionJob::InstallCommand),
        UiCommand::ReadMods => mods::watch(&mut ctx),
        UiCommand::WatchUsage(ask) => usage::watch(&mut ctx, ask),
        UiCommand::InstallMod(key) => mods::install(&mut ctx, key),
        UiCommand::RemoveMod(key) => mods::remove(&mut ctx, key).await,
        UiCommand::RefreshAll => {
            ctx.state.mark_storage_dirty();
            ctx.sync().await;
        }
    }
}

/// The newest stop an agent opened with `notes {action:"stop"}` that nobody answered yet.
fn open_notes_stop(state: &AgentState) -> Option<&Value> {
    state
        .stops
        .iter()
        .rev()
        .find(|round| StopStatus::of(round) == Some(StopStatus::Open))
}

async fn build_workspace_snapshot_inner(
    service: &AgentService,
    bridge_state: &mut BridgeRuntimeState,
) -> (WorkspaceSyncPayload, Option<Document>) {
    let data_dir = &service.config().data_dir;
    let dash_settings = service.dashboard_state().settings();
    let hold_state = service.dashboard_state().hold();
    let persisted_theme_mode = read_persisted_theme_mode(data_dir);
    let persisted_theme_preference = read_persisted_theme_preference(data_dir);

    let active_summaries = service.store().list_projects().await.unwrap_or_default();
    let trashed_summaries = service
        .store()
        .list_trashed_projects()
        .await
        .unwrap_or_default();
    // Folder names: Home says which folder a video is kept in, and finds videos by it.
    let folders = service.store().list_folders().await.unwrap_or_default();
    let folder_name = |id: &Option<String>| -> Option<String> {
        let id = id.as_deref()?;
        folders.iter().find(|f| f.id == id).map(|f| f.name.clone())
    };

    let mut projects: Vec<ProjectMeta> =
        Vec::with_capacity(active_summaries.len() + trashed_summaries.len());
    for (idx, summary) in active_summaries.iter().enumerate() {
        let mut meta = ProjectMeta {
            id: summary.id.clone(),
            title: summary.name.clone(),
            width: 1920,
            height: 1080,
            fps: 30,
            duration_secs: 1.0,
            rev: summary.revision,
            updated_label: friendly_updated_label(&summary.updated_at, now_epoch_ms() / 1000),
            aspect_label: "16:9 1080p".to_string(),
            trashed: false,
            folder: folder_name(&summary.folder_id),
            broken: false,
        };
        if let Some(cached) = bridge_state.get_cached_project_dims(&summary.id, summary.revision) {
            meta.width = cached.width;
            meta.height = cached.height;
            meta.fps = cached.fps;
            meta.duration_secs = cached.duration_secs;
            meta.aspect_label = cached.aspect_label.clone();
        } else if idx < 24
            && let Ok(Some(stored)) = service.store().get_project(&summary.id).await
        {
            let doc_meta = project_meta_from_document(&stored.document, stored.revision);
            meta.width = doc_meta.width;
            meta.height = doc_meta.height;
            meta.fps = doc_meta.fps;
            meta.duration_secs = doc_meta.duration_secs;
            meta.aspect_label = doc_meta.aspect_label.clone();
            bridge_state.insert_cached_project_dims(
                summary.id.clone(),
                CachedProjectDimensions {
                    rev: stored.revision,
                    width: doc_meta.width,
                    height: doc_meta.height,
                    fps: doc_meta.fps,
                    duration_secs: doc_meta.duration_secs,
                    aspect_label: doc_meta.aspect_label,
                },
            );
        }
        projects.push(meta);
    }
    projects.extend(self::projects::broken_videos(service).await);
    for summary in &trashed_summaries {
        projects.push(ProjectMeta {
            id: summary.id.clone(),
            title: summary.name.clone(),
            rev: summary.revision,
            updated_label: friendly_updated_label(&summary.updated_at, now_epoch_ms() / 1000),
            trashed: true,
            folder: folder_name(&summary.folder_id),
            ..ProjectMeta::default()
        });
    }

    // Resolve the currently open active project (never auto-opening a trashed project).
    let current_id = service
        .current_project()
        .read()
        .filter(|id| active_summaries.iter().any(|p| p.id == *id))
        .or_else(|| active_summaries.first().map(|p| p.id.clone()));
    // The agent app the open video's last message did not find (shown until a turn starts).
    let missing_agent = current_id
        .as_ref()
        .and_then(|pid| bridge_state.agent_missing.get(pid).cloned());

    let mut active_doc: Option<Document> = None;
    let mut work_places = HashMap::new();
    let mut notes_on_the_way = HashMap::new();
    let mut active_chat_provider_sync: Option<String> = None;
    let mut active_chat_has_session_sync = false;
    let mut active_chat_message_count_sync = 0usize;
    let mut swarm_session_sync: Option<cecil_agent::swarm::SwarmSession> = None;
    let mut own_done = None;
    let mut active_project: Option<ProjectMeta> = None;
    let mut layers = Vec::new();
    let mut spoken: Vec<SpokenLine> = Vec::new();
    let mut scenes = Vec::new();
    let mut agent_next = None;
    let mut shows_next = None;
    let mut making = Vec::new();
    let mut stops_left = false;
    let mut brief_summary = String::new();
    let mut plan_steps = Vec::new();
    let mut chat_messages = Vec::new();
    let mut side_chats = Vec::new();
    let mut queued_messages = Vec::new();
    let mut activity_turns = Vec::new();
    let mut checks = None;
    let mut stops = Vec::new();
    let mut needs_items = Vec::new();
    let mut notes_view = NotesView::default();
    let mut stage_notes = Vec::new();
    let mut reactions = Vec::new();
    let mut viewer_comments = Vec::new();
    let mut media = Vec::new();
    let mut studying = StudyingView::default();
    let mut renders = Vec::new();
    let mut storyboard = Vec::new();
    let mut cuts = Vec::new();
    let mut decision = None;
    let mut film_stays = None;
    let mut share_links = Vec::new();
    let mut active_render: Option<ActiveRender> = None;
    let mut chat_working = false;
    let mut chat_headline: Option<String> = None;
    let mut work_started_at_ms: Option<i64> = None;
    let mut work_phase = String::new();
    let mut live_steps = Vec::new();
    let mut desk = Vec::new();
    let mut plan_progress = None;
    // cecil's own record of every call, whichever agent app made it (in memory, at most 48).
    let crew_snap = service.crew().snapshot();
    let helpers: HashMap<String, Option<String>> = (crew_snap.live.iter())
        .filter_map(|agent| {
            let (_, leader) = service.helper_at_work(&agent.agent_id)?;
            Some((agent.agent_id.clone(), leader))
        })
        .collect();
    let leaders: HashSet<String> = helpers.values().flatten().cloned().collect();

    if let Some(pid) = current_id
        && let Ok(Some(stored)) = service.store().get_project(&pid).await
    {
        let mut doc = stored.document;
        let rev = stored.revision;
        let meta = project_meta_from_document(&doc, rev);
        if let Some(existing) = projects.iter_mut().find(|p| p.id == meta.id) {
            existing.width = meta.width;
            existing.height = meta.height;
            existing.fps = meta.fps;
            existing.duration_secs = meta.duration_secs;
            existing.aspect_label = meta.aspect_label.clone();
            existing.rev = meta.rev;
        }
        layers = timeline_layers_from_document(&doc);
        scenes = scenes_from_document(&doc);
        cuts = cecil_agent::look::film_cuts(&doc);

        let agent_state = service.agent_state().read(&pid).await.unwrap_or_default();
        cecil_agent::left_tries::finish(service, &pid, &agent_state).await;
        if board_screen::turned_down(&agent_state) {
            doc.board = None;
        }
        notes_on_the_way = service.notes_on_the_way(&agent_state);
        work_places = bridge_state.places.follow(
            crew_snap.live.iter().chain(&crew_snap.left),
            &leaders,
            &pid,
            &doc,
            &agent_state.codes,
        );
        storyboard = storyboard_from_document(&doc);
        // The voice lane's sentences: kept transcripts, read once per revision.
        spoken = match bridge_state.get_cached_spoken(&pid, rev) {
            Some(cached) => cached,
            None => {
                let fresh = spoken_lines(service, &doc, agent_state.brief.as_ref());
                bridge_state.insert_cached_spoken(pid.clone(), rev, fresh.clone());
                fresh
            }
        };
        brief_summary = extract_brief_summary(&agent_state);
        plan_steps = extract_plan_steps(&agent_state);
        plan_progress = extract_plan_progress(&agent_state);
        activity_turns = project_activity_turns(&agent_state, &doc);
        stops = project_stops(&agent_state, &dash_settings);
        needs_items = project_needs_items(service, &pid, &agent_state);
        viewer_comments = project_viewer_comments(&agent_state);
        stage_notes = project_stage_notes(&agent_state, meta.width, meta.height);
        reactions = project_reaction_marks(&agent_state);
        studying = studying_view_cached(
            &mut bridge_state.studying_cache,
            data_dir,
            &pid,
            &agent_state,
        );

        let thread = service
            .chat()
            .thread_for_project(service, &pid)
            .await
            .ok()
            .flatten();
        if let Some(ref t) = thread {
            active_chat_provider_sync = Some(t.app.as_str().to_string());
            active_chat_has_session_sync = t.session.is_some();
            active_chat_message_count_sync = t.messages.len();
        }
        swarm_session_sync = service.old_teams().of(&pid);
        own_done = at_work::own_done(thread.as_ref());
        // An agent in a terminal says in its log when it is done.
        if thread.as_ref().is_none_or(|t| !t.state.is_alive()) {
            own_done = own_done.max(service.terminals_done(&pid));
        }
        if let Some(ref t) = thread
            && t.state.is_alive()
        {
            chat_working = true;
            work_started_at_ms = t
                .run_started_at_ms
                .or_else(|| last_user_at_ms(thread.as_ref()));
            let running_cecil = running_call_line(&crew_snap, &pid);
            let running_cecil_verb = running_call_verb(&crew_snap, &pid);
            // The running agent-app call in the agent's own words ("Look for the song"), else
            // the plain words for its tool.
            let running_said = t
                .live_tools
                .iter()
                .rev()
                .find(|tc| tc.status == "running" && !is_cecil_wrapper_tool(&tc.name))
                .and_then(|tc| tc.summary.clone())
                .filter(|said| !said.trim().is_empty());
            let active_provider_verb = t
                .active_tool
                .as_deref()
                .filter(|name| !is_cecil_wrapper_tool(name))
                .and_then(known_tool_words)
                .map(str::to_string);
            let active_provider = running_said.or_else(|| active_provider_verb.clone());
            // Keep the header status pill compact (verb only, <= 24 chars) so long tool reasons
            // never wrap `Edits` onto a second row and bounce the chat feed.
            work_phase = running_cecil_verb
                .or(active_provider_verb)
                .or_else(|| active_provider.as_deref().map(|s| truncate_line(s, 24)))
                .unwrap_or_else(|| match t.state {
                    ChatRunState::Starting => format!("Starting {}", t.app.label()),
                    _ => "Thinking".to_string(),
                });
            // Some agent apps name every cecil call alike ("call_mcp_tool"): cecil's own record of
            // the running call says which tool it is and why.
            chat_headline = running_cecil
                .or_else(|| active_provider.map(|words| format!("{words}...")))
                .or_else(|| {
                    (!t.streaming_words.trim().is_empty())
                        .then(|| truncate_line(&t.streaming_words, 96))
                })
                .or_else(|| match t.state {
                    ChatRunState::Starting => Some(format!("Starting {}...", t.app.label())),
                    _ => Some("Thinking...".to_string()),
                });
        }
        let agent_active_work = !hold_state.on
            && (chat_working
                || crew_snap.live.iter().any(|p| {
                    p.name != THE_APP
                        && p.project_id.as_deref() == Some(pid.as_str())
                        && (p.running > 0 || p.phase == "working")
                }));
        live_steps = live_work_steps(
            &crew_snap,
            thread.as_ref(),
            &pid,
            last_user_at_ms(thread.as_ref()),
        );
        append_soundtrack_steps(&mut live_steps, &agent_state, agent_active_work);

        let can_change = cecil_agent::quick_questions::can_change(&agent_state, &doc);
        chat_messages = project_chat_messages(
            thread.as_ref(),
            &agent_state,
            &crew_snap.calls,
            &pid,
            can_change,
        );
        side_chats = side_chat::views(service, &agent_state, &pid);
        queued_messages = waiting::views(thread.as_ref());
        notes_view = project_notes_view(&agent_state, &chat_messages);
        needs_items.extend(notes_needs(&pid, &notes_view));

        // Checked beside this task: the count joins the panel once it is known.
        checks = bridge_state.checks_of(&pid, rev);

        // Open decision priority: pending approval -> waiting stop -> waiting try round.
        decision = project_open_decision(service, &pid, &agent_state);
        film_stays =
            board_screen::film_stays(service, &mut bridge_state.before_build, &agent_state, &doc)
                .await;
        if film_stays.is_some() || stage_awaiting_visuals(&layers) {
            agent_next = board_screen::agent_next(&agent_state);
        }
        shows_next = cecil_agent::ideas_stop::shows_next(&agent_state, &dash_settings, &doc);
        // What the switch would still turn on, whether or not it is on now.
        let mut switched_on = dash_settings.clone();
        switched_on.three_stops = ThreeStops::On;
        stops_left =
            cecil_agent::ideas_stop::shows_next(&agent_state, &switched_on, &doc).is_some();

        // Media records used in this project.
        let media_records = service.media().read_all_records().unwrap_or_default();
        if stage_awaiting_visuals(&layers) {
            desk = desk_entries(
                bridge_state,
                &crew_snap,
                thread.as_ref(),
                &pid,
                &agent_state,
                agent_active_work,
                &studying,
                &media_records,
                service,
            );
        }
        bridge_state.drawing_folder = WatchedFolder::of(&agent_state);
        making = cecil_agent::making::works(service.media(), &media_records, &agent_state, &pid);
        media = project_media_items(media_records, &pid);
        // A check that points at a file says the file's name, not its internal address.
        if let Some(checks) = &mut checks
            && checks.iter().any(|c| c.detail.contains("/api/media/"))
        {
            let names: Vec<(String, String)> = media
                .iter()
                .map(|m| (m.id.clone(), m.name.clone()))
                .collect();
            for check in checks {
                check.detail = plain_check_detail(&check.detail, &names);
            }
        }

        // Render jobs for this project.
        let (job_records, running_render) =
            project_renders(service, &pid, &bridge_state.asked_renders).await;
        renders = job_records;
        active_render = running_render;

        // Share grants for this project.
        share_links =
            shares::project_share_links(service, &pid, &bridge_state.session_share_urls).await;

        active_project = Some(meta);
        active_doc = Some(doc);
    }

    // Questions waiting in the other projects: one stat each, a read only when a file changed.
    let open_id = active_project.as_ref().map(|p| p.id.as_str());
    let asked = pending_approvals(service, None);
    for summary in active_summaries
        .iter()
        .filter(|p| Some(p.id.as_str()) != open_id)
    {
        let path = service.agent_state().state_file_path(&summary.id);
        let waiting = asked
            .iter()
            .filter(|need| need.project_id == summary.id)
            .cloned()
            .chain(bridge_state.elsewhere_needs(&path, &summary.id));
        needs_items.extend(waiting.map(|need| NeedsItem {
            detail: summary.name.clone(),
            elsewhere: true,
            ..need
        }));
    }
    let dismissed = bridge_state.dismissed_needs(data_dir);
    if !dismissed.is_empty() {
        needs_items.retain(|need| !dismissed.contains(&need.target()));
    }

    let now_ms = i64::try_from(now_epoch_ms()).unwrap_or(i64::MAX);
    let agent_works_on = at_work::agent_works_on(&crew_snap.live, &projects, now_ms);
    bridge_state.agent_leaves = at_work::next_leaves(&crew_snap, now_ms);
    // Active crew presence across the workspace.
    let active_pid_ref = active_project.as_ref().map(|p| p.id.as_str());
    let crew_leaving = at_work::leaving_on(&crew_snap, active_pid_ref, &work_places, now_ms);
    let mut crew = at_work::crew_on(&crew_snap, active_pid_ref, own_done, &work_places, now_ms);
    for agent in &mut crew {
        agent.helper = helpers.contains_key(&agent.id);
        agent.leads = leaders.contains(&agent.id);
        agent.note = notes_on_the_way.remove(&agent.id);
    }

    // The parts of the open video each agent changed lately, and the first scene's lanes.
    let held_parts: Vec<HeldPart> = crew_snap
        .touched
        .iter()
        .filter(|part| active_pid_ref == Some(part.project_id.as_str()))
        .map(|part| HeldPart {
            holder: crew_snap
                .live
                .iter()
                .find(|p| p.agent_id == part.agent)
                .map(|p| p.name.clone())
                .unwrap_or_else(|| part.agent.clone()),
            key: part.key.clone(),
        })
        .collect();
    let lanes = active_doc
        .as_ref()
        .and_then(|doc| Some((doc.scenes.first()?, doc.board.as_ref())))
        .map(|(scene, board)| crate::lanes::build_lanes(scene, board, &spoken, &held_parts))
        .unwrap_or_default();

    let any_crew_working = crew.iter().any(|c| c.working);
    let working = chat_working || any_crew_working || active_render.is_some();
    let headline = if let Some(ref dec) = decision {
        dec.question.clone()
    } else if let Some(h) = chat_headline {
        h
    } else if let Some(ref r) = active_render {
        format!("Rendering {} ({}%)...", r.format_label, r.progress_pct)
    } else if hold_state.on {
        "On hold. Agent edits are paused.".to_string()
    } else if any_crew_working {
        crew.iter()
            .find(|c| c.working)
            .map(|c| format!("{}...", c.status))
            .unwrap_or_else(|| "Agent is working...".to_string())
    } else {
        "Ready when you are.".to_string()
    };

    let can_undo = active_project.as_ref().is_some_and(|p| p.rev > 1);
    if work_phase.is_empty() && any_crew_working {
        work_phase = crew
            .iter()
            .find(|c| c.working)
            .map(|c| c.status.clone())
            .unwrap_or_else(|| "Working".to_string());
    }
    let voice = VoiceState {
        working,
        headline,
        can_undo,
        inline_confirm_prompt: None,
        active_render,
        work_started_at_ms,
        work_phase,
    };

    let stop_enabled = |key: &str| {
        dash_settings
            .approvals
            .get(key)
            .copied()
            .unwrap_or(ApprovalPolicy::Ask)
            == ApprovalPolicy::Ask
    };

    let selected_agent_app = ProviderKind::parse(&dash_settings.agents.app)
        .map(|p| p.label().to_string())
        .unwrap_or_else(|| "Claude Code".to_string());
    let storage_snap = bridge_state.storage_snapshot(data_dir);
    let active_stage_theme_id = match dash_settings.appearance.stage_mode {
        SchemaStageMode::Pinned => dash_settings.appearance.pinned_stage_id.clone(),
        SchemaStageMode::Rotate | SchemaStageMode::Plain => bridge_state
            .active_stage_theme_id
            .clone()
            .or_else(|| read_persisted_stage_theme_id(data_dir))
            .unwrap_or_else(|| dash_settings.appearance.pinned_stage_id.clone()),
    };
    let mut synced_settings = build_synced_settings(
        &dash_settings,
        data_dir,
        &storage_snap,
        &active_stage_theme_id,
        persisted_theme_mode,
        persisted_theme_preference,
        &share_links,
    );
    synced_settings.auto_check_updates = read_persisted_auto_check(data_dir);
    if let Some(updater) = &bridge_state.updater {
        apply_update_state(&mut synced_settings, &updater.state());
    }

    let mut payload = WorkspaceSyncPayload {
        projects,
        active_project,
        filming: service.shoot_screen(),
        shoot_end: service.shoot_end(),
        layers,
        spoken,
        held_parts,
        lanes,
        scenes,
        agent_next,
        shows_next,
        making,
        stops_left,
        brief_summary,
        plan_steps,
        live_steps,
        desk,
        plan_progress,
        chat_messages,
        side_chats,
        queued_messages,
        activity_turns,
        crew,
        crew_leaving,
        checks,
        stops,
        needs_items,
        agent_works_on,
        notes_view,
        stage_notes,
        reactions,
        viewer_comments,
        media,
        studying,
        renders,
        storyboard,
        cuts,
        decision,
        agent_missing: missing_agent.filter(|_| !voice.working),
        voice,
        held: hold_state.on,
        recording_secs: service.recorder().active_seconds(),
        recording_snapshot: service.recorder().snapshot(),
        active_chat_provider: active_chat_provider_sync,
        active_chat_has_session: active_chat_has_session_sync,
        active_chat_message_count: active_chat_message_count_sync,
        swarm_session: swarm_session_sync,
        share_links,
        last_created_share_url: bridge_state.last_created_share_url.clone(),
        stage_theme_id: active_stage_theme_id,
        dock_layout: dock_layout_from_schema(dash_settings.appearance.dock_layout),
        scrim_pct: dash_settings.appearance.scrim_opacity.min(70) as u8,
        persisted_theme_mode,
        persisted_theme_preference,
        storage_path: data_dir.display().to_string(),
        storage_used_label: format_bytes(storage_snap.storage_bytes),
        stop_on_storyboard: stop_enabled("checkpoint-board"),
        stop_on_rough_cut: stop_enabled("checkpoint-rough"),
        stop_on_color: stop_enabled("checkpoint-color"),
        stop_on_sound: stop_enabled("checkpoint-sound"),
        selected_agent_app,
        synced_settings,
        approval_mode: dash_settings.approval_mode,
        three_stops: dash_settings.three_stops,
        board: None,
        settings_rev: bridge_state.settings_rev,
    };

    let asked = &mut bridge_state.asked_film;
    board_screen::show(service, &mut payload, &mut active_doc, asked, film_stays).await;
    (payload, active_doc)
}

async fn run_readonly_checks(
    service: &AgentService,
    project_id: &str,
) -> Option<Vec<QualityCheck>> {
    let caller = desktop_caller(Some(project_id.to_string()));
    // Only the findings are read here, and none of them needs the whole mix measured.
    let resp = handle_check(
        service,
        &json!({ "project": project_id, "pixels": false, "listen": false, "limit": 20 }),
        &caller,
    )
    .await
    .ok()?;
    let findings = resp.data.get("findings").and_then(Value::as_array)?;
    Some(checks_from_findings(findings))
}

/// The drawer's rows for a check's findings. The engine names each scene's finding on its own (an
/// agent needs each scene's ref), but a row names no scene: a project's format variants repeat
/// the same layers, so the same rule, words and time would show once per scene. Shown once.
fn checks_from_findings(findings: &[Value]) -> Vec<QualityCheck> {
    let mut seen: HashSet<(String, String, u64)> = HashSet::new();
    findings
        .iter()
        .filter(|f| {
            let text = |key: &str| f.get(key).and_then(Value::as_str).unwrap_or("").to_string();
            let at = f.get("at").and_then(Value::as_f64).unwrap_or(0.0);
            seen.insert((text("rule"), text("message"), at.to_bits()))
        })
        .enumerate()
        .map(|(idx, f)| {
            let severity = match f.get("severity").and_then(Value::as_str).unwrap_or("info") {
                "error" => CheckSeverity::Error,
                "warn" | "warning" => CheckSeverity::Warning,
                _ => CheckSeverity::Ok,
            };
            let rule = f.get("rule").and_then(Value::as_str).unwrap_or("check");
            let message = f.get("message").and_then(Value::as_str).unwrap_or("");
            let at = f.get("at").and_then(Value::as_f64).unwrap_or(0.0);
            QualityCheck {
                id: format!("chk-{idx}-{rule}"),
                severity,
                title: plain_rule_title(rule),
                detail: message.to_string(),
                frame_time_secs: at,
            }
        })
        .collect()
}

fn project_open_decision(
    service: &AgentService,
    project_id: &str,
    agent_state: &AgentState,
) -> Option<DecisionPayload> {
    // 1. Pending dashboard approval
    if let Some(approval) = service
        .dashboard_state()
        .approvals(Some(project_id))
        .into_iter()
        .find(|a| a.status == "pending")
    {
        return Some(DecisionPayload {
            kind: DecisionKind::Approval,
            target: DecisionTarget::new(project_id, approval.id.clone()),
            question: approval_question(&approval),
            context_detail: None,
            options: Vec::new(),
            watched_index: 0,
            span_start_secs: None,
            span_end_secs: None,
            message_text: String::new(),
            primary_label: if approval.all_kinds().iter().any(|k| k == EXPORT_ANYWAY) {
                crate::decision::EXPORT_ANYWAY
            } else {
                "Allow"
            }
            .to_string(),
            secondary_label: may_always_allow(&approval).then(|| "Always allow".to_string()),
            reject_label: Some("Deny".to_string()),
            film: film_ask(&approval),
            quick: Default::default(),
            mixes: Vec::new(),
        });
    }

    // 2. Waiting checkpoint stop (`stops::StopRecord` or `notes` open stop)
    if let Some(stop) = waiting_stop(agent_state) {
        let target = DecisionTarget::new(project_id, stop.id.clone());
        if stop.kind == StopKind::Rough {
            return Some(board_screen::rough_question(target, &stop.question));
        }
        return Some(DecisionPayload {
            kind: DecisionKind::Stop,
            target,
            question: stop_headline(stop.kind.as_str(), &stop.question),
            context_detail: stop_person_lines(&stop.question),
            options: Vec::new(),
            watched_index: 0,
            span_start_secs: None,
            span_end_secs: None,
            message_text: String::new(),
            primary_label: "Approve".to_string(),
            secondary_label: Some("Approve and send".to_string()),
            reject_label: Some("Redo".to_string()),
            film: None,
            quick: Default::default(),
            mixes: Vec::new(),
        });
    }
    if let Some(open_stop) = open_notes_stop(agent_state) {
        let reason = notes_stop_ask(open_stop);
        let kind_str = open_stop
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("checkpoint");
        return Some(DecisionPayload {
            kind: DecisionKind::Stop,
            target: DecisionTarget::new(project_id, value_id(open_stop)),
            question: stop_headline(kind_str, reason),
            context_detail: stop_person_lines(reason),
            options: Vec::new(),
            watched_index: 0,
            span_start_secs: None,
            span_end_secs: None,
            message_text: String::new(),
            primary_label: "Approve".to_string(),
            secondary_label: Some("Approve and send".to_string()),
            reject_label: Some("Redo".to_string()),
            film: None,
            quick: Default::default(),
            mixes: Vec::new(),
        });
    }

    if let Some(look) = board_screen::look_question(project_id, agent_state) {
        return Some(look);
    }

    // 3. Waiting try / sketch / question round
    if let Some(round) = cecil_agent::quick_questions::open_round(agent_state) {
        let one_picture = cecil_agent::same_picture::one_picture(round);
        let kind = match round.get("kind").and_then(Value::as_str).unwrap_or("try") {
            "question" => DecisionKind::TryQuestion,
            "variants" => DecisionKind::Variants,
            "pick" => DecisionKind::Pick,
            // Only a round whose clips are made has the stretch of time they show. One without
            // is a question in words, and there is nothing to look at on the stage.
            // One picture for all the answers is a question about that picture.
            _ if round["to"].is_null() || one_picture => DecisionKind::TryQuestion,
            _ => DecisionKind::TrySketch,
        };
        let question = round
            .get("question")
            .and_then(Value::as_str)
            .unwrap_or("Choose a direction")
            .to_string();
        let recommend = round.get("recommend").and_then(Value::as_str);
        let mixes = crate::mix_choices::marks_of(round);
        let options: Vec<DecisionOption> = round
            .get("options")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .enumerate()
                    .map(|(idx, item)| {
                        let letter_str = item.get("letter").and_then(Value::as_str).unwrap_or("A");
                        let letter = letter_str.chars().next().unwrap_or('A');
                        let title = item
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("Option")
                            .to_string();
                        let detail = item
                            .get("detail")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let is_rec = recommend.is_some_and(|r| r.eq_ignore_ascii_case(letter_str));
                        let pick_label = if mixes.is_empty() {
                            format!("Pick {letter}")
                        } else {
                            format!("Pick {}", title.to_lowercase())
                        };
                        DecisionOption {
                            id: format!("opt-{idx}-{letter}"),
                            letter,
                            title,
                            detail,
                            recommended: is_rec,
                            pick_label,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let primary_label = (options.iter().find(|o| o.recommended).or(options.first()))
            .map(|o| o.pick_label.clone())
            .unwrap_or_else(|| "Pick A".to_string());

        return Some(DecisionPayload {
            kind,
            target: DecisionTarget::new(project_id, value_id(round)),
            question,
            context_detail: None,
            options,
            watched_index: 0,
            // From the start on, the two times are only how long the sketch is.
            span_start_secs: (round["from"].as_f64()).filter(|from| *from > 0.0),
            span_end_secs: round["to"].as_f64(),
            message_text: String::new(),
            primary_label,
            secondary_label: None,
            reject_label: Some(crate::decision::none_of(&mixes).to_string()),
            film: None,
            quick: crate::state::QuickAsk {
                several: round["several"] == true,
                one_picture,
                clips: round["status"] == "waiting"
                    && (round["options"].as_array().into_iter().flatten())
                        .any(|option| option["ready"] == true),
                ..Default::default()
            },
            mixes,
        });
    }

    material::question(project_id, agent_state)
}

/// Plain words for a tool the agent runs (`mcp__cecil__look` is "Looking at frames").
/// The cecil verb inside a call's name, however the agent app spells it
/// (`mcp__cecil__edit`, `cecil.edit`, `mcp_cecil_app_edit`); `None` when the name has no cecil prefix.
fn cecil_verb(name: &str) -> Option<&str> {
    const PREFIXES: [&str; 6] = [
        "mcp__plugin_cecil_cecil__",
        "mcp__cecil__",
        "mcp_cecil_app_",
        "mcp_cecil_",
        "cecil.",
        "cecil_",
    ];
    let name = name.trim();
    PREFIXES.iter().find_map(|p| name.strip_prefix(p))
}

/// Plain words for a call the app knows; `None` for a name that says nothing (`call_mcp_tool`).
fn known_tool_words(name: &str) -> Option<&'static str> {
    let verb = cecil_verb(name).unwrap_or(name.trim());
    Some(match verb {
        "status" => "Reading the video",
        "edit" => "Editing",
        "check" => "Checking the video",
        "look" => "Looking at frames",
        "look-sound" => "Checking the sound",
        "ask-watch" => "Had another agent watch the video",
        "ask-listen" => "Had another agent listen to the video",
        "listen" => "Listening to the video",
        "watch" => "Watching the video",
        "render" => "Rendering",
        "project" => "Setting up the project",
        "record" => "Filming",
        "draw" => "Drawing",
        "library" => "Searching library",
        "inspect" => "Inspecting layers",
        "history" => "Checking history",
        // `notes` does many jobs: `cecil_agent` names each call by its action.
        "notes" => "Checking the chat",
        "notes-plan" => "Writing the plan",
        "notes-brief" => "Writing down your video request",
        "notes-wait" => "Waiting for you",
        "notes-ask" => "Asking you something",
        "notes-show" => "Showing you its work",
        "notes-ideas" => "Showing you ideas",
        "notes-answer" => "Writing down your answer",
        "notes-reply" => "Replying to your comments",
        "notes-review" => "Watching its own video",
        "notes-needs" => "Listing what it needs from you",
        "Bash" | "shell" | "run_shell" | "run_command" => "Running a command",
        "Read" | "read_file" | "view_file" | "read_resource" => "Reading a file",
        "Write" | "Edit" | "write_file" | "edit_file" | "file change" => "Writing a file",
        "Grep" | "Glob" | "grep_search" | "find_by_name" | "list_dir" | "list_resources" => {
            "Searching files"
        }
        "WebSearch" | "WebFetch" | "web search" | "search_web" | "read_url_content" => {
            "Searching the web"
        }
        "ToolSearch" => "Loading tools",
        "Agent" | "invoke_subagent" => "A helper is on it",
        _ => return None,
    })
}

/// True when a provider tool name is a cecil MCP wrapper already tracked in detail by `crew_snap`.
fn is_cecil_wrapper_tool(name: &str) -> bool {
    let trimmed = name.trim();
    let lower = trimmed.to_ascii_lowercase();
    trimmed == "call_mcp_tool"
        || trimmed == "tool"
        || cecil_verb(trimmed).is_some()
        || lower.starts_with("mcp__cecil")
        || lower.starts_with("mcp_cecil")
        || lower
            .strip_prefix("mcp tool ")
            .is_some_and(|rest| cecil_verb(rest.trim()).is_some() || !rest.trim().is_empty())
}

/// Plain words for a call: the known words, else its name without underscores.
fn tool_words(name: &str) -> String {
    known_tool_words(name)
        .map(str::to_string)
        .unwrap_or_else(|| name.replace("__", " ").replace('_', " "))
}

/// A UTC RFC 3339 time (cecil writes them all in UTC) in Unix milliseconds.
fn iso_ms(iso: &str) -> Option<i64> {
    let secs = i64::try_from(iso_epoch_secs(iso)?).ok()?;
    let millis = iso
        .get(19..)
        .and_then(|rest| rest.strip_prefix('.'))
        .map(|frac| {
            let digits: String = frac
                .chars()
                .take_while(char::is_ascii_digit)
                .take(3)
                .collect();
            format!("{digits:0<3}").parse::<i64>().unwrap_or(0)
        })
        .unwrap_or(0);
    Some(secs * 1000 + millis)
}

/// One finished cecil call as a step in `Notes`.
fn call_step(call: &cecil_agent::crew::CrewCall) -> WorkStep {
    WorkStep {
        summary: tool_words(&call.verb),
        done: true,
        detail: call.why.clone().unwrap_or_default(),
        result: call.result.clone().unwrap_or_default(),
        failed: !call.ok,
        at_ms: iso_ms(&call.at),
        ..Default::default()
    }
}

/// One agent-app tool call as a step: the plain words for the tool, the agent's own reason, what
/// it touched and the macOS-guarded places it reached. `None` for cecil's own calls (tracked by
/// `call_step`) and for a call that names nothing.
fn provider_step(tc: &cecil_agent::chat::ToolCallSummary) -> Option<WorkStep> {
    if is_cecil_wrapper_tool(&tc.name) {
        return None;
    }
    let mut said = tc.summary.clone().unwrap_or_default();
    let mut target = tc.target.clone().unwrap_or_default();
    let summary = match known_tool_words(&tc.name) {
        Some(words) => words.to_string(),
        None if !said.is_empty() || !target.is_empty() => tool_words(&tc.name),
        None => return None,
    };
    let summary_norm = summary.trim().to_ascii_lowercase();
    if said.trim().to_ascii_lowercase() == summary_norm {
        said.clear();
    }
    if target.trim().to_ascii_lowercase() == summary_norm
        || (!said.is_empty() && target.trim().eq_ignore_ascii_case(said.trim()))
    {
        target.clear();
    }
    let places = cecil_agent::tool_target::protected_places(&target)
        .into_iter()
        .map(str::to_string)
        .collect();
    Some(WorkStep {
        summary,
        done: tc.finished_at.is_some() || tc.status != "running",
        detail: said,
        result: String::new(),
        failed: tc.status == "failed",
        at_ms: tc
            .finished_at
            .as_deref()
            .or(Some(&tc.started_at))
            .and_then(iso_ms),
        target,
        places,
    })
}

/// Whether the open video has no layer that draws a picture yet (the stage shows the desk).
fn stage_awaiting_visuals(layers: &[TimelineLayer]) -> bool {
    !layers.iter().any(|l| l.kind != LayerKind::Audio)
}

/// Real status of one candidate in `agent_state.extra["soundtrack"]["candidates"]`.
#[derive(Clone, Debug, PartialEq)]
struct SoundtrackCandidateStatus {
    id: String,
    title: String,
    named: Option<String>,
    failed: Option<String>,
    queued: bool,
    measured_bpm: Option<u32>,
    picked: bool,
    energy: Vec<f32>,
}

fn extract_soundtrack_candidates(agent_state: &AgentState) -> Vec<SoundtrackCandidateStatus> {
    let Some(list) = agent_state
        .extra
        .get("soundtrack")
        .and_then(|s| s.get("candidates"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in list {
        let Some(id) = entry
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let failed = entry
            .get("failed")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| truncate_line(s, 140));
        let rejected = match entry.get("rejected") {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => !s.trim().is_empty(),
            _ => false,
        };
        if rejected && failed.is_none() {
            continue;
        }
        let title = entry
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(id)
            .to_string();
        let named = entry
            .get("named")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let queued = entry
            .get("queued")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let measured_bpm = entry
            .get("measure")
            .and_then(|m| m.get("bpm"))
            .and_then(Value::as_f64)
            .filter(|b| b.is_finite() && *b > 0.0)
            .map(|b| b.round() as u32);
        let picked = entry
            .get("picked")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let energy = entry
            .get("measure")
            .and_then(|m| m.get("energy"))
            .and_then(Value::as_array)
            .map(|arr| {
                let raw: Vec<f32> = arr
                    .iter()
                    .filter_map(Value::as_f64)
                    .filter(|v| v.is_finite() && *v >= 0.0)
                    .map(|v| (v as f32 / 100.0).clamp(0.0, 1.0))
                    .collect();
                crate::desk::wave_bars(&raw, 72)
            })
            .unwrap_or_default();
        out.push(SoundtrackCandidateStatus {
            id: id.to_string(),
            title,
            named,
            failed,
            queued,
            measured_bpm,
            picked,
            energy,
        });
    }
    out
}

/// Appends real soundtrack candidate errors and active background measurements to `live_steps`
/// so failures like `yt-dlp failed: ...` are never hidden behind silence. `queued` candidates
/// only render as running (`done: false`) while the agent is actively working and not held.
fn append_soundtrack_steps(
    steps: &mut Vec<WorkStep>,
    agent_state: &AgentState,
    agent_active_work: bool,
) {
    let candidates = extract_soundtrack_candidates(agent_state);
    if candidates.is_empty() {
        return;
    }
    let mut added = 0usize;
    for cand in candidates.iter().filter(|c| c.failed.is_some()) {
        if added >= 3 {
            break;
        }
        let err = cand.failed.as_deref().unwrap_or_default();
        let detail = if cand.title.eq_ignore_ascii_case(&cand.id) {
            err.to_string()
        } else {
            format!("{}: {err}", cand.title)
        };
        steps.push(WorkStep {
            summary: "Soundtrack".to_string(),
            done: true,
            detail,
            result: "Failed".to_string(),
            failed: true,
            ..Default::default()
        });
        added += 1;
    }
    if agent_active_work {
        for cand in candidates
            .iter()
            .filter(|c| c.failed.is_none() && c.queued && c.measured_bpm.is_none())
        {
            if added >= 3 {
                break;
            }
            steps.push(WorkStep {
                summary: "Measuring soundtrack".to_string(),
                done: false,
                detail: format!("Measuring {}", cand.title),
                ..Default::default()
            });
            added += 1;
        }
    }
}

/// The desk for this turn: the person's note, then each file, picture, command or search the
/// agent app opened, each cecil call, and the songs, pictures and references brought in.
#[allow(clippy::too_many_arguments)]
fn desk_entries(
    bridge_state: &mut BridgeRuntimeState,
    snap: &cecil_agent::crew::CrewSnapshot,
    thread: Option<&cecil_agent::chat::ChatThread>,
    project_id: &str,
    agent_state: &AgentState,
    agent_active_work: bool,
    studying: &StudyingView,
    media: &[cecil_store::MediaRecord],
    service: &AgentService,
) -> Vec<crate::desk::DeskEntry> {
    use crate::desk::{DeskEntry, DeskItem};
    let since = last_user_at_ms(thread);
    let now = now_epoch_ms() as i64;
    let brief = thread
        .and_then(|t| t.messages.iter().rev().find(|m| m.role == ChatRole::User))
        .map(|m| DeskEntry {
            key: format!("brief-{}", m.id),
            item: DeskItem::Brief {
                text: m.text.clone(),
            },
        });
    let mut moments: Vec<(i64, DeskEntry)> = Vec::new();
    if let Some(t) = thread.filter(|t| t.state.is_alive()) {
        for tc in t.turn_calls() {
            let Some(step) = provider_step(tc) else {
                continue;
            };
            let key = format!("tool-{}-{}", tc.started_at, tc.name);
            let at = iso_ms(&tc.started_at).unwrap_or(now);
            if let Some(entry) = crate::desk::tool_entry(
                key,
                &step.summary,
                &step.detail,
                &step.target,
                !step.done,
                &mut bridge_state.desk_files,
            ) {
                moments.push((at, entry));
            }
        }
    }
    for call in snap.calls.iter().filter(|c| {
        c.project_id.as_deref() == Some(project_id)
            && since.is_none_or(|s| iso_ms(&c.at).unwrap_or(0) >= s)
    }) {
        let words = tool_words(&call.verb);
        let said = call.why.clone().filter(|w| !w.trim().is_empty());
        moments.push((
            iso_ms(&call.at).unwrap_or(now),
            DeskEntry {
                key: format!("call-{}-{}", call.at, call.verb),
                item: DeskItem::Words {
                    target: if said.is_some() {
                        words.clone()
                    } else {
                        String::new()
                    },
                    said: said.unwrap_or(words),
                },
            },
        ));
    }
    // Surface only active soundtrack failures (e.g. `yt-dlp failed: ...`) and active queued
    // measurements on the desk so stale measured/picked candidates never hijack the stage headline.
    let soundtrack_cands = extract_soundtrack_candidates(agent_state);
    let mut st_added = 0usize;
    for cand in soundtrack_cands.iter().filter(|c| c.failed.is_some()) {
        if st_added >= 2 {
            break;
        }
        let err = cand.failed.as_deref().unwrap_or_default();
        let key = format!("soundtrack-failed-{}", cand.id);
        let at = bridge_state.desk_seen.at(&key, now);
        let said = if cand.title.eq_ignore_ascii_case(&cand.id) {
            err.to_string()
        } else {
            format!("{}: {err}", cand.title)
        };
        moments.push((
            at,
            DeskEntry {
                key,
                item: DeskItem::Words {
                    said,
                    target: "Soundtrack".to_string(),
                },
            },
        ));
        st_added += 1;
    }
    if agent_active_work {
        for cand in soundtrack_cands
            .iter()
            .filter(|c| c.failed.is_none() && c.queued && c.measured_bpm.is_none())
        {
            if st_added >= 2 {
                break;
            }
            let key = format!("soundtrack-measuring-{}", cand.id);
            let at = bridge_state.desk_seen.at(&key, now);
            moments.push((
                at,
                DeskEntry {
                    key,
                    item: DeskItem::Words {
                        said: format!("Measuring {}", cand.title),
                        target: "Soundtrack".to_string(),
                    },
                },
            ));
            st_added += 1;
        }
    }
    let data_dir = &service.config().data_dir;
    for rec in media
        .iter()
        .filter(|rec| cecil_store::media_allowed_in(rec, project_id))
    {
        let mime = rec.mime.as_deref().unwrap_or_default();
        let name = rec.name.clone().unwrap_or_else(|| rec.id.clone());
        let key = format!("media-{}", rec.id);
        let media_path = service.media().media_path(&rec.id);
        let item = if mime.starts_with("audio/") {
            let src = format!("/api/media/{}", rec.id);
            let peaks = match bridge_state
                .desk_sound_peaks
                .peaks_for(data_dir, &media_path)
            {
                PeaksLookup::Ready(bars) => bars,
                PeaksLookup::NeedsAsync => {
                    if let Some(worker) = &bridge_state.desk_peaks_worker {
                        worker.schedule(src.clone());
                    }
                    Vec::new()
                }
                PeaksLookup::Blocked => Vec::new(),
            };
            DeskItem::Sound { name, src, peaks }
        } else if mime.starts_with("image/") && !mime.contains("svg") {
            DeskItem::Picture {
                name,
                path: media_path.to_string_lossy().into_owned(),
            }
        } else {
            continue;
        };
        let at = bridge_state.desk_seen.at(&key, now);
        moments.push((at, DeskEntry { key, item }));
    }
    // Surface picked or measured soundtrack candidates with real `measure.energy` bars directly
    // onto the desk as `DeskItem::Sound`, so the Spatial Light Table shows the real song waveform
    // even before the track is imported into `project.media`.
    let has_media_sound = moments
        .iter()
        .any(|(_, e)| matches!(e.item, DeskItem::Sound { .. }));
    if !has_media_sound
        && let Some(cand) = soundtrack_cands
            .iter()
            .rev()
            .find(|c| c.picked && !c.energy.is_empty())
            .or_else(|| {
                soundtrack_cands
                    .iter()
                    .rev()
                    .find(|c| c.failed.is_none() && !c.energy.is_empty())
            })
    {
        let key = format!("soundtrack-wave-{}", cand.id);
        let at = bridge_state.desk_seen.at(&key, now);
        let label = cand.named.clone().unwrap_or_else(|| cand.title.clone());
        moments.push((
            at,
            DeskEntry {
                key,
                item: DeskItem::Sound {
                    name: label,
                    src: format!("soundtrack:{}", cand.id),
                    peaks: cand.energy.clone(),
                },
            },
        ));
    }
    let mut has_ref_strip = false;
    for saved in &studying.saved {
        let Some(strip) = saved.strip_path.clone() else {
            continue;
        };
        has_ref_strip = true;
        let key = format!("ref-{}", saved.id);
        let at = bridge_state.desk_seen.at(&key, now);
        moments.push((
            at,
            DeskEntry {
                key,
                item: DeskItem::Reference {
                    title: saved.title.clone(),
                    strip,
                },
            },
        ));
    }
    // If the agent is browsing references (`Searching library`) and a found item already has a
    // local strip file cached in cecil's library, surface it on the stage right away.
    if !has_ref_strip {
        for found in &studying.found {
            let (record_title, strip_path) = bridge_state
                .studying_cache
                .resolve_ref(data_dir, &found.id, None);
            let Some(strip) = strip_path else {
                continue;
            };
            let key = format!("found-ref-{}", found.id);
            let at = bridge_state.desk_seen.at(&key, now);
            moments.push((
                at,
                DeskEntry {
                    key,
                    item: DeskItem::Reference {
                        title: record_title.unwrap_or_else(|| found.title.clone()),
                        strip,
                    },
                },
            ));
            break;
        }
    }
    crate::desk::arrange(brief, moments)
}

/// When the person last wrote in the chat, so the live list starts with this turn.
fn last_user_at_ms(thread: Option<&cecil_agent::chat::ChatThread>) -> Option<i64> {
    thread?
        .messages
        .iter()
        .rev()
        .find(|m| m.role == ChatRole::User)
        .and_then(|m| iso_ms(&m.at))
}

/// The steps of this turn: finished cecil calls and non-cecil provider tool calls since `since_ms`,
/// followed by each call currently running.
fn live_work_steps(
    snap: &cecil_agent::crew::CrewSnapshot,
    thread: Option<&cecil_agent::chat::ChatThread>,
    project_id: &str,
    since_ms: Option<i64>,
) -> Vec<WorkStep> {
    let mut finished = call_steps(&snap.calls, project_id, since_ms, None);
    let mut running = Vec::new();

    if let Some(t) = thread
        && t.state.is_alive()
    {
        for tc in t.turn_calls() {
            let Some(step) = provider_step(tc) else {
                continue;
            };
            if step.done {
                finished.push(step);
            } else {
                running.push(step);
            }
        }
    }

    finished.sort_by_key(|s| s.at_ms.unwrap_or(0));

    for presence in snap.live.iter().filter(|p| {
        p.name != THE_APP && p.project_id.as_deref() == Some(project_id) && p.running > 0
    }) {
        if let Some(tool) = presence.active_tool.as_deref() {
            running.push(WorkStep {
                summary: tool_words(tool),
                done: false,
                at_ms: iso_ms(&presence.at),
                detail: presence.why.clone().unwrap_or_default(),
                ..Default::default()
            });
        }
    }

    finished.extend(running);
    finished
}

/// The running cecil call on the project as one line ("Editing: fade the title in...").
fn running_call_verb(snap: &cecil_agent::crew::CrewSnapshot, project_id: &str) -> Option<String> {
    let presence = snap.live.iter().find(|p| {
        p.name != THE_APP
            && p.project_id.as_deref() == Some(project_id)
            && p.running > 0
            && p.active_tool.is_some()
    })?;
    Some(tool_words(presence.active_tool.as_deref()?))
}

fn running_call_line(snap: &cecil_agent::crew::CrewSnapshot, project_id: &str) -> Option<String> {
    let presence = snap.live.iter().find(|p| {
        p.name != THE_APP
            && p.project_id.as_deref() == Some(project_id)
            && p.running > 0
            && p.active_tool.is_some()
    })?;
    let words = tool_words(presence.active_tool.as_deref()?);
    Some(
        match presence.why.as_deref().filter(|w| !w.trim().is_empty()) {
            Some(why) => truncate_line(&format!("{words}: {why}..."), 96),
            None => format!("{words}..."),
        },
    )
}

/// The `notes {action:"reactions"}` call for one good or bad mark. A mark made while playing
/// covers the seconds before the press, as people mark a moment after it passed.
fn reaction_input(
    project_id: &str,
    time_secs: f64,
    kind: ReactionKind,
    playing: bool,
    scene_id: Option<&str>,
) -> Value {
    let lag = if playing { REACTION_MARK_LAG_SECS } else { 0.0 };
    let mut entry = json!({
        "kind": match kind {
            ReactionKind::Good => "good",
            ReactionKind::Bad => "bad",
        },
        "a": (time_secs - lag).max(0.0),
        "b": time_secs,
        "playing": playing,
    });
    if let Some(scene) = scene_id {
        entry["scene"] = json!(scene);
    }
    json!({ "action": "reactions", "project": project_id, "quiet": true, "entries": [entry] })
}

/// The person's saved good and bad marks, as ticks on the scrub bar (never the viewing log).
fn project_reaction_marks(agent_state: &AgentState) -> Vec<ReactionMark> {
    cecil_agent::reactions::reaction_marks(agent_state)
        .iter()
        .filter_map(|mark| {
            let kind = match mark.get("kind").and_then(Value::as_str)? {
                "good" => ReactionKind::Good,
                "bad" => ReactionKind::Bad,
                _ => return None,
            };
            let start = mark.get("a").and_then(Value::as_f64)?;
            let end = mark.get("b").and_then(Value::as_f64).unwrap_or(start);
            Some(ReactionMark {
                id: mark.get("id").and_then(Value::as_str)?.to_string(),
                time_secs: start,
                end_secs: (end > start).then_some(end),
                kind,
                scene_id: mark
                    .get("scene")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            })
        })
        .collect()
}

/// Open notes pinned on a spot of the frame, placed as 0..1 of a `width` x `height` picture.
fn project_stage_notes(agent_state: &AgentState, width: u32, height: u32) -> Vec<PinnedStageNote> {
    let (w, h) = (width.max(1) as f32, height.max(1) as f32);
    agent_state
        .notes
        .iter()
        .filter(|note| {
            let read = cecil_agent::note::Note::read(note);
            read.is_none_or(|note| note.status != cecil_agent::note::NoteStatus::Resolved)
        })
        .filter_map(|note| {
            let time_secs = note.get("time").and_then(Value::as_f64)?;
            let coord = |v: &Value, key: &str| v.get(key).and_then(Value::as_f64);
            let area = note.get("area");
            let (x, y) = match note.get("point") {
                Some(p) => (coord(p, "x")?, coord(p, "y")?),
                None => {
                    let a = area?;
                    (
                        coord(a, "x")? + coord(a, "width").unwrap_or(1.0) / 2.0,
                        coord(a, "y")? + coord(a, "height").unwrap_or(1.0) / 2.0,
                    )
                }
            };
            // A layer's box (wider than the clicked spot) is outlined; a bare spot is not.
            let size = area
                .and_then(|a| Some((coord(a, "width")?, coord(a, "height")?)))
                .filter(|(aw, ah)| *aw > 1.0 || *ah > 1.0);
            Some(PinnedStageNote {
                id: note.get("id").and_then(Value::as_str)?.to_string(),
                time_secs,
                x_norm: (x as f32 / w).clamp(0.0, 1.0),
                y_norm: (y as f32 / h).clamp(0.0, 1.0),
                w_norm: size.map(|(aw, _)| (aw as f32 / w).clamp(0.0, 1.0)),
                h_norm: size.map(|(_, ah)| (ah as f32 / h).clamp(0.0, 1.0)),
                layer_name: None,
                text: note
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                status: note
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("open")
                    .to_string(),
                urgent: note.get("urgent").and_then(Value::as_bool) == Some(true),
            })
        })
        .collect()
}

/// The notes lifecycle for the chat view: each frame note's state (linked to its chat message),
/// the stopped edits and the material needs not finished yet.
fn project_notes_view(agent_state: &AgentState, messages: &[ChatMessage]) -> NotesView {
    let str_of = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_string);
    let mut notes = Vec::new();
    for note in &agent_state.notes {
        let (Some(id), Some(time)) = (str_of(note, "id"), note.get("time").and_then(Value::as_f64))
        else {
            continue;
        };
        let text = str_of(note, "text").unwrap_or_default();
        let own = format!("note-{id}");
        let Some(message) = messages.iter().find(|m| {
            m.id == own || (m.is_about_frame && m.frame_time_secs == Some(time) && m.text == text)
        }) else {
            continue;
        };
        notes.push(NoteRow {
            id,
            message_id: message.id.clone(),
            status: NoteStatus::of(
                note.get("status").and_then(Value::as_str),
                note.get("channelAt").is_some_and(|v| !v.is_null()),
            ),
            always: note.get("always").and_then(Value::as_bool) == Some(true),
        });
    }

    let stopped = agent_state
        .stopped
        .iter()
        .filter_map(|item| {
            let id = str_of(item, "id")?;
            let note_text = str_of(item, "noteId").and_then(|nid| {
                agent_state
                    .notes
                    .iter()
                    .find(|n| n.get("id").and_then(Value::as_str) == Some(nid.as_str()))
                    .and_then(|n| str_of(n, "text"))
            });
            Some(StoppedEdit {
                id,
                summary: str_of(item, "summary").unwrap_or_else(|| "an edit".to_string()),
                agent: str_of(item, "agent")
                    .filter(|a| !a.trim().is_empty())
                    .unwrap_or_else(|| "the agent".to_string()),
                note_text,
            })
        })
        .collect();

    NotesView { notes, stopped }
}

/// One plain line for a turn: how much it changed, or that it only looked.
/// What a turn's saves were for, in the agent's own words: those of the newest one, and how many
/// more there are. How much it changed when it gave none.
fn edit_words(edits: &[Value], changes: u64) -> String {
    let said = |edit: &Value| edit["summary"].as_str().map(str::to_string);
    let more = edits.len().saturating_sub(1);
    match (edits.iter().rev().find_map(said), more) {
        (Some(words), 0) => words,
        (Some(words), 1) => format!("{words}, and 1 more"),
        (Some(words), more) => format!("{words}, and {more} more"),
        (None, _) if edits.is_empty() => "at the video".to_string(),
        (None, _) if changes <= 1 => "1 thing".to_string(),
        (None, _) => format!("{changes} things"),
    }
}

/// The frames the agent rendered to look at, by turn index: each saved look (`look` keeps the
/// newest per scene, with when it looked) goes to the last turn that started before it.
fn looks_by_turn(agent_state: &AgentState, doc: &Document) -> HashMap<usize, Vec<InspectedFrame>> {
    let starts: Vec<u64> = agent_state
        .turns
        .iter()
        .map(|t| iso_epoch_secs(&t.started_at).unwrap_or(0) * 1000)
        .collect();
    let scene_name = |id: &str| {
        doc.scenes
            .iter()
            .position(|s| s.id == id)
            .map(|i| {
                let name = doc.scenes[i].name.trim();
                if name.is_empty() {
                    format!("Scene {}", i + 1)
                } else {
                    name.to_string()
                }
            })
            .unwrap_or_default()
    };
    let mut by_turn: HashMap<usize, Vec<InspectedFrame>> = HashMap::new();
    for look in agent_state.looks.values() {
        let Some(at) = look.get("at").and_then(Value::as_u64) else {
            continue;
        };
        let Some(turn_idx) = starts.iter().rposition(|start| *start <= at) else {
            continue;
        };
        let mode = look.get("mode").and_then(Value::as_str).unwrap_or("look");
        let frames = look.get("frames").and_then(Value::as_array);
        let list = by_turn.entry(turn_idx).or_default();
        for frame in frames.into_iter().flatten().take(12) {
            let (Some(scene_id), Some(time)) = (
                frame.get("scene").and_then(Value::as_str),
                frame.get("time").and_then(Value::as_f64),
            ) else {
                continue;
            };
            list.push(InspectedFrame {
                label: scene_name(scene_id),
                time_secs: time,
                note: mode.to_string(),
                scene_id: scene_id.to_string(),
            });
        }
    }
    for list in by_turn.values_mut() {
        list.sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
        list.truncate(12);
    }
    by_turn
}

/// The ids of the layers a turn's saves added or changed, each once, in save order.
fn turn_layer_ids(turn: &cecil_store::AgentTurn) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for id in turn
        .edits
        .iter()
        .filter_map(|e| e.get("layers").and_then(Value::as_array))
        .flatten()
        .filter_map(Value::as_str)
    {
        if !ids.iter().any(|known| known == id) {
            ids.push(id.to_string());
        }
    }
    ids
}

fn project_activity_turns(agent_state: &AgentState, doc: &Document) -> Vec<ActivityTurn> {
    // Undo takes back the newest turn that changed the video, so only that row offers it.
    let undo_idx = agent_state
        .turns
        .iter()
        .rposition(|t| !t.edits.is_empty() && t.reverted != Some(true));
    let mut looks = looks_by_turn(agent_state, doc);
    agent_state
        .turns
        .iter()
        .enumerate()
        .rev()
        .take(24)
        .map(|(idx, turn)| {
            let changes: u64 = turn
                .edits
                .iter()
                .filter_map(|e| e.get("ops").and_then(Value::as_u64))
                .sum();
            let calls: Vec<ToolCallItem> = turn
                .edits
                .iter()
                .enumerate()
                .map(|(cidx, edit)| {
                    let summary = edit
                        .get("summary")
                        .or_else(|| edit.get("verb"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| match edit.get("ops").and_then(Value::as_u64) {
                            Some(1) => "Saved 1 change".to_string(),
                            Some(n) => format!("Saved {n} changes"),
                            None => "Saved the video".to_string(),
                        });
                    let tool_name = edit
                        .get("verb")
                        .and_then(Value::as_str)
                        .unwrap_or("edit")
                        .to_string();
                    let detail = edit
                        .get("detail")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    ToolCallItem {
                        id: format!("{}-{}", turn.id, cidx),
                        agent_index: 0,
                        summary,
                        tool_name,
                        detail,
                        duration_label: String::new(),
                        can_see: false,
                        can_undo: turn.reverted != Some(true),
                        inspected_frames: Vec::new(),
                    }
                })
                .collect();

            ActivityTurn {
                id: turn.id.clone(),
                number: (idx + 1) as u32,
                summary: edit_words(&turn.edits, changes),
                state: match (turn.edits.is_empty(), turn.reverted) {
                    (true, _) => EditState::Looked,
                    (false, Some(true)) => EditState::Undone,
                    (false, _) => EditState::Made,
                },
                by_person: turn.edits.iter().any(|e| e["source"] == "user_timeline"),
                at_ms: (turn.edits.last().and_then(|e| e["at"].as_str()))
                    .or(Some(turn.last_call_at.as_str()))
                    .and_then(iso_ms),
                can_undo: undo_idx == Some(idx),
                calls,
                can_revert: !turn.edits.is_empty() && turn.reverted != Some(true),
                changed_layer_ids: turn_layer_ids(turn),
                after_rev: turn
                    .edits
                    .last()
                    .and_then(|e| e.get("after"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
                looked: looks.remove(&idx).unwrap_or_default(),
            }
        })
        .collect()
}

fn project_stops(agent_state: &AgentState, settings: &DashboardSettings) -> Vec<StopCheckpoint> {
    let parsed = parse_stops(agent_state);
    let defs = [
        ("checkpoint-board", "board", "Storyboard"),
        ("checkpoint-rough", "rough", "Rough cut"),
        ("checkpoint-color", "color", "Color"),
        ("checkpoint-sound", "sound", "Sound"),
    ];
    defs.iter()
        .map(|(policy_key, kind_str, label)| {
            let enabled = settings.policy_for(policy_key) == ApprovalPolicy::Ask;
            let reached = parsed.iter().any(|s| s.kind.as_str() == *kind_str)
                || agent_state.stops.iter().any(|s| {
                    s.get("kind")
                        .and_then(Value::as_str)
                        .is_some_and(|k| k.eq_ignore_ascii_case(kind_str))
                });
            StopCheckpoint {
                id: format!("stop-{kind_str}"),
                label: (*label).to_string(),
                enabled,
                reached,
            }
        })
        .collect()
}

fn project_media_items(records: Vec<cecil_store::MediaRecord>, project_id: &str) -> Vec<MediaItem> {
    records
        .into_iter()
        .filter(|rec| cecil_store::media_allowed_in(rec, project_id))
        .map(|rec| {
            let name = rec.name.clone().unwrap_or_else(|| rec.id.clone());
            let kind_label = if name.ends_with(".riv") {
                "Animated vector (.riv)".to_string()
            } else if let Some(mime) = &rec.mime {
                if mime.starts_with("audio/") {
                    "Audio".to_string()
                } else if mime.starts_with("video/") {
                    "Video".to_string()
                } else if mime.starts_with("image/") {
                    "Image".to_string()
                } else {
                    "Media".to_string()
                }
            } else {
                "Media".to_string()
            };
            // A picture has no length, and a length under a second is not worth a "0:00".
            let dur = rec
                .extra
                .get("duration")
                .and_then(Value::as_f64)
                .filter(|d| *d >= 1.0 && kind_label != "Image")
                .map(format_short_time)
                .unwrap_or_default();
            let size_label = rec.size.map(format_bytes).unwrap_or_default();
            MediaItem {
                id: rec.id,
                name,
                kind_label,
                duration_label: dur,
                size_label,
            }
        })
        .collect()
}

async fn project_renders(
    service: &AgentService,
    project_id: &str,
    asked: &VecDeque<String>,
) -> (Vec<RenderRecord>, Option<ActiveRender>) {
    let jobs = service.render_jobs().read().await;
    let mut records = Vec::new();
    let mut active: Option<ActiveRender> = None;

    for job in jobs.values() {
        if job.get("projectId").and_then(Value::as_str) != Some(project_id) {
            continue;
        }
        let id = job
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let format = job
            .get("format")
            .and_then(Value::as_str)
            .unwrap_or("mp4")
            .to_ascii_uppercase();
        let quality = job
            .get("quality")
            .and_then(Value::as_str)
            .unwrap_or("draft");
        let format_label = format!("{} {}", qual_label(quality), format);
        let status = job.get("status").and_then(Value::as_str).unwrap_or("");
        if matches!(status, "queued" | "running") {
            let mut render = ActiveRender {
                format_label: format_label.clone(),
                project_id: project_id.to_string(),
                path: event_words(job, "outputPath"),
                takes_stage: quality == "final" || asked.contains(&id),
                job_id: id,
                ..ActiveRender::default()
            };
            if let Some(now) = cecil_agent::render::running_progress(&render.job_id) {
                render.set_frames(now.completed as u64, now.total as u64, now.eta_seconds);
            }
            // The one that has the timeline's place is the one shown.
            if active.as_ref().is_none_or(|shown| !shown.takes_stage) {
                active = Some(render);
            }
            continue;
        }
        let output_path = job
            .get("outputPath")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let bytes = job
            .get("artifact")
            .and_then(|a| a.get("bytes"))
            .and_then(Value::as_u64)
            .or_else(|| fs::metadata(&output_path).ok().map(|m| m.len()));
        let at = job
            .get("finishedAt")
            .or_else(|| job.get("queuedAt"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let created_label = if at.is_empty() {
            String::new()
        } else {
            format_iso_hhmm(&at)
        };

        records.push((
            at,
            RenderRecord {
                id,
                format_label,
                output_path,
                size_label: bytes.map(format_bytes).unwrap_or_default(),
                created_label,
                succeeded: status == "completed",
            },
        ));
    }
    // Newest first: a render link opens the latest file.
    records.sort_by(|a, b| b.0.cmp(&a.0));

    (
        records.into_iter().map(|(_, record)| record).collect(),
        active,
    )
}

pub(crate) fn storyboard_from_document(doc: &Document) -> Vec<StoryboardShot> {
    if let Some(board) = &doc.board {
        return board
            .shots
            .iter()
            .enumerate()
            .map(|(idx, shot)| StoryboardShot {
                id: shot.id.clone(),
                index: idx + 1,
                title: shot.plain_name(idx + 1),
                duration_secs: shot.dur.max(0.1),
                selected: idx == 0,
            })
            .collect();
    }
    // Hide the auto-created empty starter scene until a storyboard, a second scene, or a real
    // layer exists so the timeline tracks stay cleanly empty before editing starts.
    if doc.scenes.len() <= 1 && doc.scenes.iter().all(|s| s.layers.is_empty()) {
        return Vec::new();
    }
    doc.scenes
        .iter()
        .enumerate()
        .map(|(idx, scene)| StoryboardShot {
            id: scene.id.clone(),
            index: idx + 1,
            title: if scene.name.trim().is_empty() {
                format!("Scene {}", idx + 1)
            } else {
                scene.name.clone()
            },
            duration_secs: scene.duration.max(0.1),
            selected: idx == 0,
        })
        .collect()
}

fn extract_brief_summary(state: &AgentState) -> String {
    // The person's newest message (brief.fields.ask), else the message line.
    let brief = cecil_agent::brief::load_brief(state);
    brief
        .asks
        .last()
        .map(|ask| ask.text.clone())
        .or_else(|| brief.fields.get("message").map(|line| line.text.clone()))
        .unwrap_or_default()
}

/// How far the plan has come: steps ticked off, all steps, and the first step not done.
fn extract_plan_progress(state: &AgentState) -> Option<PlanProgress> {
    let steps = &state.plan.steps;
    let total = steps.len();
    if total == 0 {
        return None;
    }
    let done_flags: Vec<bool> = steps.iter().map(|s| s["done"] == true).collect();
    let done = done_flags.iter().filter(|d| **d).count();
    let names = extract_plan_steps(state);
    let current = done_flags
        .iter()
        .position(|d| !d)
        .and_then(|i| names.get(i).cloned())
        .unwrap_or_default();
    let items: Vec<PlanStepItem> = names
        .iter()
        .enumerate()
        .map(|(i, text)| PlanStepItem {
            text: text.clone(),
            done: done_flags.get(i).copied().unwrap_or(false),
        })
        .collect();
    let board_passed = state.stops.iter().any(|s| {
        s.get("kind").and_then(Value::as_str) == Some("board")
            && StopStatus::of(s).is_some_and(StopStatus::is_passing)
    });
    let has_brief = state.brief.as_ref().is_some_and(|b| {
        b.get("rev")
            .and_then(Value::as_f64)
            .is_some_and(|r| r != 0.0)
    });
    let awaiting_approval =
        has_brief && done == 0 && state.plan.approved_at.is_none() && !board_passed;
    Some(PlanProgress {
        done,
        total,
        current,
        awaiting_approval,
        steps: items,
    })
}

fn extract_plan_steps(state: &AgentState) -> Vec<String> {
    state
        .plan
        .steps
        .iter()
        .filter_map(|step| {
            step.as_str()
                .map(ToString::to_string)
                .or_else(|| {
                    step.get("text")
                        .and_then(Value::as_str)
                        .map(ToString::to_string)
                })
                .or_else(|| {
                    step.get("title")
                        .and_then(Value::as_str)
                        .map(ToString::to_string)
                })
        })
        .collect()
}

pub(crate) fn scenes_from_document(doc: &Document) -> Vec<SceneSummary> {
    doc.scenes
        .iter()
        .enumerate()
        .map(|(idx, s)| SceneSummary {
            id: s.id.clone(),
            name: if s.name.trim().is_empty() {
                format!("Scene {}", idx + 1)
            } else {
                s.name.clone()
            },
            duration_secs: s.duration.max(0.1),
            empty: s.layers.is_empty()
                && matches!(&s.background, cecil_schema::Paint::Solid(c) if c.eq_ignore_ascii_case("#ffffff")),
        })
        .collect()
}

fn project_viewer_comments(agent_state: &AgentState) -> Vec<ViewerComment> {
    agent_state
        .notes
        .iter()
        .enumerate()
        .filter(|(_, n)| {
            n.get("comment").and_then(Value::as_bool).unwrap_or(false)
                || n.get("author")
                    .and_then(Value::as_str)
                    .is_some_and(|a| !a.eq_ignore_ascii_case("you"))
        })
        .map(|(idx, n)| ViewerComment {
            id: n
                .get("id")
                .and_then(Value::as_str)
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("vc-{idx}")),
            author: n
                .get("author")
                .and_then(Value::as_str)
                .unwrap_or("Reviewer")
                .to_string(),
            text: n
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            time_secs: n.get("time").and_then(Value::as_f64).unwrap_or(0.0),
            resolved: n.get("resolved").and_then(Value::as_bool).unwrap_or(false),
        })
        .collect()
}

/// The app an agent runs in, from the MCP client name it connected with ("claude-code",
/// "codex-mcp-client", "Antigravity"); empty for any other client.
fn agent_app_label(kind: &str) -> &'static str {
    let kind = kind.to_ascii_lowercase();
    if kind.contains("claude") {
        "Claude Code"
    } else if kind.contains("codex") {
        "Codex"
    } else if kind == "agy" || kind.contains("antigravity") {
        "Antigravity"
    } else {
        ""
    }
}

/// An agent's newest finished calls, newest first, for its crew card.
fn recent_call_chips(calls: &[cecil_agent::crew::CrewCall], agent_id: &str) -> Vec<CrewCallChip> {
    calls
        .iter()
        .rev()
        .filter(|call| call.agent_id == agent_id)
        .take(CREW_RECENT_SHOWN)
        .map(|call| CrewCallChip {
            verb: call.verb.clone(),
            ok: call.ok,
            why: call.why.clone().unwrap_or_default(),
        })
        .collect()
}

/// Saved references shown while the agent studies (each reads one small record file).
const STUDYING_SAVED_SHOWN: usize = 4;

/// What the agent studies: the newest turn's inspire finds, and the project's saved references.
/// Runs on every bridge sync tick: reuses parsed reference records and strip paths keyed by file
/// size/mtime so idle ticks perform zero extra JSON parses.
fn studying_view_cached(
    cache: &mut StudyingCache,
    data_dir: &Path,
    project: &str,
    agent_state: &AgentState,
) -> StudyingView {
    let mut found: Vec<FoundRef> = agent_state
        .turns
        .last()
        .and_then(|turn| turn.extra.get(cecil_agent::inspire::TURN_FOUND_KEY))
        .and_then(Value::as_array)
        .map(|searches| {
            let mut seen = HashSet::new();
            searches
                .iter()
                .rev()
                .filter_map(|search| search.get("refs").and_then(Value::as_array))
                .flatten()
                .filter_map(|r| {
                    let id = r.get("id").and_then(Value::as_str)?;
                    seen.insert(id.to_string()).then(|| FoundRef {
                        id: id.to_string(),
                        title: r
                            .get("title")
                            .and_then(Value::as_str)
                            .unwrap_or(id)
                            .to_string(),
                        maker: r
                            .get("maker")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        length_label: r
                            .get("duration")
                            .and_then(Value::as_f64)
                            .filter(|d| *d > 0.0)
                            .map(format_short_time)
                            .unwrap_or_default(),
                        sound: r.get("sound").and_then(Value::as_bool).unwrap_or(false),
                        taste: None,
                    })
                })
                .take(6)
                .collect()
        })
        .unwrap_or_default();
    // A found sound can be marked use or no once it is measured; its mark comes from the taste.
    let sound_ids: Vec<String> = found
        .iter()
        .filter(|f| f.sound)
        .map(|f| f.id.clone())
        .collect();
    if !sound_ids.is_empty() {
        let marks = cache.sound_marks_for(data_dir, project, &sound_ids);
        for (found, (measured, taste)) in found.iter_mut().filter(|f| f.sound).zip(marks) {
            found.sound = measured;
            found.taste = taste;
        }
    }

    let refs_obj = agent_state.extra.get("references");
    let saved_ids: Vec<String> = refs_obj
        .and_then(|r| r.get("saved"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    let keys_map = refs_obj
        .and_then(|r| r.get("keys"))
        .and_then(Value::as_object);
    let takes_map = refs_obj
        .and_then(|r| r.get("takes"))
        .and_then(Value::as_object);
    let studied_list = refs_obj
        .and_then(|r| r.get("studied"))
        .and_then(Value::as_array);

    let saved = saved_ids
        .iter()
        .rev()
        .take(STUDYING_SAVED_SHOWN)
        .map(|id| {
            let key = keys_map.and_then(|map| {
                map.iter()
                    .find(|(_, v)| v.as_str() == Some(id.as_str()))
                    .map(|(k, _)| k.as_str())
            });
            let (record_title, strip_path) = cache.resolve_ref(data_dir, id, key);
            let title = record_title
                .or_else(|| key.map(ToString::to_string))
                .unwrap_or_else(|| id.clone());
            let take = takes_map
                .and_then(|map| map.get(id))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let studied = studied_list
                .is_some_and(|list| list.iter().any(|v| v.as_str() == Some(id.as_str())));
            SavedRefView {
                id: id.clone(),
                title,
                take,
                strip_path,
                studied,
            }
        })
        .collect();
    StudyingView { found, saved }
}

fn scan_installed_stage_packs(data_dir: &Path) -> Vec<InstalledStagePack> {
    let root = data_dir.join("stage-themes");
    let Ok(entries) = fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let manifest_path = dir.join("manifest.json");
        let Ok(raw) = fs::read_to_string(&manifest_path) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let id = val
            .get("id")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .or_else(|| {
                dir.file_name()
                    .and_then(|s| s.to_str())
                    .map(ToString::to_string)
            })
            .unwrap_or_default();
        if id.is_empty() {
            continue;
        }
        let name = val
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(&id)
            .to_string();
        let tagline = val
            .get("tagline")
            .and_then(Value::as_str)
            .unwrap_or("Installed stage theme")
            .to_string();
        let placeholder = val
            .get("placeholder")
            .and_then(Value::as_str)
            .unwrap_or("describe what you want to make...")
            .to_string();
        let cta = val
            .get("cta")
            .and_then(Value::as_str)
            .unwrap_or("Roll")
            .to_string();
        let dock = val
            .get("dock")
            .and_then(Value::as_str)
            .map(|d| match d {
                "split-islands" => DockLayout::SplitIslands,
                "two-tier-console" => DockLayout::TwoTierConsole,
                "sculpted-cradle" => DockLayout::SculptedCradle,
                "whisper-rail" => DockLayout::WhisperRail,
                _ => DockLayout::TahoeGlass,
            })
            .unwrap_or(DockLayout::TahoeGlass);
        let size_bytes = directory_size_bytes(&dir);
        out.push(InstalledStagePack {
            id,
            name,
            tagline,
            placeholder,
            cta,
            dock,
            left_aligned: false,
            accent_hex: 0x8ab4f8,
            scrim_pct: 22,
            builtin: false,
            easter_egg: false,
            size_bytes,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Whether the tool the renderer would run is there: `media_tool` also knows the app's own copy
/// and Homebrew's folders, which an app opened from Finder has not on its PATH.
fn media_tool_ready(name: &str) -> bool {
    command_exists_in_path(&cecil_schema::tools::media_tool(name).to_string_lossy())
}

fn command_exists_in_path(bin: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_var) {
        if dir.join(bin).is_file() {
            return true;
        }
    }
    false
}

fn dock_layout_from_schema(dock: DockLayoutId) -> DockLayout {
    match dock {
        DockLayoutId::TahoeGlass => DockLayout::TahoeGlass,
        DockLayoutId::SplitIslands => DockLayout::SplitIslands,
        DockLayoutId::TwoTierConsole => DockLayout::TwoTierConsole,
        DockLayoutId::SculptedCradle => DockLayout::SculptedCradle,
        DockLayoutId::WhisperRail => DockLayout::WhisperRail,
    }
}

fn format_aspect_label(width: u32, height: u32) -> String {
    if height > width {
        format!("9:16 {}p", width)
    } else if width == height {
        format!("1:1 {}p", height)
    } else {
        format!("16:9 {}p", height)
    }
}

fn qual_label(quality: &str) -> &'static str {
    if quality.eq_ignore_ascii_case("final") {
        "Final"
    } else {
        "Draft"
    }
}

fn role_display_label(role: AccessRole) -> &'static str {
    match role {
        AccessRole::Comment => "Can comment",
        AccessRole::View => "Can view",
        AccessRole::Owner => "Owner",
    }
}

/// The agent's `cecil mcp` arguments. An app on its own data folder (`--data-dir`) names it, so
/// the agent edits that folder's videos, not the ones of the cecil the person has open.
fn agent_mcp_args(data_dir: &Path, home: Option<&String>) -> Vec<String> {
    let default_dir = home.map(|h| home_data_dir(Path::new(h)));
    if default_dir.as_deref() == Some(data_dir) {
        return vec!["mcp".to_string()];
    }
    vec![
        "--data-dir".to_string(),
        data_dir.display().to_string(),
        "mcp".to_string(),
    ]
}

/// What an agent's process gets on top of the usual variables: the wide PATH, so its own node,
/// ffmpeg and tools resolve, and this app's data folder. The person's agent often has cecil in its
/// own settings too, and those tools must reach this app's videos, not another cecil's.
fn agent_process_env(
    data_dir: &Path,
    env: &std::collections::HashMap<String, String>,
) -> std::collections::BTreeMap<String, String> {
    let folder = ("CECIL_DATA_DIR".to_string(), data_dir.display().to_string());
    let path = env.get("PATH").map(|p| ("PATH".to_string(), p.clone()));
    std::iter::once(folder).chain(path).collect()
}

/// The kept model lists with their effort levels by agent app, for the agent menu.
fn model_lists(cache: &ModelCache) -> BTreeMap<String, crate::state::AgentModelList> {
    ProviderKind::ALL
        .iter()
        .map(|&kind| {
            let list = cache.list(kind);
            let models = list
                .models
                .into_iter()
                .map(|m| crate::state::AgentModelChoice {
                    id: m.id,
                    name: m.name,
                    efforts: m.efforts,
                    watches_video: m.watches_video,
                })
                .collect();
            let menu = crate::state::AgentModelList {
                models,
                default_efforts: list.default_efforts,
            };
            (kind.as_str().to_string(), menu)
        })
        .filter(|(_, menu)| !menu.models.is_empty())
        .collect()
}

fn format_iso_hhmm(iso: &str) -> String {
    cecil_agent::chat::format_local_time(iso)
}

/// Seconds since 1970 for a UTC timestamp such as `2026-12-11T15:27:03.120Z`.
fn iso_epoch_secs(iso: &str) -> Option<u64> {
    let num = |range: std::ops::Range<usize>| iso.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hour, minute, second) = (
        num(11..13).unwrap_or(0),
        num(14..16).unwrap_or(0),
        num(17..19).unwrap_or(0),
    );
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + hour * 3600 + minute * 60 + second).ok()
}

/// When a video last changed, in words ("Just now", "3 hours ago", "Yesterday", "2 weeks
/// ago"). `projects::last_opened_day` reads these.
fn friendly_updated_label(iso: &str, now_secs: u64) -> String {
    let Some(then) = iso_epoch_secs(iso) else {
        return "Just now".to_string();
    };
    let count = |n: u64, unit: &str| {
        if n == 1 {
            format!("1 {unit} ago")
        } else {
            format!("{n} {unit}s ago")
        }
    };
    match now_secs.saturating_sub(then) {
        0..=59 => "Just now".to_string(),
        age @ 60..=3_599 => format!("{} min ago", age / 60),
        age @ 3_600..=86_399 => count(age / 3_600, "hour"),
        86_400..=172_799 => "Yesterday".to_string(),
        age @ 172_800..=604_799 => count(age / 86_400, "day"),
        age @ 604_800..=2_591_999 => count(age / 604_800, "week"),
        age @ 2_592_000..=31_535_999 => count(age / 2_592_000, "month"),
        age => count(age / 31_536_000, "year"),
    }
}

/// A check's code name as plain words: `music_hard_stop` reads "Music hard stop".
fn plain_rule_title(rule: &str) -> String {
    let words: Vec<String> = rule
        .split(['_', '-', ' '])
        .filter(|w| !w.is_empty())
        .enumerate()
        .map(|(i, w)| match w {
            "sfx" => "SFX".to_string(),
            "fps" => "FPS".to_string(),
            _ if i == 0 => {
                let mut c = w.chars();
                c.next()
                    .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                    .unwrap_or_default()
            }
            _ => w.to_string(),
        })
        .collect();
    if words.is_empty() {
        "Check".to_string()
    } else {
        words.join(" ")
    }
}

/// A check's message with each internal media address (`/api/media/<id>.<ext>`) replaced by
/// the file's own name, or "a file" when the name is not known.
fn plain_check_detail(message: &str, media_names: &[(String, String)]) -> String {
    const PREFIX: &str = "/api/media/";
    let mut out = String::with_capacity(message.len());
    let mut rest = message;
    while let Some(pos) = rest.find(PREFIX) {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos + PREFIX.len()..];
        let end = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
            .unwrap_or(tail.len());
        let file = tail[..end].trim_end_matches('.');
        let id = file.split('.').next().unwrap_or(file);
        match media_names.iter().find(|(mid, _)| mid == id || mid == file) {
            Some((_, name)) => out.push_str(name),
            None => out.push_str("a file"),
        }
        rest = &tail[file.len()..];
    }
    out.push_str(rest);
    out
}

fn truncate_line(raw: &str, max_chars: usize) -> String {
    let single: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if single.chars().count() > max_chars {
        let prefix: String = single.chars().take(max_chars.saturating_sub(3)).collect();
        format!("{prefix}...")
    } else {
        single
    }
}

pub(crate) fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn directory_size_bytes(root: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![root.to_path_buf()];
    let mut visited = 0usize;
    while let Some(dir) = stack.pop() {
        if visited > 512 {
            break;
        }
        visited += 1;
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_file() {
                total = total.saturating_add(meta.len());
            } else if meta.is_dir() {
                stack.push(path);
            }
        }
    }
    total
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod command_tests;

#[cfg(test)]
impl WorkspaceSyncPayload {
    pub(crate) fn from_state(state: &AppState) -> Self {
        Self {
            projects: state.projects.clone(),
            active_project: Some(state.project.clone()),
            layers: state.layers.clone(),
            spoken: Vec::new(),
            held_parts: Vec::new(),
            lanes: Default::default(),
            scenes: state.scenes.clone(),
            agent_next: state.agent_next,
            shows_next: state.shows_next,
            making: state.making.clone(),
            stops_left: state.stops_left,
            brief_summary: state.brief_summary.clone(),
            plan_steps: state.plan_steps.clone(),
            live_steps: state.live_steps.clone(),
            desk: state.desk.clone(),
            plan_progress: state.plan_progress.clone(),
            chat_messages: state.chat_messages.clone(),
            side_chats: state.side_chats.clone(),
            queued_messages: state.queued_messages.clone(),
            activity_turns: state.activity_turns.clone(),
            crew: state.crew.clone(),
            crew_leaving: state.crew_leaving.clone(),
            checks: state.checks.clone(),
            stops: state.stops.clone(),
            needs_items: state.needs_items.clone(),
            agent_works_on: state.agent_works_on.clone(),
            notes_view: state.notes_view.clone(),
            stage_notes: state.stage_notes.clone(),
            reactions: state.reactions.clone(),
            viewer_comments: state.viewer_comments.clone(),
            media: state.media.clone(),
            studying: state.studying.clone(),
            renders: state.renders.clone(),
            storyboard: state.storyboard.clone(),
            cuts: Vec::new(),
            decision: None,
            voice: state.voice.clone(),
            agent_missing: None,
            held: false,
            recording_secs: None,
            recording_snapshot: cecil_agent::recorder::RecordingSnapshot::default(),
            filming: None,
            shoot_end: None,
            active_chat_provider: None,
            active_chat_has_session: false,
            active_chat_message_count: 0,
            swarm_session: None,
            share_links: Vec::new(),
            last_created_share_url: None,
            stage_theme_id: state.settings.stage_theme_id.clone(),
            dock_layout: state.settings.dock_layout,
            scrim_pct: state.settings.scrim_pct,
            persisted_theme_mode: Some(state.settings.theme_mode),
            persisted_theme_preference: Some(state.settings.theme_preference),
            storage_path: state.settings.storage_path.clone(),
            storage_used_label: state.settings.storage_used_label.clone(),
            stop_on_storyboard: true,
            stop_on_rough_cut: true,
            stop_on_color: false,
            stop_on_sound: false,
            selected_agent_app: "Claude Code".to_string(),
            synced_settings: state.settings.clone(),
            approval_mode: ApprovalMode::Ask,
            three_stops: ThreeStops::On,
            board: None,
            settings_rev: 3,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::settings::apply_ui_settings_to_schema;
    use super::*;

    #[test]
    fn a_waiting_stop_shows_a_short_headline_not_the_agents_ask() {
        let ask = "The storyboard is ready (C1): 14 shots, 30 s, 1920\u{d7}1080, music: song.\nBrief: X users\nShape: 16:9 is my guess.\nBans I guessed (which are yours?): never: no glow\nShot 1, 0\u{2013}1.37 s: no footage.";
        assert_eq!(stop_headline("board", ask), "Storyboard: 14 shots, 0:30");
        assert_eq!(
            stop_person_lines(ask).as_deref(),
            Some("Shape: 16:9 is my guess.\nBans I guessed (which are yours?): never: no glow")
        );
        assert_eq!(
            stop_headline("rough", "Rough cut ready. Look it over."),
            "Rough cut ready"
        );
        assert_eq!(stop_person_lines("Rough cut ready."), None);
    }
    use cecil_agent::ServiceConfig;
    use std::time::Duration;

    fn assert_send_sync_clone<T: Send + Sync + Clone>() {}

    pub(super) struct TempDir {
        pub(super) path: PathBuf,
    }

    impl TempDir {
        pub(super) fn new(tag: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "cecil-live-bridge-{tag}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create temp workspace");
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn agent_app_is_found_in_home_tool_folders_when_opened_from_finder() {
        use std::os::unix::fs::PermissionsExt;
        let home = TempDir::new("agent-finder");
        let bin = home.path.join(".local/bin");
        fs::create_dir_all(&bin).expect("bin folder");
        let claude = bin.join("claude");
        fs::write(&claude, "#!/bin/sh\n").expect("stub");
        fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).expect("chmod");
        // The PATH a Finder-opened app gets: no ~/.local/bin in it.
        let mut env = HashMap::from([
            ("HOME".to_string(), home.path.display().to_string()),
            (
                "PATH".to_string(),
                "/usr/bin:/bin:/usr/sbin:/sbin".to_string(),
            ),
        ]);
        assert_eq!(
            cecil_agent::ready::find_provider(ProviderKind::ClaudeCode, &env),
            Some(claude)
        );
        // Its override turns the app off, and the Notes panel then says No agent.
        env.insert("CECIL_CLAUDE".to_string(), "none".to_string());
        assert_eq!(
            cecil_agent::ready::find_provider(ProviderKind::ClaudeCode, &env),
            None
        );
        let mut bridge = BridgeRuntimeState::new();
        bridge.note_agent_start("p1", &AgentStart::Missing("Claude Code".into()));
        assert_eq!(
            bridge.agent_missing.get("p1").map(String::as_str),
            Some("Claude Code")
        );
        bridge.note_agent_start("p1", &AgentStart::Started("Claude Code".into()));
        assert!(bridge.agent_missing.is_empty());
        assert_eq!(tool_words("mcp__cecil__look"), "Looking at frames");
        assert_eq!(tool_words("record"), "Filming");
        // Only a call that writes the plan says so; a call the app cannot tell apart does not.
        assert_eq!(tool_words("notes-plan"), "Writing the plan");
        assert_eq!(tool_words("notes-wait"), "Waiting for you");
        assert_eq!(tool_words("notes-show"), "Showing you its work");
        assert_eq!(tool_words("mcp__cecil__notes"), "Checking the chat");
        // Agent apps that name every cecil call alike say nothing; cecil.<verb> names still read.
        assert_eq!(known_tool_words("call_mcp_tool"), None);
        assert_eq!(tool_words("cecil.edit"), "Editing");
        assert_eq!(tool_words("mcp_cecil_app_check"), "Checking the video");
        assert!(is_cecil_wrapper_tool("MCP Tool notes"));
        assert!(is_cecil_wrapper_tool("MCP Tool edit"));
        assert!(!is_cecil_wrapper_tool("Bash"));
        assert_eq!(
            crate::markdown::parse_inline("**Look:** `hello`").plain,
            "Look: hello"
        );
        // A test app's agent stays in its own data folder; the person's app passes none.
        let home_s = home.path.display().to_string();
        let own = home_data_dir(&home.path);
        assert_eq!(agent_mcp_args(&own, Some(&home_s)), vec!["mcp"]);
        let other = home.path.join("tmp-data");
        assert_eq!(
            agent_mcp_args(&other, Some(&home_s)),
            vec![
                "--data-dir".to_string(),
                other.display().to_string(),
                "mcp".to_string()
            ]
        );
        // cecil tools the agent has in its own settings follow the same folder.
        let env = std::collections::HashMap::from([("PATH".to_string(), "/bin".to_string())]);
        let given = agent_process_env(&other, &env);
        assert_eq!(given["CECIL_DATA_DIR"], other.display().to_string());
        assert_eq!(given["PATH"], "/bin");
    }

    #[test]
    fn notes_view_links_note_states_and_lists_stopped_edits() {
        let state = AgentState {
            notes: vec![
                json!({ "id": "N1", "text": "tighten", "time": 1.0, "status": "addressed", "always": true }),
            ],
            stopped: vec![
                json!({ "id": "S1", "noteId": "N1", "summary": "delete Logo", "agent": "Claude" }),
            ],
            ..AgentState::default()
        };
        let messages = project_chat_messages(None, &state, &[], "p", false);
        let view = project_notes_view(&state, &messages);
        assert_eq!(
            view.notes,
            vec![NoteRow {
                id: "N1".into(),
                message_id: "note-N1".into(),
                status: NoteStatus::Fixed,
                always: true,
            }]
        );
        assert_eq!(view.stopped[0].note_text.as_deref(), Some("tighten"));
        assert_eq!(view.stopped[0].agent, "Claude");
    }

    #[test]
    fn good_and_bad_marks_are_saved_as_reactions_and_come_back_as_ticks() {
        // A mark while playing covers the seconds before the press, in the shown scene.
        let input = reaction_input("p1", 5.0, ReactionKind::Bad, true, Some("s2"));
        assert_eq!(input["action"], "reactions");
        assert_eq!(input["quiet"], true);
        let entry = &input["entries"][0];
        assert_eq!(
            (
                entry["kind"].as_str(),
                entry["a"].as_f64(),
                entry["b"].as_f64()
            ),
            (Some("bad"), Some(5.0 - REACTION_MARK_LAG_SECS), Some(5.0))
        );
        assert_eq!(entry["scene"], "s2");
        let paused = reaction_input("p1", 1.0, ReactionKind::Good, false, None);
        assert_eq!(paused["entries"][0]["a"].as_f64(), Some(1.0));

        // Saved marks come back for the scrub bar; the viewing log's other entries do not.
        let mut state = AgentState::default();
        state.extra.insert(
            "reactions".into(),
            json!({ "entries": [
                { "id": "R1", "kind": "played", "scene": "s2", "a": 0.0, "b": 4.0 },
                { "id": "R2", "kind": "bad", "scene": "s2", "a": 2.0, "b": 5.0 },
                { "id": "R3", "kind": "good", "scene": "s1", "a": 1.0, "b": 1.0 },
            ]}),
        );
        let marks = project_reaction_marks(&state);
        assert_eq!(marks.len(), 2);
        assert_eq!(
            (
                marks[0].kind,
                marks[0].time_secs,
                marks[0].end_secs,
                marks[0].scene_id.as_str()
            ),
            (ReactionKind::Bad, 2.0, Some(5.0), "s2")
        );
        assert_eq!(
            (marks[1].kind, marks[1].end_secs),
            (ReactionKind::Good, None)
        );
    }

    #[test]
    fn studying_shows_what_this_turns_searches_found_and_the_saved_references() {
        let turn = json!({
            "id": "T2", "startedAt": "2026-01-01T00:00:00Z", "lastCallAt": "2026-01-01T00:00:00Z",
            "inspire": [
                { "query": "phone ad", "refs": [
                    { "id": "yt:a", "title": "Phone launch", "maker": "Studio", "duration": 31.0 },
                ]},
                { "query": "watch ad", "refs": [
                    { "id": "yt:b", "title": "Watch reveal", "duration": 12.0 },
                    { "id": "yt:a", "title": "Phone launch" },
                ]},
                { "query": "whoosh", "refs": [
                    { "id": "yt:sssssssssss", "title": "Whoosh", "duration": 2.0, "sound": true },
                    { "id": "yt:qqqqqqqqqqq", "title": "Swish", "duration": 1.0, "sound": true },
                ]},
            ],
        });
        let mut state = AgentState {
            turns: vec![serde_json::from_value(turn).expect("turn")],
            ..AgentState::default()
        };
        state.extra.insert(
            "references".into(),
            json!({ "saved": ["file:x"], "keys": { "x-cut": "file:x" },
                    "takes": { "file:x": "pacing: one hard cut" }, "studied": [] }),
        );
        // A measured sound can be marked use or no and shows the person's mark; one still being
        // measured cannot.
        let temp = TempDir::new("studying");
        let sounds = temp.path.join("inspire/sounds");
        fs::create_dir_all(&sounds).expect("sounds dir");
        let record = json!({ "id": "yt:sssssssssss", "title": "Whoosh", "channel": "SFX",
            "duration": 2.0, "url": "", "state": "measured", "sound": { "peaks": [0.5],
            "peakAt": 0.1, "start": 0.0, "end": 1.0, "length": 1.0, "onsets": 1 } });
        fs::write(sounds.join("sssssssssss.json"), record.to_string()).expect("record");
        let taste =
            json!({ "liked": [], "rejected": [{ "id": "yt:sssssssssss", "project": "p1" }] });
        fs::write(temp.path.join("sound-taste.json"), taste.to_string()).expect("taste");
        let mut cache = StudyingCache::default();
        let view = studying_view_cached(&mut cache, &temp.path, "p1", &state);
        // The no was said in p1: another project shows no mark, also right after p1 was shown.
        let other = studying_view_cached(&mut cache, &temp.path, "p2", &state);
        assert_eq!((other.found[0].sound, other.found[0].taste), (true, None));
        let found: Vec<(&str, bool, Option<bool>)> = view
            .found
            .iter()
            .map(|f| (f.title.as_str(), f.sound, f.taste))
            .collect();
        assert_eq!(
            found,
            [
                ("Whoosh", true, Some(false)),
                ("Swish", false, None),
                ("Watch reveal", false, None),
                ("Phone launch", false, None)
            ]
        );
        assert_eq!(view.found[2].length_label, format_short_time(12.0));
        assert_eq!(view.saved.len(), 1);
        assert_eq!(
            (view.saved[0].title.as_str(), view.saved[0].take.as_str()),
            ("x-cut", "pacing: one hard cut")
        );
        assert!(view.saved[0].strip_path.is_none());
    }

    #[test]
    fn notes_pinned_on_a_spot_are_placed_on_the_frame() {
        let state = AgentState {
            notes: vec![
                json!({ "id": "N1", "text": "move the logo", "time": 2.0, "status": "open",
                        "area": { "x": 960, "y": 270, "width": 1, "height": 1 },
                        "point": { "x": 960, "y": 270 } }),
                json!({ "id": "N2", "text": "box", "time": 3.0, "status": "seen",
                        "area": { "x": 0, "y": 0, "width": 480, "height": 540 } }),
                json!({ "id": "N3", "text": "no spot", "time": 1.0, "status": "open" }),
                json!({ "id": "N4", "text": "done", "time": 1.0, "status": "resolved",
                        "point": { "x": 10, "y": 10 } }),
            ],
            ..AgentState::default()
        };
        let pins = project_stage_notes(&state, 1920, 1080);
        assert_eq!(pins.len(), 2);
        assert_eq!(
            (
                pins[0].id.as_str(),
                pins[0].x_norm,
                pins[0].y_norm,
                pins[0].w_norm
            ),
            ("N1", 0.5, 0.25, None)
        );
        // A box with no point pins at its middle and keeps its size.
        assert_eq!(
            (
                pins[1].x_norm,
                pins[1].y_norm,
                pins[1].w_norm,
                pins[1].h_norm
            ),
            (0.125, 0.25, Some(0.25), Some(0.5))
        );
    }

    #[test]
    fn turns_carry_changed_layers_revert_and_the_frames_the_agent_looked_at() {
        let turn = |id: &str, started: &str, edits: Vec<Value>, reverted: Option<bool>| {
            cecil_store::AgentTurn {
                id: id.into(),
                started_at: started.into(),
                last_call_at: started.into(),
                calls: 2,
                edits,
                reverted,
                extra: Default::default(),
            }
        };
        let mut state = AgentState {
            turns: vec![
                turn(
                    "T1",
                    "2026-12-16T10:00:00Z",
                    vec![json!({ "before": 3, "after": 4, "ops": 1, "layers": ["L-a", "L-b"] })],
                    None,
                ),
                turn(
                    "T2",
                    "2026-12-16T10:05:00Z",
                    vec![
                        json!({ "before": 4, "after": 5, "ops": 1, "layers": ["L-b"] }),
                        json!({ "before": 5, "after": 6, "ops": 1, "layers": ["L-c", "L-b"] }),
                    ],
                    Some(true),
                ),
            ],
            ..AgentState::default()
        };
        // A look during T1 (10:01), saved with when it looked.
        let at = iso_epoch_secs("2026-12-16T10:01:00Z").unwrap() * 1000;
        state.looks.insert(
            "s1".into(),
            json!({ "mode": "sheet", "rev": 4, "at": at,
                    "frames": [{ "scene": "s1", "time": 2.0 }, { "scene": "s1", "time": 0.5 }] }),
        );
        let mut doc = cecil_schema::create_document();
        doc.scenes = vec![cecil_schema::create_scene_with_id("s1")];
        doc.scenes[0].name = "Intro".into();

        let turns = project_activity_turns(&state, &doc);
        let (t2, t1) = (&turns[0], &turns[1]);
        assert_eq!(t1.changed_layer_ids, ["L-a", "L-b"]);
        assert_eq!((t1.after_rev, t1.can_revert), (4, true));
        assert_eq!(t2.changed_layer_ids, ["L-b", "L-c"]);
        assert_eq!((t2.after_rev, t2.can_revert), (6, false));
        let looked: Vec<(f64, &str, &str)> = t1
            .looked
            .iter()
            .map(|f| (f.time_secs, f.scene_id.as_str(), f.label.as_str()))
            .collect();
        assert_eq!(looked, [(0.5, "s1", "Intro"), (2.0, "s1", "Intro")]);
        assert!(t2.looked.is_empty());
    }

    #[test]
    fn layer_boxes_are_fractions_of_the_scene_and_sound_has_none() {
        let mut layer = cecil_schema::create_layer_with_id(LayerType::Rectangle, "L1");
        layer.x = 480.0;
        layer.y = 270.0;
        layer.width = 960.0;
        layer.height = 540.0;
        layer.scale_x = 0.5;
        layer.scale_y = 0.5;
        // Half size, grown around its middle: a quarter of the frame, centered.
        assert_eq!(
            layer_frame_box(&layer, 1920.0, 1080.0),
            Some([0.375, 0.375, 0.25, 0.25])
        );
        layer.layer_type = LayerType::Audio;
        assert_eq!(layer_frame_box(&layer, 1920.0, 1080.0), None);
    }

    #[test]
    fn another_projects_waiting_stop_is_read_again_only_when_its_file_changes() {
        let temp = TempDir::new("elsewhere");
        let path = temp.path.join("p2.json");
        let stop = |status: &str| {
            json!({ "stops": [{ "id": "S1", "kind": "rough", "status": status,
                "question": "Approve the rough cut?", "askedAt": "2026-12-16T00:00:00Z", "rev": 3 }] })
            .to_string()
        };
        fs::write(&path, stop("waiting")).expect("write state");
        let mut bridge = BridgeRuntimeState::new();
        let first = bridge.elsewhere_needs(&path, "p2");
        assert_eq!(first.len(), 1);
        assert_eq!(
            (first[0].id.as_str(), first[0].kind.as_str()),
            ("S1", "rough")
        );
        assert_eq!(first[0].label, "Should I finish the video like this?");
        // Same size and modified time: the remembered answer, no read.
        let when = fs::metadata(&path)
            .and_then(|m| m.modified())
            .expect("mtime");
        fs::write(&path, stop("waiting").replace("cut?", "cut!")).expect("same size");
        fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|f| f.set_modified(when))
            .expect("keep mtime");
        assert_eq!(bridge.elsewhere_needs(&path, "p2"), first);
        // The answered stop is longer on disk, so the file reads as changed.
        fs::write(&path, stop("approved")).expect("answer it");
        assert!(bridge.elsewhere_needs(&path, "p2").is_empty());
        let missing = temp.path.join("missing.json");
        assert!(bridge.elsewhere_needs(&missing, "p3").is_empty());
        // A round of options waits there too, with its names for the notification's buttons.
        let round = json!({ "tries": [{ "id": "T1", "kind": "question", "status": "waiting",
            "question": "Which ending?", "options": [{ "letter": "A", "name": "Ring out" }] }] });
        fs::write(&path, round.to_string()).expect("ask a round");
        let asked = bridge.elsewhere_needs(&path, "p2");
        assert_eq!((asked[0].id.as_str(), asked[0].options.len()), ("T1", 1));
    }

    #[test]
    fn dismissed_needs_stay_hidden_across_sync_and_allow_new_ids() {
        let mut state = AppState::demo_populated();
        let dismissed = NeedsItem {
            id: "C1".to_string(),
            label: "Checkpoint review requested".to_string(),
            detail: "Harbor".to_string(),
            kind: "stop".to_string(),
            project_id: "p2".to_string(),
            elsewhere: true,
            options: Vec::new(),
        };
        let newer = NeedsItem {
            id: "C2".to_string(),
            ..dismissed.clone()
        };
        state.dismissed_needs = vec![dismissed.target()];
        let mut payload = WorkspaceSyncPayload::from_state(&state);
        payload.needs_items = vec![dismissed, newer.clone()];
        payload.apply_to(&mut state);
        assert_eq!(state.needs_items, vec![newer]);

        // The idea on the big picture stays there too, until another round asks.
        let mut asks = AppState::demo_decision_try();
        let mut payload = WorkspaceSyncPayload::from_state(&asks);
        payload.active_project = Some(asks.project.clone());
        payload.decision = asks.decision.clone();
        let watched = |state: &AppState| state.decision.as_ref().map(|d| d.watched_index);
        asks.decision.as_mut().expect("a round").watched_index = 2;
        payload.apply_to(&mut asks);
        assert_eq!(watched(&asks), Some(2));
        payload.decision.as_mut().expect("a round").target.item_id = "T2".to_string();
        payload.apply_to(&mut asks);
        assert_eq!(watched(&asks), Some(0));
    }

    pub(super) async fn wait_for_sync_until<F>(
        bridge: &LiveDesktopBridge,
        wake: &mut broadcast::Receiver<()>,
        predicate: F,
    ) -> (WorkspaceSyncPayload, Option<Document>)
    where
        F: Fn(&WorkspaceSyncPayload, Option<&Document>) -> bool,
    {
        // Time and not a count: every wake would use one up on a busy machine.
        let until = tokio::time::Instant::now() + Duration::from_secs(20);
        while tokio::time::Instant::now() < until {
            for ev in bridge.drain_events() {
                if let LiveEvent::WorkspaceSynced {
                    state_patch,
                    active_document,
                } = ev
                    && predicate(&state_patch, active_document.as_ref())
                {
                    return (state_patch, active_document);
                }
            }
            let _ = tokio::time::timeout(Duration::from_millis(150), wake.recv()).await;
        }
        panic!("timed out waiting for matching WorkspaceSynced event");
    }

    #[test]
    fn activity_and_check_wording_is_plain() {
        let said = |why: &str| json!({ "summary": why });
        assert_eq!(edit_words(&[json!({})], 1), "1 thing");
        assert_eq!(edit_words(&[json!({}), json!({})], 26), "26 things");
        assert_eq!(
            edit_words(&[said("the title comes in")], 4),
            "the title comes in"
        );
        let edits = [
            said("cut to the beat"),
            said("the title comes in"),
            json!({}),
        ];
        assert_eq!(edit_words(&edits, 9), "the title comes in, and 2 more");
        assert_eq!(plain_rule_title("music_hard_stop"), "Music hard stop");
        assert_eq!(plain_rule_title("sfx-restraint"), "SFX restraint");
        let names = vec![("5d2c".to_string(), "toggle-1.ogg".to_string())];
        assert_eq!(
            plain_check_detail("Sound \"/api/media/5d2c.mp3\" repeats 8 times.", &names),
            "Sound \"toggle-1.ogg\" repeats 8 times."
        );
        assert_eq!(
            plain_check_detail("Clip /api/media/zz.mp4 is long", &names),
            "Clip a file is long"
        );
    }

    #[test]
    fn a_finding_repeated_in_each_format_scene_shows_once() {
        let circle = json!({"rule": "duration_band", "severity": "warn", "at": 0.0,
            "message": "Moving circle takes 2s to move."});
        let label = json!({"rule": "default_font", "severity": "warn", "at": 0.0,
            "message": "1 text layer (Scene label) uses Inter."});
        let later = json!({"rule": "duration_band", "severity": "warn", "at": 1.0,
            "message": "Moving circle takes 2s to move."});
        let rows = checks_from_findings(&[circle.clone(), label.clone(), circle, label, later]);
        let titles: Vec<(&str, f64)> = rows
            .iter()
            .map(|c| (c.title.as_str(), c.frame_time_secs))
            .collect();
        assert_eq!(
            titles,
            [
                ("Duration band", 0.0),
                ("Default font", 0.0),
                ("Duration band", 1.0)
            ]
        );
    }

    #[test]
    fn updated_labels_are_relative_words() {
        let now = iso_epoch_secs("2026-12-15T12:00:00.000Z").unwrap();
        assert_eq!(iso_epoch_secs("1970-01-02T00:00:01Z"), Some(86_401));
        let label = |iso: &str| friendly_updated_label(iso, now);
        assert_eq!(label("2026-12-15T11:59:30.000Z"), "Just now");
        assert_eq!(label("2026-12-15T11:15:00.000Z"), "45 min ago");
        assert_eq!(label("2026-12-15T09:00:00.000Z"), "3 hours ago");
        assert_eq!(label("2026-12-14T10:00:00.000Z"), "Yesterday");
        assert_eq!(label("2026-12-11T12:00:00.000Z"), "4 days ago");
        assert_eq!(label("2026-11-30T12:00:00.000Z"), "2 weeks ago");
        assert_eq!(label("2026-09-01T12:00:00.000Z"), "3 months ago");
        assert_eq!(label("2025-06-01T12:00:00.000Z"), "1 year ago");
        assert_eq!(label("not a date"), "Just now");
    }

    #[test]
    fn bridge_is_clone_send_sync() {
        assert_send_sync_clone::<LiveDesktopBridge>();
    }

    /// A project with a broken layer stands on Home by its name, opens nowhere and is never opened
    /// by itself, also when it was the one left open.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_project_that_does_not_read_is_shown_and_never_opened() {
        let temp = TempDir::new("broken");
        let mut cfg = ServiceConfig::new(&temp.path);
        cfg.no_outside = true;
        let service = AgentService::open(cfg).expect("service");
        for name in ["Fine", "Party"] {
            let mut document = cecil_schema::create_document();
            (document.id, document.name) = (name.to_lowercase(), name.to_string());
            let made = service.store().create_project(document, None).await;
            made.expect("project");
        }
        let file = service.store().store_path().to_path_buf();
        drop(service);
        let mut store: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).expect("store")).expect("json");
        for project in store["projects"].as_array_mut().expect("projects") {
            if project["document"]["id"] == "party" {
                project["document"]["scenes"][0]["duration"] = json!("long");
            }
        }
        std::fs::write(&file, store.to_string()).expect("write");

        let mut cfg = ServiceConfig::new(&temp.path);
        cfg.no_outside = true;
        let service = AgentService::open(cfg).expect("service");
        let left_open = service.current_project().set(Some("party".to_string()));
        left_open.expect("open one");
        let mut runtime = BridgeRuntimeState::new();
        let (patch, document) = build_workspace_snapshot_inner(&service, &mut runtime).await;
        assert_eq!(document.expect("the other one").id, "fine");
        let shown = |p: &ProjectMeta| (p.title.clone(), p.opens());
        let shown: Vec<_> = patch.projects.iter().map(shown).collect();
        assert_eq!(
            shown,
            [("Fine".to_string(), true), ("Party".to_string(), false)]
        );
        assert_ne!(patch.projects[1].id, "party");
        let mut state = AppState::demo_empty_1s();
        state.projects = patch.projects;
        assert_eq!(crate::projects::listed_videos(&state).len(), 2);
        assert_eq!(crate::projects::newest_videos(&state, 8).len(), 1);

        // Nor does Home look empty when nothing in the file reads.
        std::fs::write(&file, "{\"projects\": [").expect("write");
        let (patch, document) = build_workspace_snapshot_inner(&service, &mut runtime).await;
        let shown: Vec<_> = patch.projects.iter().map(|p| p.opens()).collect();
        assert_eq!((shown, document.is_none()), (vec![false], true));
    }

    #[test]
    fn clean_empty_state_has_zero_fake_projects_or_chat() {
        let a11y = DisplayAccessibilityState {
            reduce_motion: false,
            reduce_transparency: false,
            is_dark_appearance: true,
            ..DisplayAccessibilityState::default()
        };
        let state = build_clean_empty_state(&a11y, None, "/tmp/empty".to_string());
        assert_eq!(state.stage_mode, StageMode::NewVideo);
        assert!(state.projects.is_empty());
        assert!(state.chat_messages.is_empty());
        assert!(state.layers.is_empty());
        assert!(state.renders.is_empty());
        assert!(!state.drawer_open);
        assert!(!state.timeline_open);
    }

    #[test]
    fn live_bridge_dispatches_real_commands_and_external_edits() {
        // Workers get the app's own stack size: the edit path is deep in a debug build.
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_stack_size(cecil_agent::WORKER_STACK)
            .enable_all()
            .build()
            .expect("test runtime")
            .block_on(async {
                let temp = TempDir::new("e2e");
                let mut cfg = ServiceConfig::new(&temp.path);
                cfg.no_outside = true;
                let service = Arc::new(AgentService::open(cfg).expect("open AgentService"));

                let bridge = LiveDesktopBridge::start(
                    Arc::clone(&service),
                    tokio::runtime::Handle::current(),
                );
                let mut wake = bridge.subscribe_wake();

                // 1. Create a real project from a prompt.
                bridge.send(UiCommand::CreateProject {
                    prompt: "5 second product launch opener".to_string(),
                    aspect_label: "9:16 Vertical".to_string(),
                    fps: 30,
                    starter: None,
                    attachments: Vec::new(),
                });
                let (patch, doc) = wait_for_sync_until(&bridge, &mut wake, |p, d| {
                    d.is_some() && !p.chat_messages.is_empty()
                })
                .await;
                let doc = doc.expect("active document after create");
                assert_eq!(patch.projects.len(), 1);
                assert_eq!(doc.scenes[0].width, 1080.0);
                assert_eq!(doc.scenes[0].height, 1920.0);
                assert_eq!(patch.brief_summary, "5 second product launch opener");
                assert_eq!(patch.chat_messages.len(), 1);
                let pid = doc.id.clone();

                // 2. External agent edit wakes the bridge automatically and updates layers.
                let edit_resp = service
                    .call(
                        ToolVerb::Edit,
                        json!({
                            "project": pid,
                            "ops": [{
                                "op": "add_text",
                                "name": "Headline",
                                "text": "Live Engine",
                                "width": 600,
                                "height": 80
                            }]
                        }),
                        CallerContext::for_channel("mcp"),
                    )
                    .await
                    .expect("external edit");
                assert!(edit_resp.ok);
                // The call is written down just after its edit is, so it may come one sync later.
                // So do the findings: the check runs beside the syncs.
                let (patch_after_edit, doc_after_edit) =
                    wait_for_sync_until(&bridge, &mut wake, |p, _| {
                        p.layers.len() == 1
                            && p.checks.is_some()
                            && p.crew.first().is_some_and(|agent| !agent.recent.is_empty())
                    })
                    .await;
                assert_eq!(patch_after_edit.layers[0].name, "Live Engine");
                let (done, mut checked) = mpsc::unbounded_channel();
                let mut own = BridgeRuntimeState::new();
                own.check_worker = Some(CheckWorker {
                    service: Arc::clone(&service),
                    rt: tokio::runtime::Handle::current(),
                    done,
                    running: false,
                });
                assert!(own.checks_of(&pid, 2).is_none(), "nobody waits for it");
                assert!(own.checks_of(&pid, 3).is_none(), "one check at a time");
                let first = checked.recv().await.expect("the finished check");
                assert_eq!(first.0, (pid.clone(), 2));
                assert!(checked.try_recv().is_err());
                own.keep_checks(first);
                assert!(own.checks_of(&pid, 2).is_some());
                assert_eq!(doc_after_edit.expect("doc").scenes[0].layers.len(), 1);
                // The agent shows on the crew card with its latest call, also when it works alone.
                let agent = patch_after_edit
                    .crew
                    .first()
                    .expect("the agent on the crew card");
                assert_eq!(agent.recent.first().map(|c| c.verb.as_str()), Some("edit"));
                assert_eq!(
                    (
                        agent_app_label("claude-code"),
                        agent_app_label("codex-mcp-client")
                    ),
                    ("Claude Code", "Codex")
                );

                // A file the person adds joins the video's media; a broken one is refused by name.
                let (logo, broken) = (temp.path.join("logo.svg"), temp.path.join("bad.png"));
                let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="6"/>"#;
                std::fs::write(&logo, svg).unwrap();
                std::fs::write(&broken, b"no picture").unwrap();
                bridge.import_files(vec![logo, broken], FilesFor::Message);
                // Pasted files then go with the message: by name for people, with the address for
                // the agent.
                let (mut files, mut in_media) = (Vec::new(), false);
                for _ in 0..40 {
                    for event in bridge.drain_events() {
                        match event {
                            LiveEvent::MessageFiles {
                                project_id,
                                files: added,
                            } if project_id == pid => files = added,
                            LiveEvent::WorkspaceSynced { state_patch, .. } => {
                                in_media |= state_patch.media.iter().any(|m| m.name == "logo.svg");
                            }
                            _ => {}
                        }
                    }
                    if in_media && !files.is_empty() {
                        break;
                    }
                    let _ = tokio::time::timeout(Duration::from_millis(150), wake.recv()).await;
                }
                assert!(in_media, "the pasted file joins the video's media");
                assert_eq!(files.len(), 1);
                assert!(files[0].src.starts_with("/api/media/"));
                let note = message_with_files("As the end card", &files);
                assert!(note.ends_with(&format!("logo.svg ({})", files[0].src)));
                assert_eq!(
                    without_addresses(&note),
                    "As the end card\nAttached files: logo.svg"
                );

                // 3. Send a frame-pinned chat note.
                bridge.send(UiCommand::SendChat {
                    text: "Tighten the fade".to_string(),
                    frame_time: Some(1.5),
                });
                let (patch_after_message, _) = wait_for_sync_until(&bridge, &mut wake, |p, _| {
                    p.chat_messages
                        .iter()
                        .any(|m| m.is_about_frame && m.text == "Tighten the fade")
                })
                .await;
                assert!(
                    patch_after_message
                        .chat_messages
                        .iter()
                        .any(|m| m.is_about_frame && m.text == "Tighten the fade")
                );

                // 3b. A note pinned on a spot of the frame comes back as a pin; a bad mark as a tick.
                bridge.send(UiCommand::SendSpotMessage {
                    text: "Logo here".to_string(),
                    time: 1.0,
                    x: 540,
                    y: 480,
                });
                let (patch_pinned, _) =
                    wait_for_sync_until(&bridge, &mut wake, |p, _| !p.stage_notes.is_empty()).await;
                let pin = &patch_pinned.stage_notes[0];
                assert_eq!(
                    (pin.x_norm, pin.y_norm, pin.text.as_str()),
                    (0.5, 0.25, "Logo here")
                );
                let scene_id = doc.scenes[0].id.clone();
                // The viewing log goes in one quiet batch; the person never sees it as ticks.
                bridge.send(UiCommand::LogViewing {
                    project_id: pid.clone(),
                    entries: vec![
                        json!({ "kind": "played", "scene": scene_id, "a": 0.0, "b": 2.0 }),
                        json!({ "kind": "again", "scene": scene_id, "a": 0.5, "b": 2.0 }),
                    ],
                });
                bridge.send(UiCommand::MarkReaction {
                    time_secs: 1.0,
                    kind: ReactionKind::Bad,
                    playing: false,
                    scene_id: Some(scene_id),
                });
                let (patch_marked, _) =
                    wait_for_sync_until(&bridge, &mut wake, |p, _| !p.reactions.is_empty()).await;
                assert_eq!(patch_marked.reactions[0].kind, ReactionKind::Bad);
                assert_eq!(patch_marked.reactions.len(), 1);
                let logged = service.agent_state().read(&pid).await.expect("agent state");
                let kinds: Vec<&str> = logged.extra["reactions"]["entries"]
                    .as_array()
                    .map(|list| list.iter().filter_map(|e| e["kind"].as_str()).collect())
                    .unwrap_or_default();
                assert_eq!(kinds, ["played", "again", "bad"]);

                // 4. Undo last edit restores empty layer list.
                bridge.send(UiCommand::UndoLastEdit);
                let (patch_undone, _) =
                    wait_for_sync_until(&bridge, &mut wake, |p, _| p.layers.is_empty()).await;
                assert!(patch_undone.layers.is_empty());

                // 4b. Redo brings the layer back.
                bridge.send(UiCommand::RedoLastEdit);
                let (patch_redone, _) =
                    wait_for_sync_until(&bridge, &mut wake, |p, _| !p.layers.is_empty()).await;
                assert!(!patch_redone.layers.is_empty());
                bridge.send(UiCommand::UndoLastEdit);
                // It says so in plain words, without turn or version numbers.
                // The words about the redo can still be on their way.
                let mut told = None;
                for _ in 0..400 {
                    told = bridge
                        .drain_events()
                        .into_iter()
                        .find_map(|event| match event {
                            LiveEvent::StatusFlash(words) if !words.contains("put") => Some(words),
                            _ => None,
                        });
                    if told.is_some() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                assert_eq!(told.as_deref(), Some("Okay, I took that change back."));

                // 5. Toggle hold on and off.
                bridge.send(UiCommand::ToggleHold { held: true });
                let (patch_held, _) = wait_for_sync_until(&bridge, &mut wake, |p, _| p.held).await;
                assert!(patch_held.held);

                bridge.send(UiCommand::ToggleHold { held: false });
                let (patch_unheld, _) =
                    wait_for_sync_until(&bridge, &mut wake, |p, _| !p.held).await;
                assert!(!patch_unheld.held);

                // 6. Save appearance and verify persistence across fresh AgentService::open.
                bridge.send(UiCommand::SaveAppearance {
                    theme_mode: ThemeMode::Light,
                    stage_theme_id: "mist-pine".to_string(),
                    dock_layout: DockLayout::SplitIslands,
                    scrim_pct: 34,
                });
                let (patch_appearance, _) = wait_for_sync_until(&bridge, &mut wake, |p, _| {
                    p.stage_theme_id == "mist-pine"
                        && p.dock_layout == DockLayout::SplitIslands
                        && p.scrim_pct == 34
                })
                .await;
                assert_eq!(
                    patch_appearance.persisted_theme_mode,
                    Some(ThemeMode::Light)
                );

                let reopened = AgentService::open(ServiceConfig::new(&temp.path)).expect("reopen");
                let persisted = reopened.dashboard_state().settings();
                assert_eq!(persisted.appearance.pinned_stage_id, "mist-pine");
                assert_eq!(persisted.appearance.dock_layout, DockLayoutId::SplitIslands);
                assert_eq!(persisted.appearance.scrim_opacity, 34);
                assert_eq!(
                    read_persisted_theme_mode(&temp.path),
                    Some(ThemeMode::Light)
                );

                // 6b. An agent picks the app icon; the window follows.
                service
                    .call(
                        ToolVerb::Project,
                        json!({ "action": "settings", "appearance": { "appIcon": "slate" } }),
                        CallerContext::for_channel("mcp"),
                    )
                    .await
                    .expect("pick the app icon");
                let icon_of = |p: &WorkspaceSyncPayload| p.synced_settings.app_icon;
                wait_for_sync_until(&bridge, &mut wake, |p, _| {
                    icon_of(p) == cecil_schema::AppIcon::Slate
                })
                .await;

                // 7. Create and revoke a real share link.
                bridge.send(UiCommand::CreateShare {
                    role: "comment".to_string(),
                    label: "Client review".to_string(),
                });
                let (patch_share, _) =
                    wait_for_sync_until(&bridge, &mut wake, |p, _| p.share_links.len() == 1).await;
                let share_id = patch_share.share_links[0].id.clone();

                bridge.send(UiCommand::RevokeShare { share_id });
                let (patch_revoked, _) =
                    wait_for_sync_until(&bridge, &mut wake, |p, _| p.share_links.is_empty()).await;
                assert!(patch_revoked.share_links.is_empty());

                // 8. Decision overlay: open a real try round via notes verb and answer it via bridge.
                service
                    .call(
                        ToolVerb::Notes,
                        json!({
                            "action": "tries",
                            "project": pid,
                            "question": "Which title cut?",
                            "options": ["Snappy wipe", "Soft fade"]
                        }),
                        CallerContext::for_channel("mcp"),
                    )
                    .await
                    .expect("create try round");
                let (patch_dec, _) =
                    wait_for_sync_until(&bridge, &mut wake, |p, _| p.decision.is_some()).await;
                let dec = patch_dec.decision.expect("open try decision");
                assert_eq!(dec.question, "Which title cut?");
                assert_eq!(dec.options.len(), 2);

                // Neither another project's round nor a yes that names no option is an answer.
                for (project, choice) in [("other", Some(0)), (pid.as_str(), None), (&pid, Some(7))]
                {
                    let target = DecisionTarget::new(project, dec.target.item_id.clone());
                    let yes = Some(true);
                    let refused =
                        answer_decision_live(&service, &target, dec.kind, choice, yes, false, None);
                    assert!(refused.await.is_err());
                }

                bridge.send(UiCommand::AnswerDecision {
                    target: dec.target.clone(),
                    kind: dec.kind,
                    choice_index: Some(1),
                    approved: Some(true),
                    always: false,
                    note: Some("Prefer soft fade".to_string()),
                });
                let (patch_dec_done, _) =
                    wait_for_sync_until(&bridge, &mut wake, |p, _| p.decision.is_none()).await;
                assert!(patch_dec_done.decision.is_none());
                let answered = service.agent_state().read(&pid).await.expect("state");
                assert_eq!(list_tries(&answered)[0]["pick"], "B");
                // The same question again, from an old notification: nothing changes.
                let (told, was_told) = tokio::sync::oneshot::channel();
                bridge.answer_notice(
                    cecil_platform::notify::NotifyAnswer {
                        source: serde_json::to_string(&NoticeSource::Question {
                            kind: dec.kind,
                            target: dec.target.clone(),
                        })
                        .expect("source"),
                        action: cecil_platform::notify::NotifyAction::Button("pick-0".into()),
                    },
                    move |project| {
                        let _ = told.send(project);
                    },
                );
                assert_eq!(was_told.await.as_deref(), Ok(pid.as_str()));
                let after = service.agent_state().read(&pid).await.expect("state");
                assert_eq!(list_tries(&after)[0]["pick"], "B");

                // 9. Trash and restore project.
                bridge.send(UiCommand::TrashProject {
                    project_id: pid.clone(),
                });
                let (patch_trashed, doc_trashed) =
                    wait_for_sync_until(&bridge, &mut wake, |p, d| {
                        d.is_none() && p.projects.iter().any(|item| item.id == pid && item.trashed)
                    })
                    .await;
                assert!(doc_trashed.is_none());
                assert!(
                    patch_trashed
                        .projects
                        .iter()
                        .any(|p| p.id == pid && p.trashed)
                );

                bridge.send(UiCommand::RestoreProject {
                    project_id: pid.clone(),
                });
                let (patch_restored, doc_restored) =
                    wait_for_sync_until(&bridge, &mut wake, |p, d| {
                        d.is_some()
                            && p.projects
                                .iter()
                                .any(|item| item.id == pid && !item.trashed)
                    })
                    .await;
                assert!(doc_restored.is_some());
                assert!(
                    patch_restored
                        .projects
                        .iter()
                        .any(|p| p.id == pid && !p.trashed)
                );
            });
    }

    #[test]
    fn apply_to_preserves_layer_and_storyboard_selection() {
        let mut state = AppState::demo_populated();
        // User selects layer 2 and storyboard shot 2.
        for (idx, layer) in state.layers.iter_mut().enumerate() {
            layer.selected = idx == 2;
        }
        for (idx, shot) in state.storyboard.iter_mut().enumerate() {
            shot.selected = idx == 1;
        }

        // Incoming background sync picks the first layer and the first shot.
        let mut fresh_layers = state.layers.clone();
        for (idx, layer) in fresh_layers.iter_mut().enumerate() {
            layer.selected = idx == 0;
        }
        let mut fresh_shots = state.storyboard.clone();
        for (idx, shot) in fresh_shots.iter_mut().enumerate() {
            shot.selected = idx == 0;
        }

        let mut payload = WorkspaceSyncPayload::from_state(&state);
        payload.layers = fresh_layers;
        payload.storyboard = fresh_shots;
        payload.recording_secs = Some(65);

        // The window changed a setting after save 3: this older snapshot must not undo it.
        let saved_pct = state.settings.scrim_pct;
        state.settings.scrim_pct = saved_pct + 9;
        payload.apply_keeping_newer_settings(&mut state, 4);
        assert_eq!(state.settings.scrim_pct, saved_pct + 9);
        payload.apply_keeping_newer_settings(&mut state, 3);
        assert_eq!(state.settings.scrim_pct, saved_pct);

        // A running recording shows on the top bar with its time.
        assert!(state.recording && state.recording_elapsed_secs == 65);

        // A clip cecil films of a page is not the person's recording.
        let mut films = payload.clone();
        films.recording_snapshot.active = true;
        films.recording_snapshot.take = true;
        films.apply_to(&mut state);
        assert!(!state.recording && !state.recorder_snapshot.active);

        // A shoot shows on its own video, and any other screen has a way to it.
        let other = crate::fixtures::fixture("filming").expect("the fixture");
        films.filming = other.filming.clone();
        let shoot = films.filming.as_mut().expect("a shoot");
        shoot.project = "another".into();
        films.apply_to(&mut state);
        assert!(state.filming.is_none() && state.films_out_of_sight().is_some());
        let open = state.project.id.clone();
        films.filming.as_mut().expect("a shoot").project = open;
        films.apply_to(&mut state);
        assert!(state.films_on_stage() && state.films_out_of_sight().is_none());
        films.filming = None;
        films.apply_to(&mut state);
        assert!(state.films_out_of_sight().is_none());
        assert!(state.layers[2].selected);
        assert!(!state.layers[0].selected);
        assert!(state.storyboard[1].selected);
        assert!(!state.storyboard[0].selected);

        // A new question opens over Home; once known, later syncs leave the person on Home.
        payload.decision = AppState::demo_decision_try().video.decision;
        state.stage_mode = StageMode::NewVideo;
        payload.apply_to(&mut state);
        assert!(matches!(state.stage_mode, StageMode::Decision(_)));
        state.stage_mode = StageMode::NewVideo;
        payload.apply_to(&mut state);
        assert_eq!(state.stage_mode, StageMode::NewVideo);
    }

    #[test]
    fn questions_saves_and_failures_are_told_unless_turned_off() {
        use cecil_platform::notify::NotifyKind::{Error, Quiet, Request, Saved};
        let wanted = |stored: Value| {
            let (settings, dropped) = cecil_schema::load_settings(&stored);
            assert!(dropped.is_empty(), "{dropped:?}");
            [Request, Saved, Error, Quiet].map(|kind| notice_wanted(kind, &settings.notify))
        };
        // Every file cecil saved before the switch existed holds "quiet": false.
        let old = json!({ "notify": { "quiet": false } });
        assert_eq!(wanted(old), [true, true, true, false]);
        let off = json!({ "notify": { "quiet": true, "needsYou": false } });
        assert_eq!(wanted(off), [false, false, false, true]);

        // Both switches survive the way to the file and back.
        let ui = SettingsState {
            notify_needs_you: false,
            trackpad_taps: false,
            ..SettingsState::default()
        };
        let mut dash = cecil_schema::DashboardSettings::default();
        apply_ui_settings_to_schema(&ui, &mut dash);
        let file = serde_json::to_value(&dash).expect("settings as JSON");
        let (back, _) = cecil_schema::load_settings(&file);
        assert!(!back.notify.needs_you && !back.notify.taps);
    }

    #[test]
    fn only_exports_the_person_waits_for_bring_a_notification() {
        let renders = Path::new("/data/renders");
        let done = |path: &str| {
            json!({ "type": "render_completed", "projectId": "p1", "outputPath": path,
                "durationSecs": 46.0 })
        };
        let job = |quality: &str| json!({ "quality": quality, "previewFast": false });
        let told = |event: &Value, quality: &str, asked: bool| {
            export_notice(event, Some(&job(quality)), "Reel", renders, asked)
        };
        let inside = done("/data/renders/r1.mp4");
        assert_eq!(told(&inside, "draft", false), None);
        let mine = told(&inside, "draft", true).expect("asked in the window");
        assert_eq!(mine.body, "46 seconds.");
        assert!(told(&inside, "final", false).is_some());
        let movies = told(&done("/me/Movies/r1.mp4"), "draft", false).expect("saved for them");
        assert_eq!(movies.body, "46 seconds, in Movies.");
        let failed = json!({ "type": "render_failed", "projectId": "p1", "error": "disk full" });
        assert_eq!(told(&failed, "draft", false), None);
        let failed = told(&failed, "final", false).expect("a final that failed");
        assert_eq!(failed.title, "Reel didn't save");
    }

    #[test]
    fn model_lists_propagates_watches_video_to_app_state() {
        use cecil_agent::provider_models::{ModelList, ProviderModel};

        let mut cache = ModelCache::default();
        let key = BinaryKey {
            path: "/bin/agy".to_string(),
            size: 128,
            modified_ms: 42,
        };
        cache.put(
            ProviderKind::Agy,
            key,
            1_000,
            ModelList {
                models: vec![
                    ProviderModel {
                        id: "gemini-2.5-pro".to_string(),
                        name: "Gemini 2.5 Pro".to_string(),
                        efforts: vec!["low".to_string(), "high".to_string()],
                        variants: Vec::new(),
                        watches_video: true,
                    },
                    ProviderModel {
                        id: "claude-sonnet".to_string(),
                        name: "Claude Sonnet".to_string(),
                        efforts: Vec::new(),
                        variants: Vec::new(),
                        watches_video: false,
                    },
                ],
                default_efforts: vec!["low".to_string()],
            },
        );
        let state = AppState {
            agent_model_lists: model_lists(&cache),
            ..Default::default()
        };
        let agy = state.agent_model_lists.get("agy").expect("agy list");
        assert_eq!(agy.models.len(), 2);
        assert!(agy.models[0].watches_video);
        assert!(!agy.models[1].watches_video);
    }

    /// The live list: the open project's calls since the person wrote, then the running call.
    #[test]
    fn live_steps_follow_this_turn_and_end_with_the_running_call() {
        use cecil_agent::crew::{CrewCall, CrewSnapshot, LivePresence};
        let call = |verb: &str, project: &str, at: &str| CrewCall {
            agent_id: "a1".into(),
            verb: verb.into(),
            why: Some(format!("{verb} why")),
            ok: verb != "check",
            project_id: Some(project.into()),
            at: at.into(),
            result: (verb == "edit").then(|| "2 changes".into()),
            rev: None,
        };
        let snap = CrewSnapshot {
            left: Vec::new(),
            rules: Default::default(),
            members: Vec::new(),
            touched: Vec::new(),
            live: vec![LivePresence {
                cut_off: false,
                agent_id: "a1".into(),
                name: "Agent".into(),
                color_index: 0,
                color: String::new(),
                kind: "claude".into(),
                project_id: Some("p1".into()),
                phase: "working".into(),
                active_tool: Some("look".into()),
                focused_scene: None,
                focused_layer: None,
                time_seconds: None,
                running: 1,
                at: String::new(),
                why: Some("see the cut".into()),
                next: None,
                model: None,
                role: None,
                work: None,
            }],
            activity: Vec::new(),
            calls: vec![
                call("status", "p1", "2026-12-18T10:00:00.000Z"),
                call("edit", "p1", "2026-12-18T10:05:00.250Z"),
                call("edit", "p2", "2026-12-18T10:06:00Z"),
                call("check", "p1", "2026-12-18T10:07:00+00:00"),
            ],
        };
        let since = iso_ms("2026-12-18T10:05:00.100Z");
        let steps = live_work_steps(&snap, None, "p1", since);
        let words: Vec<&str> = steps.iter().map(|s| s.summary.as_str()).collect();
        assert_eq!(
            words,
            ["Editing", "Checking the video", "Looking at frames"]
        );
        assert_eq!(steps[0].result, "2 changes");
        assert!(steps[1].failed && steps[1].done);
        // A refused edit is gone once the same agent tried again; the last one stays.
        let tries = |oks: &[(&str, bool)]| -> Vec<bool> {
            let calls: Vec<CrewCall> = (oks.iter().enumerate())
                .map(|(at, (agent, ok))| CrewCall {
                    agent_id: (*agent).into(),
                    ok: *ok,
                    ..call("edit", "p1", &format!("2026-12-18T10:08:0{at}Z"))
                })
                .collect();
            let steps = chat_feed::call_steps(&calls, "p1", None, None);
            steps.iter().map(|step| step.failed).collect()
        };
        assert_eq!(tries(&[("a", false), ("a", false), ("a", true)]), [false]);
        assert_eq!(tries(&[("a", false), ("b", true)]), [true, false]);
        assert_eq!(
            tries(&[("a", true), ("a", false), ("a", false)]),
            [false, true]
        );
        assert!(!steps[2].done && steps[2].detail == "see the cut");
        assert_eq!(
            running_call_line(&snap, "p1").as_deref(),
            Some("Looking at frames: see the cut...")
        );
    }

    #[test]
    fn live_work_steps_merges_agy_tools_and_skips_mcp_wrappers() {
        let mut thread = cecil_agent::chat::ChatThread {
            version: 1,
            id: "c1".into(),
            app: ProviderKind::Agy,
            session: None,
            agent_session: "s1".into(),
            project_id: Some("p1".into()),
            side: None,
            created_at: "2026-12-18T10:00:00Z".into(),
            updated_at: "2026-12-18T10:00:00Z".into(),
            run_ended_at: None,
            messages: Vec::new(),
            queued: Vec::new(),
            permissions: Vec::new(),
            routing: Default::default(),
            state: ChatRunState::Running,
            active_tool: Some("run_command".into()),
            streaming_words: String::new(),
            error: None,
            last_reply: None,
            waiting: 0,
            next_message: 1,
            next_permission: 1,
            next_queued: 1,
            live_tools: vec![
                cecil_agent::chat::ToolCallSummary {
                    name: "read_file".into(),
                    status: "done".into(),
                    summary: None,
                    target: None,
                    started_at: "2026-12-18T10:01:00Z".into(),
                    finished_at: Some("2026-12-18T10:01:02Z".into()),
                },
                cecil_agent::chat::ToolCallSummary {
                    name: "call_mcp_tool".into(),
                    status: "done".into(),
                    summary: None,
                    target: None,
                    started_at: "2026-12-18T10:01:03Z".into(),
                    finished_at: Some("2026-12-18T10:01:04Z".into()),
                },
                cecil_agent::chat::ToolCallSummary {
                    name: "run_command".into(),
                    status: "running".into(),
                    summary: Some("Look for the song".into()),
                    target: Some("ls -la ~/Downloads ~/Music".into()),
                    started_at: "2026-12-18T10:01:05Z".into(),
                    finished_at: None,
                },
            ],
            run_started_at_ms: None,
        };
        let snap = cecil_agent::crew::CrewSnapshot {
            left: Vec::new(),
            rules: Default::default(),
            members: Vec::new(),
            live: Vec::new(),
            touched: Vec::new(),
            activity: Vec::new(),
            calls: Vec::new(),
        };
        let steps = live_work_steps(&snap, Some(&thread), "p1", None);
        let words: Vec<&str> = steps.iter().map(|s| s.summary.as_str()).collect();
        assert_eq!(words, ["Reading a file", "Running a command"]);
        assert!(steps[0].done && !steps[1].done);
        assert_eq!(steps[1].detail, "Look for the song");
        assert_eq!(steps[1].target, "ls -la ~/Downloads ~/Music");
        assert_eq!(steps[1].places, ["Downloads", "Music"]);

        thread.state = ChatRunState::Ended;
        assert!(live_work_steps(&snap, Some(&thread), "p1", None).is_empty());

        // The chat shows each step after the message it followed, and no step twice.
        let said = |id: &str, role, text: &str, at: &str| cecil_agent::chat::ChatMessage {
            id: id.into(),
            role,
            text: text.into(),
            at: at.into(),
            agent_id: None,
            agent_name: None,
            mentions: Vec::new(),
            tool_calls: Vec::new(),
            earlier_calls: 0,
            project_rev: None,
            terminal: None,
        };
        let cecil_call = |verb: &str, at: &str| cecil_agent::crew::CrewCall {
            agent_id: "a1".into(),
            verb: verb.into(),
            why: None,
            ok: true,
            project_id: Some("p1".into()),
            at: at.into(),
            result: None,
            rev: None,
        };
        let calls = [
            cecil_call("status", "2026-12-18T10:01:04Z"),
            cecil_call("edit", "2026-12-18T10:03:00Z"),
            cecil_call("look", "2026-12-18T10:09:00Z"),
        ];
        let mut asked = said("m1", ChatRole::User, "Go", "2026-12-18T10:00:30Z");
        asked.tool_calls = std::mem::take(&mut thread.live_tools);
        asked.tool_calls[2].finished_at = Some("2026-12-18T10:01:06Z".into());
        asked.tool_calls[0].name = "mcp__cecil__check".into();
        thread.messages = vec![
            asked,
            said(
                "m2",
                ChatRole::Agent,
                "\n\nFound it.",
                "2026-12-18T10:02:00Z",
            ),
        ];
        thread.updated_at = "2026-12-18T10:04:00Z".into();
        let feed = |thread: &cecil_agent::chat::ChatThread| -> Vec<(String, Vec<String>)> {
            project_chat_messages(Some(thread), &AgentState::default(), &calls, "p1", false)
                .into_iter()
                .map(|m| {
                    (
                        m.text,
                        m.work_steps.into_iter().map(|s| s.summary).collect(),
                    )
                })
                .collect()
        };
        let went = |words: &[&str]| words.iter().map(|w| tool_words(w)).collect::<Vec<_>>();
        let first = ("Go".to_string(), went(&["check", "status", "run_command"]));
        assert_eq!(
            feed(&thread),
            [first.clone(), ("Found it.".into(), went(&["edit"]))]
        );
        // While the turn runs, what came after the newest message stands in the live list.
        thread.state = ChatRunState::Running;
        assert_eq!(feed(&thread), [first, ("Found it.".into(), Vec::new())]);

        // A terminal's agent has no turn here: what it did since stands with its newest words.
        let mut there = said("m3", ChatRole::User, "Now look", "2026-12-18T10:08:00Z");
        there.terminal = Some(cecil_agent::chat::FromTerminal {
            app: ProviderKind::Codex,
            session: "t1".into(),
            line: "l1".into(),
        });
        thread.messages.push(there);
        thread.state = ChatRunState::Ended;
        let looked = ("Now look".to_string(), went(&["look"]));
        assert_eq!(feed(&thread).last(), Some(&looked));
        let shown = project_chat_messages(Some(&thread), &AgentState::default(), &[], "p1", false);
        assert_eq!(shown[2].terminal.as_deref(), Some("Codex"));
        assert!(shown[0].can_rewind() && !shown[2].can_rewind());
    }

    #[test]
    fn desk_sound_peaks_reads_sidecar_nonblocking_and_blocks_escapes() {
        let temp = TempDir::new("desk-sound-peaks");
        let outside = TempDir::new("desk-sound-outside");
        let mut cache = DeskSoundPeaksCache::default();

        // 1. Existing `.peaks` sidecar next to a managed audio file produces real normalized bars.
        let song = temp.path.join("track.m4a");
        fs::write(&song, b"fake-m4a-bytes").expect("write song");
        let sidecar_path = PathBuf::from(format!("{}.peaks", song.display()));
        let env = cecil_audio::AudioPeaksEnvelope {
            data: cecil_audio::AudioPeaksSidecar {
                version: cecil_audio::AUDIO_PEAK_VERSION,
                available: true,
                reason: None,
                duration: 2.0,
                seconds_per_peak: 0.01,
                peaks: vec![0.1, 0.25, 0.5, 1.0, 0.4, 0.2],
                largest: None,
            },
            retry_at: 0,
        };
        fs::write(
            &sidecar_path,
            serde_json::to_vec(&env).expect("serialize peaks"),
        )
        .expect("write sidecar");
        let PeaksLookup::Ready(bars) = cache.peaks_for(&temp.path, &song) else {
            panic!("expected ready bars from fresh sidecar");
        };
        assert_eq!(bars.len(), crate::desk::WAVE_BARS);
        assert!(bars.iter().any(|&b| (b - 1.0).abs() < 1e-4));
        assert!(bars.iter().any(|&b| b < 0.3));
        // Second call hits the bounded cache with identical values.
        assert_eq!(cache.peaks_for(&temp.path, &song), PeaksLookup::Ready(bars));

        // 2. Fresh unavailable sidecar (`no-audio`) returns Ready(empty) immediately without
        // requesting async decode.
        let silent = temp.path.join("silent.m4a");
        fs::write(&silent, b"silent-bytes").expect("write silent");
        let silent_sc = PathBuf::from(format!("{}.peaks", silent.display()));
        let unavail = cecil_audio::AudioPeaksEnvelope {
            data: cecil_audio::AudioPeaksSidecar::unavailable("no-audio"),
            retry_at: 0,
        };
        fs::write(
            &silent_sc,
            serde_json::to_vec(&unavail).expect("serialize unavail"),
        )
        .expect("write unavail sidecar");
        assert_eq!(
            cache.peaks_for(&temp.path, &silent),
            PeaksLookup::Ready(Vec::new())
        );

        // 3. Audio file with no sidecar yet returns NeedsAsync (never blocks the Tokio runtime).
        let unmeasured = temp.path.join("new-song.m4a");
        fs::write(&unmeasured, b"unmeasured-song").expect("write unmeasured");
        assert_eq!(
            cache.peaks_for(&temp.path, &unmeasured),
            PeaksLookup::NeedsAsync
        );

        // 4. Symlinks escaping `data_dir` and macOS-guarded folders are strictly blocked.
        let external_file = outside.path.join("escape.m4a");
        fs::write(&external_file, b"outside").expect("write external");
        let link = temp.path.join("escape-link.m4a");
        std::os::unix::fs::symlink(&external_file, &link).expect("create symlink");
        assert_eq!(cache.peaks_for(&temp.path, &link), PeaksLookup::Blocked);
        if let Some(home) = std::env::var_os("HOME") {
            let guarded = PathBuf::from(home).join("Downloads").join("song.wav");
            assert_eq!(cache.peaks_for(&temp.path, &guarded), PeaksLookup::Blocked);
        }
    }

    #[test]
    fn soundtrack_candidate_failures_and_status_surface_in_live_steps_and_desk() {
        let mut agent_state = AgentState::default();
        agent_state.extra.insert(
            "soundtrack".into(),
            json!({
                "candidates": [
                    {
                        "id": "yt:bad123",
                        "title": "Scorned - Rawthing",
                        "failed": "yt-dlp failed: HTTP Error 429: Too Many Requests"
                    },
                    {
                        "id": "yt:scan456",
                        "title": "Night Drive Synth",
                        "queued": true
                    },
                    {
                        "id": "yt:old789",
                        "title": "Stale Measured Song",
                        "picked": true,
                        "measure": { "bpm": 128.0 }
                    }
                ]
            }),
        );

        // While actively working, both failures and queued measurements surface.
        let mut active_steps = Vec::new();
        append_soundtrack_steps(&mut active_steps, &agent_state, true);
        assert_eq!(active_steps.len(), 2);
        assert!(active_steps[0].failed && active_steps[0].done);
        assert!(active_steps[0].detail.contains("Scorned - Rawthing"));
        assert!(
            active_steps[0]
                .detail
                .contains("yt-dlp failed: HTTP Error 429")
        );
        assert_eq!(active_steps[0].result, "Failed");
        assert!(!active_steps[1].done && !active_steps[1].failed);
        assert!(active_steps[1].detail.contains("Night Drive Synth"));

        // While idle or held, queued measurements do not stay stuck as running steps, while real
        // failures still surface.
        let mut idle_steps = Vec::new();
        append_soundtrack_steps(&mut idle_steps, &agent_state, false);
        assert_eq!(idle_steps.len(), 1);
        assert!(idle_steps[0].failed && idle_steps[0].done);

        let temp = TempDir::new("soundtrack-desk");
        let service =
            AgentService::open(cecil_agent::ServiceConfig::new(&temp.path)).expect("open service");
        let mut runtime = BridgeRuntimeState::new();
        let snap = cecil_agent::crew::CrewSnapshot {
            left: Vec::new(),
            rules: Default::default(),
            members: Vec::new(),
            live: Vec::new(),
            touched: Vec::new(),
            activity: Vec::new(),
            calls: Vec::new(),
        };
        let desk = desk_entries(
            &mut runtime,
            &snap,
            None,
            "p1",
            &agent_state,
            true,
            &StudyingView::default(),
            &[],
            &service,
        );
        assert!(desk.iter().any(|e| matches!(
            &e.item,
            crate::desk::DeskItem::Words { said, target }
                if target == "Soundtrack" && said.contains("yt-dlp failed: HTTP Error 429")
        )));
        assert!(desk.iter().any(|e| matches!(
            &e.item,
            crate::desk::DeskItem::Words { said, target }
                if target == "Soundtrack" && said.contains("Measuring Night Drive Synth")
        )));
        // Stale picked/measured soundtrack candidates must NOT hijack the stage DeskItem::Words.
        assert!(!desk.iter().any(|e| matches!(
            &e.item,
            crate::desk::DeskItem::Words { said, .. } if said.contains("Stale Measured Song")
        )));
    }

    #[test]
    fn studying_cache_attaches_inspire_strips_without_reparsing_each_tick() {
        let temp = TempDir::new("studying-cache");
        let outside = TempDir::new("studying-outside");
        let records_dir = temp.path.join("inspire/records");
        let strips_a = temp.path.join("inspire/strips/file-aaa");
        let strips_b = temp.path.join("inspire/strips/file-bbb");
        let strips_bad = temp.path.join("inspire/strips/file-bad");
        fs::create_dir_all(&records_dir).expect("records dir");
        fs::create_dir_all(&strips_a).expect("strips_a");
        fs::create_dir_all(&strips_b).expect("strips_b");
        fs::create_dir_all(&strips_bad).expect("strips_bad");

        let strip_a_path = strips_a.join("000.jpg");
        let strip_b_path = strips_b.join("001.jpg");
        fs::write(&strip_a_path, b"jpg-a").expect("write strip a");
        fs::write(&strip_b_path, b"jpg-b").expect("write strip b");

        // Traversal, non-image, and symlink escape candidates must all be rejected.
        let secret_outside = outside.path.join("escape.jpg");
        fs::write(&secret_outside, b"outside-jpg").expect("write outside jpg");
        let bad_symlink = strips_bad.join("link.jpg");
        std::os::unix::fs::symlink(&secret_outside, &bad_symlink).expect("symlink");
        let non_image = strips_bad.join("notes.txt");
        fs::write(&non_image, b"not an image").expect("write txt");
        let canon_root = fs::canonicalize(&temp.path).expect("canon temp");
        assert!(
            resolve_strip_candidate(&temp.path, &canon_root, &strips_bad, "../../escape.jpg")
                .is_none()
        );
        assert!(
            resolve_strip_candidate(
                &temp.path,
                &canon_root,
                &strips_bad,
                &non_image.to_string_lossy()
            )
            .is_none()
        );
        assert!(
            resolve_strip_candidate(
                &temp.path,
                &canon_root,
                &strips_bad,
                &bad_symlink.to_string_lossy()
            )
            .is_none()
        );

        // Record A points to a stale/relocated path whose basename lives in inspire/strips/file-aaa/.
        let rec_a = json!({
            "id": "file:aaa",
            "title": "05-launch-film.mp4",
            "strips": [{ "at": 1.0, "file": "/nonexistent/old-dir/000.jpg" }]
        });
        fs::write(records_dir.join("file-aaa.json"), rec_a.to_string()).expect("write rec a");
        // Reference B has no record file yet, only a strip image inside inspire/strips/file-bbb/.

        let mut agent_state = AgentState::default();
        agent_state.extra.insert(
            "references".into(),
            json!({
                "saved": ["file:aaa", "file:bbb"],
                "keys": { "linear-ref": "file:bbb" },
                "takes": {
                    "file:aaa": "slow push per shot",
                    "file:bbb": "tilted dark glass"
                },
                "studied": ["file:aaa"]
            }),
        );

        let canon_a = fs::canonicalize(&strip_a_path).expect("canon a");
        let canon_b = fs::canonicalize(&strip_b_path).expect("canon b");
        let mut cache = StudyingCache::default();
        let first = studying_view_cached(&mut cache, &temp.path, "p1", &agent_state);
        assert_eq!(first.saved.len(), 2);
        // Saved refs are newest-first: file:bbb then file:aaa.
        assert_eq!(
            first.saved[0].strip_path.as_deref(),
            Some(canon_b.to_string_lossy().as_ref())
        );
        assert_eq!(first.saved[0].title, "linear-ref");
        assert_eq!(
            first.saved[1].strip_path.as_deref(),
            Some(canon_a.to_string_lossy().as_ref())
        );
        assert_eq!(first.saved[1].title, "05-launch-film.mp4");
        assert_eq!(cache.record_parses, 1);

        // Second tick with unchanged files does zero additional JSON parses!
        let second = studying_view_cached(&mut cache, &temp.path, "p1", &agent_state);
        assert_eq!(second, first);
        assert_eq!(cache.record_parses, 1);
    }

    #[test]
    fn storyboard_from_document_hides_empty_starter_scene_until_real_content_lands() {
        let mut doc = cecil_schema::create_document();
        // Brand-new default document has one empty starter Scene 1 -> hidden from Film track.
        assert!(storyboard_from_document(&doc).is_empty());

        // Changing duration/background alone (still 0 layers, no board) stays hidden.
        doc.scenes[0].duration = 6.0;
        doc.scenes[0].background = cecil_schema::Paint::Solid("#07090c".into());
        assert!(storyboard_from_document(&doc).is_empty());

        // Adding a real layer makes Scene 1 appear in the Film track.
        doc.scenes[0]
            .layers
            .push(cecil_schema::create_layer(cecil_schema::LayerType::Text));
        let with_layer = storyboard_from_document(&doc);
        assert_eq!(with_layer.len(), 1);
        assert_eq!(with_layer[0].title, "Scene 1");

        // Adding a second scene also shows scenes even if layers are empty.
        doc.scenes[0].layers.clear();
        doc.scenes.push(cecil_schema::create_scene());
        assert_eq!(storyboard_from_document(&doc).len(), 2);

        // Explicit storyboard shots always appear even before any layers exist.
        let mut board_doc = cecil_schema::create_document();
        board_doc.board = Some(
            serde_json::from_value(json!({
                "rev": 1,
                "music": "track-1",
                "shots": [{
                    "id": "shot-1",
                    "cue": 0.0,
                    "dur": 2.5,
                    "pacing": "beat_cut",
                    "media": "clip-1",
                    "in": 0.0,
                    "crop": "center",
                    "subject": "center",
                    "follow": "none",
                    "text": "none",
                    "sound": "music",
                    "name": "Cold open",
                    "why": "a quiet start"
                }]
            }))
            .expect("valid board json"),
        );
        let with_board = storyboard_from_document(&board_doc);
        assert_eq!(with_board.len(), 1);
        assert_eq!(with_board[0].title, "Cold open");
    }
}
