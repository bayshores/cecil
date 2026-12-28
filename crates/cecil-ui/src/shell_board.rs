//! The storyboard in the workspace: its film plays in the normal player, a press on a shot plays
//! that shot, and the versions of a shot play on the big picture before one is taken. How it
//! looks is in `stage_board.rs` and `timeline.rs`; what it knows is in `state/board_view.rs`.

use std::sync::Arc;

use cecil_schema::{Document, ThreeStops};
use gpui::{Context, RenderImage};

use super::CecilWorkspaceView;
use crate::live_bridge::{BoardWork, UiCommand, VersionPart};
use crate::stage::StageEvent;
use crate::stage_board::BoardEvent;
use crate::state::{OpenVersions, OverlayState};
use crate::timeline::TimelineEvent;

/// What the window holds while the versions of a shot are open. One place for each version: the
/// first is the one in the film on the screen.
#[derive(Default)]
pub(super) struct VersionFilms {
    /// The whole film with that version in it.
    films: Vec<Option<Arc<Document>>>,
    pub(super) pictures: Vec<Option<Arc<RenderImage>>>,
    /// Playback ends here: a shot that was pressed plays to its own end.
    stop_at: Option<f64>,
}

impl CecilWorkspaceView {
    /// Keeps the picked shot at the playhead and puts away what a storyboard cannot have. Called
    /// on every draw of the window.
    pub(super) fn aim_board(&mut self) {
        let asks = self.state.asks_about_board();
        let Some(board) = &mut self.state.board else {
            if !self.shown.versions.films.is_empty() {
                self.put_versions_away();
            }
            return;
        };
        if !asks {
            board.open = None;
        }
        self.state.redo_popover_open = false;
        if self.state.shows_storyboard_film() && self.state.overlay == OverlayState::RenderMenu {
            self.state.overlay = OverlayState::None;
        }
        self.state.pick_shot_at_playhead();
        let board = self.state.board.as_ref();
        match board.and_then(|board| Some(board.open.as_ref()?.shot)) {
            Some(shot) if self.shown.versions.films.is_empty() => self.hold_versions(shot),
            None if !self.shown.versions.films.is_empty() => self.put_versions_away(),
            _ => {}
        }
    }

    /// Makes room for the film and the picture of each version of `shot`, and asks for them.
    fn hold_versions(&mut self, shot: usize) {
        let board = self.state.board.as_ref();
        let count = board.and_then(|b| b.versions.get(shot)).map_or(0, Vec::len);
        let mut pictures: Vec<_> = (0..count)
            .map(|place| crate::fixtures::fixture_choice_picture(shot + place))
            .collect();
        // The film's own version is on the timeline: it has its picture already.
        if let (Some(first), Some(shot)) = (pictures.first_mut(), self.state.storyboard.get(shot)) {
            let middle = crate::shot_pictures::place_at(&shot.id, 0.5);
            *first = crate::shot_pictures::get(&shot.id, middle);
        }
        if let (Some(None), Some(film)) = (pictures.first(), self.shown.document.clone()) {
            self.ask_version_picture(film, shot, 0);
        }
        self.shown.versions.films = vec![None; count];
        self.shown.versions.pictures = pictures;
        self.board_work(shot, BoardWork::ShowVersions);
    }

    /// Asks for the small picture of version `place` of `shot`, as it is in `film`.
    fn ask_version_picture(&self, film: Arc<Document>, shot: usize, place: usize) {
        let versions = (self.state.board.as_ref()).and_then(|b| b.versions.get(shot));
        let letter = versions.and_then(|all| Some(all.get(place)?.letter));
        let row = self.state.storyboard.get(shot);
        let span = self.state.shot_spans().get(shot).copied();
        if let (Some(bridge), Some(letter), Some(row), Some((start, end))) =
            (&self.live_bridge, letter, row, span)
        {
            let middle = (start + end) / 2.0;
            bridge.request_version_picture(film, row.id.clone(), letter, middle);
        }
    }

    /// The film goes back on the big picture.
    fn put_versions_away(&mut self) {
        self.shown.versions = VersionFilms::default();
        self.picture_changes();
    }

    /// Another film is on the big picture: the old picture dissolves into it.
    fn picture_changes(&mut self) {
        self.dissolve_stage();
        self.document_count += 1;
    }

    /// The film that plays: the one on the timeline, or the one with the watched version in it.
    pub(super) fn played_document(&self) -> Option<Arc<Document>> {
        let board = self.state.board.as_ref();
        let watched = board.and_then(|board| board.open.as_ref());
        watched
            .and_then(|open| self.shown.versions.films.get(open.watched)?.clone())
            .or_else(|| self.shown.document.clone())
    }

    /// Plays shot `index` from its start to its end.
    fn play_shot(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(&(start, end)) = self.state.shot_spans().get(index) else {
            return;
        };
        self.seek_to(start);
        self.state.pick_shot_at_playhead();
        self.shown.versions.stop_at = Some(end);
        self.state.playing = true;
        self.sync_playback_loop(cx);
    }

    /// Play was pressed: the whole film goes on from here, or the open versions' shot plays again.
    pub(super) fn aim_play_end(&mut self) {
        self.shown.versions.stop_at = None;
        let board = self.state.board.as_ref();
        let Some(shot) = board.and_then(|board| Some(board.open.as_ref()?.shot)) else {
            return;
        };
        if let Some(&(start, end)) = self.state.shot_spans().get(shot) {
            if self.state.playhead_secs >= end - 2.0 * self.frame_secs() {
                self.seek_to(start);
            }
            self.shown.versions.stop_at = Some(end);
        }
    }

    fn frame_secs(&self) -> f64 {
        1.0 / f64::from(self.state.project.fps.max(1))
    }

    /// The next place of a running playhead ends the shot that was pressed: it stays on the
    /// shot's last frame. Gives whether it did.
    pub(super) fn ends_at_shot(&mut self, next: f64) -> bool {
        let last = |end: f64| end - self.frame_secs();
        let Some(end) = self.shown.versions.stop_at.filter(|end| next >= last(*end)) else {
            return false;
        };
        self.state.playhead_secs = last(end).max(0.0);
        self.shown.versions.stop_at = None;
        self.state.playing = false;
        self.end_playback();
        true
    }

    pub(super) fn forget_play_end(&mut self) {
        self.shown.versions.stop_at = None;
    }

    /// What a storyboard does with a press on the timeline. What is left goes on as for every
    /// video; anything that would change the video by hand ends here.
    pub(super) fn board_timeline_event(
        &mut self,
        event: TimelineEvent,
        cx: &mut Context<Self>,
    ) -> Option<TimelineEvent> {
        match event {
            _ if self.state.board.is_none() => Some(event),
            TimelineEvent::SelectShot { idx, .. } => {
                self.play_shot(idx, cx);
                None
            }
            TimelineEvent::WatchVersion(index) => {
                self.watch_version(index, cx);
                None
            }
            TimelineEvent::SeekTo(_)
            | TimelineEvent::DragPlayhead { .. }
            | TimelineEvent::ZoomBy(_)
            | TimelineEvent::PanBy(_)
            | TimelineEvent::PointRange(..)
            | TimelineEvent::NoteRange
            | TimelineEvent::ClearRange
            | TimelineEvent::MarkSeen => Some(event),
            _ => None,
        }
    }

    /// Whether this button or key would change the video, or judge it, while a storyboard is on
    /// the screen.
    pub(super) fn board_refuses(&self, event: &StageEvent) -> bool {
        self.state.board.is_some()
            && matches!(
                event,
                StageEvent::ToggleLockBeat
                    | StageEvent::ToggleRedoPopover
                    | StageEvent::RedoWithReason(_)
                    | StageEvent::RedoSayWhy
                    | StageEvent::MarkGoodFrame
                    | StageEvent::MarkBadFrame
            )
    }

    pub(super) fn handle_board_event(&mut self, event: BoardEvent, cx: &mut Context<Self>) {
        let Some(board) = &self.state.board else {
            return;
        };
        let picked = board.picked;
        let watched = board.open.as_ref().map(|open| open.watched);
        let letter = board.watched().map(|version| version.letter);
        match event {
            BoardEvent::OpenVersions => {
                let count = board.versions.get(picked).map_or(0, Vec::len);
                if count < 2 {
                    return;
                }
                if let Some(board) = &mut self.state.board {
                    board.open = Some(OpenVersions {
                        shot: picked,
                        watched: 0,
                    });
                }
                self.hold_versions(picked);
                // The first other version plays right away: the film's own was just seen.
                self.watch_version(1, cx);
            }
            BoardEvent::RemoveShot => {
                if !self.engine_off() {
                    self.board_work(picked, BoardWork::RemoveShot);
                }
            }
            BoardEvent::UseVersion => {
                if watched != Some(0) {
                    if self.engine_off() {
                        return;
                    }
                    if let Some(letter) = letter {
                        self.board_work(picked, BoardWork::UseVersion(letter));
                    }
                }
                self.close_versions(cx);
            }
        }
    }

    /// The lanes come back in the place of a shot's versions. Gives whether any were open.
    pub(super) fn close_versions(&mut self, cx: &mut Context<Self>) -> bool {
        let board = self.state.board.as_mut();
        let closed = board.and_then(|board| board.open.take()).is_some();
        if closed {
            self.state.playing = false;
            self.sync_playback_loop(cx);
        }
        closed
    }

    fn board_work(&self, shot: usize, work: BoardWork) {
        if let Some(shot) = self.state.storyboard.get(shot) {
            self.send_bridge_cmd(UiCommand::Board {
                project_id: self.state.project.id.clone(),
                shot: shot.id.clone(),
                work,
            });
        }
    }

    /// Puts a version on the big picture and plays the shot with it.
    fn watch_version(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(open) = (self.state.board.as_mut()).and_then(|board| board.open.as_mut()) else {
            return;
        };
        let shot = open.shot;
        if std::mem::replace(&mut open.watched, index) != index {
            self.picture_changes();
            if self.live_bridge.is_none() {
                let picture = self.shown.versions.pictures.get(index).cloned().flatten();
                self.show_stage_image(picture);
            }
        }
        let made = self
            .shown
            .versions
            .films
            .get(index)
            .is_some_and(Option::is_some);
        if index > 0 && !made && self.live_bridge.is_some() {
            // It plays as soon as the engine has made it (`take_version`).
            self.state.playing = false;
            self.sync_playback_loop(cx);
            return;
        }
        self.play_shot(shot, cx);
    }

    /// Takes in what the engine made of a version, if its shot's versions are still open.
    pub(super) fn take_version(
        &mut self,
        shot: &str,
        letter: char,
        part: VersionPart,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.state.board.as_ref().and_then(|b| b.open.clone()) else {
            return;
        };
        let same_shot = self
            .state
            .storyboard
            .get(open.shot)
            .is_some_and(|s| s.id == shot);
        let versions = self
            .state
            .board
            .as_ref()
            .and_then(|b| b.versions.get(open.shot));
        let place = versions.and_then(|all| all.iter().position(|v| v.letter == letter));
        let Some(place) = place.filter(|_| same_shot) else {
            return;
        };
        let held = &mut self.shown.versions;
        match part {
            VersionPart::Film(film) => {
                if let Some(slot) = held.films.get_mut(place) {
                    *slot = Some(film.clone());
                }
                self.ask_version_picture(film, open.shot, place);
                if open.watched == place {
                    self.picture_changes();
                    self.play_shot(open.shot, cx);
                }
            }
            VersionPart::Picture(picture) => {
                if let Some(slot) = held.pictures.get_mut(place) {
                    *slot = Some(picture);
                }
            }
        }
    }

    /// The switch over the note box: whether the agent waits for the person at the ideas, the
    /// storyboard and the rough cut.
    pub(super) fn switch_three_stops(&mut self, stops: ThreeStops) {
        if self.engine_off() {
            return;
        }
        self.state.three_stops = stops;
        self.send_bridge_cmd(UiCommand::SetThreeStops {
            stops,
            project_id: self
                .video_on_screen()
                .then(|| self.state.project.id.clone()),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::TestEngine;
    use super::*;
    use crate::state::{ActivityTurn, AppState, StageMode};
    use crate::theme::BundledFonts;

    fn pick(idx: usize) -> TimelineEvent {
        TimelineEvent::SelectShot {
            idx,
            toggle: false,
            range: false,
        }
    }

    fn fixture(name: &str) -> AppState {
        crate::fixtures::fixture(name).expect("the fixture")
    }

    #[gpui::test]
    fn a_pressed_shot_plays_from_its_start_to_its_end(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let state = fixture("storyboard");
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        view.update(cx, |v, cx| {
            let (start, end) = v.state.shot_spans()[3];
            v.handle_timeline_event(pick(3), cx);
            assert!(v.state.playing && v.state.playhead_secs == start);
            assert!(v.state.storyboard[3].selected && !v.state.storyboard[6].selected);
            assert!(!v.ends_at_shot(start + 0.5));
            assert!(v.ends_at_shot(end));
            assert!(!v.state.playing && v.state.playhead_secs < end);
            assert_eq!(v.state.shot_at_playhead(), Some(3));

            // Play goes on with the whole film.
            v.handle_stage_event(StageEvent::TogglePlay, cx);
            assert!(v.state.playing && !v.ends_at_shot(end));
        });
    }

    /// Export, trims, marks and locks belong to the video, never to the storyboard's film.
    #[gpui::test]
    fn nothing_on_a_storyboard_changes_or_exports_the_video(cx: &mut gpui::TestAppContext) {
        let (_engine, bridge, mut commands) = TestEngine::start("cecil-board-guards");
        let (view, cx) = cx.add_window_view(|_, cx| {
            let state = fixture("storyboard");
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        view.update(cx, |v, cx| {
            v.live_bridge = Some(bridge);
            let locked = v.state.locked_beats.clone();
            v.begin_render("MP4".into(), "mp4".into(), "final".into());
            v.handle_stage_event(StageEvent::ToggleLockBeat, cx);
            v.handle_stage_event(StageEvent::MarkGoodFrame, cx);
            v.handle_stage_event(StageEvent::RedoWithReason("too fast".into()), cx);
            v.handle_timeline_event(TimelineEvent::DeleteSelected, cx);
            assert!(v.state.voice.active_render.is_none() && v.state.locked_beats == locked);
        });
        let sent: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok()).collect();
        assert!(sent.is_empty(), "{sent:?}");
    }

    #[gpui::test]
    fn a_version_is_watched_first_and_then_used(cx: &mut gpui::TestAppContext) {
        let (_engine, bridge, mut commands) = TestEngine::start("cecil-board-versions");
        let (view, cx) = cx.add_window_view(|_, cx| {
            let state = fixture("storyboard");
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        let film = Arc::new(cecil_schema::create_document());
        view.update(cx, |v, cx| {
            v.live_bridge = Some(bridge);
            v.handle_board_event(BoardEvent::OpenVersions, cx);
            // It waits for the engine to make version B, then plays it.
            assert!(!v.state.playing);
            v.take_version("hm-cooks", 'B', VersionPart::Film(film.clone()), cx);
            assert!(v.state.playing);
            assert!(
                v.played_document()
                    .is_some_and(|doc| Arc::ptr_eq(&doc, &film))
            );
            v.handle_board_event(BoardEvent::UseVersion, cx);
            assert!(!v.state.playing && v.state.board.as_ref().is_some_and(|b| b.open.is_none()));
        });
        let work: Vec<BoardWork> = std::iter::from_fn(|| commands.try_recv().ok())
            .filter_map(|cmd| match cmd {
                UiCommand::Board { shot, work, .. } if shot == "hm-cooks" => Some(work),
                _ => None,
            })
            .collect();
        assert_eq!(work, [BoardWork::ShowVersions, BoardWork::UseVersion('B')]);
    }

    /// On the first view of the smallest window: the storyboard's question under its film, and for
    /// any other question a lit button that goes to it.
    #[gpui::test]
    fn the_smallest_window_shows_the_question_or_the_way_to_it(cx: &mut gpui::TestAppContext) {
        let window = gpui::size(gpui::px(640.0), gpui::px(520.0));
        for name in ["storyboard", "storyboard-new-look", "waiting"] {
            let (view, cx) = cx.add_window_view(|_, cx| {
                let mut state = fixture(name);
                state.settings.reduce_motion = true;
                CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
            });
            cx.simulate_resize(window);
            cx.run_until_parked();
            let way = cx.debug_bounds("topbar-needs");
            if name == "waiting" {
                let way = way.expect("the way there");
                cx.simulate_click(way.center(), gpui::Modifiers::default());
                cx.run_until_parked();
                let scrolled = view.read_with(cx, |v, _| v.narrow_scroll.offset().y);
                assert!(scrolled < gpui::px(0.0));
                continue;
            }
            assert!(way.is_none(), "two ways to one question");
            let asks = cx.debug_bounds("board-asks").expect("the question");
            assert!(
                asks.top() > gpui::px(300.0) && asks.bottom() <= window.height,
                "{name}: {asks:?}"
            );
        }
    }

    /// The change it is about stands as one whole row over the question; what it did comes back
    /// after the answer.
    #[gpui::test]
    fn a_question_leaves_the_newest_change_one_whole_row(cx: &mut gpui::TestAppContext) {
        for name in ["storyboard", "storyboard-new-look"] {
            let (view, cx) = cx.add_window_view(|_, cx| {
                let mut state = fixture(name);
                state.settings.reduce_motion = true;
                let mut turn = AppState::demo_populated().activity_turns.remove(0);
                turn.expanded = true;
                assert!(!turn.calls.is_empty());
                let turns = ["new", "old", "older"].map(|id| ActivityTurn {
                    id: id.to_string(),
                    ..turn.clone()
                });
                state.activity_turns = turns.to_vec();
                state.chat_messages.clear();
                CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
            });
            cx.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(800.0)));
            cx.run_until_parked();
            let asks = cx.debug_bounds("board-asks").expect("the question");
            let row = cx.debug_bounds("turn-new").expect("the change");
            assert!(
                row.size.height < gpui::px(50.0) && row.bottom() <= asks.top(),
                "{name}: {row:?} over {asks:?}"
            );
            assert!(cx.debug_bounds("turn-old").is_none(), "{name}");
            view.update(cx, |v, cx| {
                (v.state.decision, v.state.board) = (None, None);
                v.state.stage_mode = StageMode::Live;
                cx.notify();
            });
            cx.run_until_parked();
            let row = cx.debug_bounds("turn-new").expect("the change");
            assert!(row.size.height > gpui::px(50.0), "{name}: {row:?}");
            assert!(cx.debug_bounds("turn-old").is_some(), "{name}");
        }
    }

    /// The last card stands under other shots: a press on it must not reach the timeline there.
    #[gpui::test]
    fn a_press_on_a_version_leaves_the_playhead_in_its_shot(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut state = fixture("storyboard-versions");
            state.settings.reduce_motion = true;
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        cx.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(800.0)));
        cx.run_until_parked();
        let card = cx.debug_bounds("board-version-2").expect("card C");
        cx.simulate_click(card.center(), gpui::Modifiers::default());
        view.read_with(cx, |v, _| {
            let watched = v.state.board.as_ref().and_then(|board| board.watched());
            assert_eq!(watched.map(|version| version.letter), Some('C'));
        });
        view.update(cx, |v, cx| {
            assert!(v.close_versions(cx) && !v.close_versions(cx));
            assert!(v.state.decision.is_some());
        });
    }
}
