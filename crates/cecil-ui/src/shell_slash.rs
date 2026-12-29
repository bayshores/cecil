//! Slash commands in the chat's note box and in Home's prompt box, and the commands that show or
//! switch something in the chat. What a slash finds and how the list looks is in `slash_menu.rs`.

use cecil_schema::ApprovalMode;
use gpui::Context;

use super::{CecilWorkspaceView, film};
use crate::drawer;
use crate::input::ActiveTextField;
use crate::live_bridge::UiCommand;
use crate::model_switch::ModelSwitchEvent;
use crate::slash_menu::{
    SlashBox, SlashCursor, SlashEnter, SlashEvent, SlashRow, SlashView, completed, slash_enter,
    slash_rows,
};
use crate::stage::StageEvent;
use crate::state::{AppScreen, DrawerTab, NewVideoPopover, OverlayState, StageMode};

impl CecilWorkspaceView {
    /// The box a slash is typed in on this page.
    fn slash_box(&self) -> SlashBox {
        if self.state.stage_mode == StageMode::NewVideo {
            SlashBox::Home
        } else {
            SlashBox::Note
        }
    }

    fn slash_words(&self) -> &str {
        match self.slash_box() {
            SlashBox::Home => &self.state.new_video_prompt,
            SlashBox::Note => &self.chat_draft,
        }
    }

    fn set_slash_words(&mut self, words: String) {
        match self.slash_box() {
            SlashBox::Home => self.state.new_video_prompt = words,
            SlashBox::Note => self.chat_draft = words,
        }
    }

    /// The rows of the open list; none while it is closed.
    fn open_slash_rows(&self) -> Vec<SlashRow> {
        // One menu of a box at a time.
        let alone = match self.slash_box() {
            SlashBox::Home => {
                self.on_home() && self.state.new_video_popover == NewVideoPopover::None
            }
            SlashBox::Note => {
                self.video_on_screen()
                    && !self.state.model_switch_open
                    && !self.state.note_menu_open
                    && !film::film_grown(&self.state)
            }
        };
        let typing = self.active_field == self.note_field()
            && self.state.overlay == OverlayState::None
            && !self.state.tools_open;
        let words = self.slash_words();
        if !alone || !typing || self.slash_cursor.is_closed(words) {
            return Vec::new();
        }
        slash_rows(&self.state, self.slash_box(), words)
    }

    pub(super) fn slash_view(&self) -> Option<SlashView> {
        let rows = self.open_slash_rows();
        (!rows.is_empty()).then(|| SlashView {
            rows,
            lit: self.slash_cursor.lit(self.slash_words()),
            scroll: self.slash_scroll.clone(),
        })
    }

    pub(super) fn handle_slash_event(&mut self, event: SlashEvent, cx: &mut Context<Self>) {
        match event {
            SlashEvent::Run(command) => self.run_slash_command(&command, cx),
            SlashEvent::Close => {
                self.close_slash_menu();
            }
        }
    }

    /// New words in the box: the list opens again at its top, and a slash closes the agent menu.
    pub(super) fn note_words_changed(&mut self) {
        self.slash_cursor = SlashCursor::default();
        self.slash_scroll.scroll_to_item(0);
        if slash_rows(&self.state, self.slash_box(), self.slash_words()).is_empty() {
            return;
        }
        self.state.model_switch_open = false;
        self.state.note_menu_open = false;
        if self.state.new_video_popover != NewVideoPopover::None {
            self.set_new_video_popover(NewVideoPopover::None);
        }
    }

    /// A plain key while the box has the caret. `true` when the open list took it.
    pub(super) fn slash_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let rows = self.open_slash_rows();
        let step = match key {
            // One row: the arrows still move the caret.
            "up" if rows.len() > 1 => -1,
            "down" if rows.len() > 1 => 1,
            "enter" | "return" if !rows.is_empty() => return self.run_slash_draft(cx),
            "tab" if !rows.is_empty() => {
                let words = self.slash_words();
                let lit = self.slash_cursor.lit(words).min(rows.len() - 1);
                let whole = completed(&rows[lit]);
                // The words after a command that is written out stay.
                let written = (words.get(..whole.len()))
                    .is_some_and(|start| start.eq_ignore_ascii_case(&whole));
                if !written {
                    self.set_slash_words(whole);
                    self.note_words_changed();
                }
                return true;
            }
            _ => return false,
        };
        let words = self.slash_words().to_string();
        self.slash_cursor.step(&words, step, rows.len());
        self.slash_scroll
            .scroll_to_item(self.slash_cursor.lit(&words));
        true
    }

    /// Closes the list and leaves the words. `false` when it was not open.
    pub(super) fn close_slash_menu(&mut self) -> bool {
        let open = !self.open_slash_rows().is_empty();
        if open {
            let words = self.slash_words().to_string();
            self.slash_cursor.close(&words);
        }
        open
    }

    /// Runs the words as a command if they are one: the lit row of the open list, or a command
    /// typed in full. `false` when they are for the agent.
    pub(super) fn run_slash_draft(&mut self, cx: &mut Context<Self>) -> bool {
        let open = !self.open_slash_rows().is_empty();
        let lit = open.then(|| self.slash_cursor.lit(self.slash_words()));
        self.do_slash(lit, cx)
    }

    /// As `run_slash_draft`, for Cmd+Enter: half a command goes to the agent, as typed.
    pub(super) fn run_whole_slash_draft(&mut self, cx: &mut Context<Self>) -> bool {
        self.do_slash(None, cx)
    }

    fn do_slash(&mut self, lit: Option<usize>, cx: &mut Context<Self>) -> bool {
        match slash_enter(&self.state, self.slash_box(), self.slash_words(), lit) {
            SlashEnter::Note => return false,
            SlashEnter::Run(command) => self.run_slash_command(&command, cx),
            SlashEnter::Say(why) => {
                self.set_slash_words(String::new());
                self.say(why);
            }
        }
        true
    }

    /// Runs one command and empties the box. The tools and clips added to it stay.
    pub(super) fn run_slash_command(&mut self, command: &str, cx: &mut Context<Self>) {
        let field = self.note_field();
        self.set_slash_words(String::new());
        self.run_palette_command(command, cx);
        // Another page or a dialog took over: its keys are not for the box.
        let shown = self.on_home() || self.video_on_screen();
        let left = !shown || self.state.overlay != OverlayState::None;
        if left && self.active_field == field {
            self.active_field = ActiveTextField::None;
            crate::input::focus_changed(ActiveTextField::None);
        }
    }

    // --- A team ---

    /// Writes "/swarm" in the box of this page, before the words that are there, and asks for
    /// the words when there are none.
    pub(super) fn type_swarm(&mut self, goal: Option<String>, cx: &mut Context<Self>) {
        self.show_box(cx);
        let words = goal.unwrap_or_else(|| self.slash_words().trim().to_string());
        if words.is_empty() {
            self.say("Tell the three AI agents what you want them to make.");
        }
        self.set_slash_words(format!("/swarm {words}"));
        self.note_words_changed();
        self.active_field = self.note_field();
        self.pending_focus_window = true;
    }

    /// Opens the agent picker of the box on this page.
    pub(super) fn open_agent_picker(&mut self, cx: &mut Context<Self>) {
        self.show_box(cx);
        match self.slash_box() {
            SlashBox::Home => {
                self.handle_stage_event(
                    StageEvent::ToggleNewVideoPopover(NewVideoPopover::Agent),
                    cx,
                );
            }
            SlashBox::Note => {
                self.state.model_switch_open = false;
                self.handle_model_switch_event(ModelSwitchEvent::TogglePopover, cx);
            }
        }
    }

    /// Goes to Home's prompt box, or to the chat of the open video.
    fn show_box(&mut self, cx: &mut Context<Self>) {
        match self.slash_box() {
            SlashBox::Home => {
                self.state.screen = AppScreen::YourVideo;
                self.close_tools(false);
                self.set_new_video_popover(NewVideoPopover::None);
            }
            SlashBox::Note => self.open_chat_panel(cx),
        }
    }

    /// Whether "/swarm" can start a team on the open video now. Says why when it cannot.
    pub(super) fn swarm_can_start(&mut self) -> bool {
        let why = if self.state.filming.is_some() {
            "You can start three AI agents once the screen recording is done."
        } else {
            match crate::swarm_sheet::active_swarm_count(&self.state) {
                0 => return true,
                1 => "An AI agent is already working on this video. Stop it first.",
                2 => "Two AI agents are already working on this video. Stop them first.",
                _ => "Three AI agents are already working on this video. Stop them first.",
            }
        };
        self.say(why);
        false
    }

    // --- Commands ---

    /// Ask or Auto: whether cecil goes on by itself. The button beside the agent and "/auto" and
    /// "/ask" all come here.
    pub(super) fn switch_approval_mode(&mut self, mode: ApprovalMode) {
        if self.state.approval_mode == mode {
            self.say(match mode {
                ApprovalMode::Ask => "Ask is already on.",
                ApprovalMode::Auto => "Auto is already on.",
            });
            return;
        }
        // Nobody would save it, and no agent would hear of it.
        if self.engine_off() {
            return;
        }
        self.state.approval_mode = mode;
        // The project on screen at the click: Auto lets go on what waits there, and nowhere else.
        let shown = self.state.project.id.clone();
        self.send_bridge_cmd(UiCommand::SetApprovalMode {
            mode,
            project_id: (self.video_on_screen() && !shown.is_empty()).then_some(shown),
        });
        self.say(match mode {
            ApprovalMode::Ask => "Ask is on. cecil asks before big steps.",
            ApprovalMode::Auto => {
                "Auto is on. cecil still asks before sharing, deleting a video or replacing a file."
            }
        });
    }

    fn say(&mut self, words: &str) {
        self.state.status_flash = Some(words.to_string());
    }

    /// Opens the panel on the conversation, without its filters.
    fn open_chat_panel(&mut self, cx: &mut Context<Self>) {
        self.state.screen = AppScreen::YourVideo;
        self.state.drawer_open = true;
        self.state.drawer_tab = DrawerTab::Chat;
        self.state.chat_notes_only = false;
        if drawer::edits_history_open(&self.state) {
            drawer::toggle_edits_history(&mut self.state);
        }
        self.sync_ambient_player(cx);
    }

    pub(super) fn show_chat(&mut self, cx: &mut Context<Self>) {
        let already = self.video_on_screen()
            && self.state.stage_mode == StageMode::Live
            && self.state.drawer_open
            && !self.state.chat_notes_only
            && !drawer::edits_history_open(&self.state)
            && self.active_field == ActiveTextField::ChatComposer;
        if already {
            self.say("This is the chat.");
        }
        self.state.stage_mode = StageMode::Live;
        self.open_chat_panel(cx);
        self.active_field = ActiveTextField::ChatComposer;
        self.pending_focus_window = true;
    }

    /// The agent's edits in the chat's place. Says so when there are none.
    pub(super) fn show_edits(&mut self, cx: &mut Context<Self>) {
        self.open_chat_panel(cx);
        if drawer::edit_count(&self.state) == 0 {
            self.say("The agent has made no edits yet.");
        } else {
            drawer::toggle_edits_history(&mut self.state);
        }
    }

    /// Every tool call of the agent, in the edit history.
    pub(super) fn show_transcript(&mut self, cx: &mut Context<Self>) {
        if drawer::edit_count(&self.state) > 0 {
            self.state.activity_raw_calls = true;
        }
        self.show_edits(cx);
    }

    /// The frames the agent looked at last, also when it changed nothing. Says so when it has
    /// looked at none.
    pub(super) fn show_looked_frames(&mut self, cx: &mut Context<Self>) {
        self.open_chat_panel(cx);
        if drawer::open_looked_frames(&mut self.state) {
            drawer::show_feed_top();
        } else {
            self.say("The agent has not looked at any frames yet.");
        }
    }

    /// What the agent studies stands at the top of the conversation.
    pub(super) fn show_references(&mut self, cx: &mut Context<Self>) {
        self.open_chat_panel(cx);
        if self.state.studying.is_empty() {
            self.say("This video has no saved references.");
        } else {
            drawer::show_feed_top();
        }
    }

    /// How many problems the check found in the video, and the first one.
    pub(super) fn say_checks(&mut self) {
        let first = (self.state.checks.iter().flatten())
            .find(|check| check.severity != crate::state::CheckSeverity::Ok)
            .map(|check| check.title.clone());
        let words = match (self.state.open_check_count(), first) {
            (None, _) => "cecil is still checking the video.".to_string(),
            (Some(1), Some(first)) => format!("1 thing to fix: {first}"),
            (Some(n), Some(first)) => format!("{n} things to fix. The first: {first}"),
            _ => "No problems found.".to_string(),
        };
        self.state.status_flash = Some(words);
    }
}
