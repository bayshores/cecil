//! The agent's drawings on the big picture: when they have it, when the video gets it back, which
//! one shows, and their pictures. The row of tries is in `stage_drawings.rs`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cecil_agent::making::{Try, Work};
use gpui::{Context, RenderImage, ScrollHandle, Task, Window, prelude::*};

use super::CecilWorkspaceView;
use super::message::ToSend;
use crate::motion::{MotionSpec, SoftValue, now, since};
use crate::stage_drawings::{Beside, DrawingsEvent, TriesParts};
use crate::state::tries::{self, TriesShown, TryTile};
use crate::theme::CecilTheme;

/// How wide a picture is kept: in the row, as a step of a movement that plays, and on the stage.
const SMALL: u32 = 480;
const STEP: u32 = 960;
const LARGE: u32 = 1920;
/// Seconds a movement plays before it rests.
const PLAYS_FOR: f64 = 6.0;
/// While a drawing is under way its seconds count.
const SECOND: Duration = Duration::from_secs(1);

/// A picture file as it was at a time, at a width.
type PictureId = (PathBuf, u64, u32);

/// What the window keeps about the drawings of the open video.
pub(super) struct MakingView {
    project: String,
    /// The tries of what is looked at, and the other things the agent drew.
    row: Vec<TryTile>,
    others: Vec<TryTile>,
    /// What was drawn before this moment (in milliseconds) does not come up by itself.
    seen: u64,
    open: bool,
    /// The person went back to the video: the drawings wait until they ask for them.
    left: bool,
    /// A drawing has the stage.
    on_stage: bool,
    /// The version of the video when the drawings came up.
    version: u64,
    /// A movement plays since then.
    began: Option<Instant>,
    /// The newest drawing a movement played for by itself, by when it was made.
    played: u64,
    /// The pictures the screen needs now, and `None` for one that does not open.
    pictures: HashMap<PictureId, Option<Arc<RenderImage>>>,
    reading: Option<Task<()>>,
    /// The next draw that nothing else would ask for.
    tick: Option<Task<()>>,
    /// The row under the picture: 1 while it is there.
    shown: SoftValue,
    scroll: ScrollHandle,
}

impl MakingView {
    pub fn new() -> Self {
        Self {
            project: String::new(),
            row: Vec::new(),
            others: Vec::new(),
            seen: std::time::UNIX_EPOCH
                .elapsed()
                .map_or(0, |since| since.as_millis() as u64),
            open: false,
            left: false,
            on_stage: false,
            version: 0,
            began: None,
            played: 0,
            pictures: HashMap::new(),
            reading: None,
            tick: None,
            shown: SoftValue::fade(0.0, MotionSpec::REVEAL),
            scroll: ScrollHandle::new(),
        }
    }

    /// The picture of `made` for the stage: the row's small one until the large one is read.
    fn picture(&self, made: &Try, plays: bool) -> Option<Arc<RenderImage>> {
        let at = |width| self.pictures.get(&id(made, width)).cloned().flatten();
        let whole = if plays { STEP } else { LARGE };
        at(whole).or_else(|| at(SMALL))
    }

    /// What the screen needs, the picture on the stage first.
    fn needs(&self, works: &[Work], shows: &TriesShown) -> Vec<PictureId> {
        let large = std::iter::once(&shows.shown).chain(&shows.beside);
        let large = (large.filter(|_| !shows.plays)).filter_map(|key| tries::made(works, key));
        let steps = tries::work_of(works, &shows.shown).filter(|_| shows.plays);
        let steps = steps.into_iter().flat_map(|work| &work.tries);
        let row = self.row.iter().rev().chain(&self.others);
        (large.map(|made| id(made, LARGE)))
            .chain(steps.map(|made| id(made, STEP)))
            .chain((row.filter_map(|tile| tile.made.as_ref())).map(|made| id(made, SMALL)))
            .collect()
    }
}

fn id(made: &Try, width: u32) -> PictureId {
    (made.picture.clone(), made.at, width)
}

/// The picture, no wider and no higher than asked. `None` when the file is gone or no picture.
fn read((file, _, width): &PictureId) -> Option<Arc<RenderImage>> {
    let reader = image::ImageReader::open(file).ok()?;
    let mut picture = reader.with_guessed_format().ok()?.decode().ok()?;
    if picture.width().max(picture.height()) > *width {
        picture = picture.thumbnail(*width, *width);
    }
    let picture = picture.into_rgba8();
    super::rgba_to_render_image(picture.width(), picture.height(), &picture)
}

impl CecilWorkspaceView {
    /// The drawings have the big picture: the film's frame is not asked for.
    pub(super) fn drawings_on_stage(&self) -> bool {
        self.state.drawings_on_stage().is_some()
    }

    /// How much of the timeline is gone (0 to 1): with the row of buttons over it, or alone while
    /// the row of drawings has its place.
    pub(super) fn timeline_gone(&self) -> f32 {
        let drawings = self.making.shown.value_at(now());
        self.row_gone().max((drawings * 2.0).min(1.0))
    }

    /// Follows what the agent draws. Called on every draw of the window.
    pub(super) fn aim_making(
        &mut self,
        window: &mut Window,
        reduce_motion: bool,
        cx: &mut Context<Self>,
    ) {
        self.open_or_leave_drawings(reduce_motion);
        let shows = self.state.drawings_on_stage().cloned();
        let making = &mut self.making;
        let share = if shows.is_some() { 1.0 } else { 0.0 };
        making.shown.set(share, now());
        making.shown.sample(window, reduce_motion);
        self.read_pictures(shows.as_ref(), window, cx);
        let Some(shows) = shows else {
            self.making.tick = None;
            if std::mem::take(&mut self.making.on_stage) {
                // The film comes back under the leaving drawing.
                self.dissolve_stage();
                self.shown.last_ask = None;
            }
            return;
        };
        let made = self.state.drawing_shown();
        if let Some(picture) = made.and_then(|made| self.making.picture(made, shows.plays)) {
            let first = !std::mem::replace(&mut self.making.on_stage, true);
            if first {
                self.dissolve_stage();
            }
            self.show_stage_image(Some(picture));
        }
        let work = tries::work_of(&self.state.making, &shows.shown);
        let a_second = work.and_then(|work| work.plays);
        let mut tiles = self.making.row.iter().chain(&self.making.others);
        let next = match a_second {
            Some(plays) if shows.plays => Some(Duration::from_secs_f64(1.0 / plays.max(1.0))),
            _ if tiles.any(|tile| tile.made.is_none()) => Some(SECOND),
            _ => None,
        };
        let making = &mut self.making;
        making.tick = next.filter(|_| window.is_visible()).map(|next| {
            cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(next).await;
                let _ = weak.update(cx, |_, cx| cx.notify());
            })
        });
    }

    /// Brings `state.tries` up to date: whether the drawings have the stage, and with which one.
    fn open_or_leave_drawings(&mut self, reduce_motion: bool) {
        let newest = self.state.making.first();
        let at = newest.map_or(0, |work| work.at);
        let draws = (self.state.making.iter()).any(|work| !work.under_way.is_empty());
        let making = &mut self.making;
        if making.project != self.state.project.id {
            let old = std::mem::replace(making, MakingView::new());
            making.project.clone_from(&self.state.project.id);
            (making.pictures, making.shown) = (old.pictures, old.shown);
            making.on_stage = old.on_stage;
            if old.project.is_empty() {
                // The window opens on drawings that are open already.
                making.open = self.state.tries.is_some();
            } else {
                self.state.tries = None;
            }
        }
        if self.state.playing && making.open {
            making.open = false;
            making.left = true;
        }
        let may_show = self.state.drawings_may_show();
        let shows = self.state.tries.take();
        let works = &self.state.making;
        let last = tries::newest(works);
        let news = (draws || at > making.seen) && last.is_some();
        if news && !making.left && !making.open && may_show {
            making.open = true;
            making.version = self.document_count;
        }
        // The agent went on to the video: that is what there is to see now, unless the person is
        // busy with a drawing.
        let busy = self.state.pointed_spot.is_some()
            || shows
                .as_ref()
                .is_some_and(|shows| shows.picked || shows.plays || shows.beside.is_some());
        if draws || busy {
            making.version = self.document_count;
        } else if making.open && self.document_count != making.version {
            making.open = false;
        }
        let Some(last) = last.filter(|_| making.open) else {
            return;
        };
        making.seen = making.seen.max(at);
        let mut shows = shows.unwrap_or_default();
        let before = shows.shown.clone();
        // The one with a spot on it stays: the message is about that one.
        let stays = shows.picked || shows.plays || self.state.pointed_spot.is_some();
        if !stays || tries::made(works, &shows.shown).is_none() {
            (shows.picked, shows.beside) = (false, None);
            shows.shown = last.clone();
            let came = tries::made(works, &last).map_or(0, |made| made.at);
            if last.moves && came > making.played && !reduce_motion {
                (making.began, making.played) = (Some(now()), came);
                shows.plays = true;
            }
        }
        if shows.plays {
            let work = tries::work_of(works, &shows.shown);
            let steps = work.map_or(&[][..], |work| &work.tries);
            let clock = making.began.map_or(PLAYS_FOR, |at| since(at).as_secs_f64());
            match work.and_then(|work| work.plays) {
                Some(speed) if steps.len() > 1 && clock < PLAYS_FOR => {
                    shows.shown.number = steps[(clock * speed) as usize % steps.len()].number;
                }
                _ => {
                    shows.plays = false;
                    shows.shown = last;
                }
            }
        }
        making.row = tries::row(works, &shows.shown);
        making.others = tries::others(works, &shows.shown);
        if !shows.plays && shows.shown != before {
            let place = making.row.iter().position(|tile| tile.key == shows.shown);
            // The one after it is in sight too, or the space at the row's end.
            making.scroll.scroll_to_item(place.map_or(0, |at| at + 1));
        }
        self.state.tries = Some(shows);
    }

    /// Reads the pictures the screen needs, one at a time and off the main thread, and lets go of
    /// the others.
    fn read_pictures(
        &mut self,
        shows: Option<&TriesShown>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let making = &mut self.making;
        let mut needs = shows
            .map(|shows| making.needs(&self.state.making, shows))
            .unwrap_or_default();
        // While the row leaves, it leaves with its pictures.
        if shows.is_some() || making.shown.value_at(now()) <= 0.004 {
            let on_stage = self.shown.picture.clone();
            making.pictures.retain(|id, picture| {
                let keeps = needs.contains(id);
                if let Some(old) = picture.take_if(|_| !keeps)
                    && !on_stage.as_ref().is_some_and(|now| Arc::ptr_eq(now, &old))
                {
                    cx.drop_image(old, Some(window));
                }
                keeps
            });
        }
        needs.retain(|id| !making.pictures.contains_key(id));
        let Some(next) = needs
            .into_iter()
            .next()
            .filter(|_| making.reading.is_none())
        else {
            return;
        };
        making.reading = Some(cx.spawn(async move |weak, cx| {
            let job = next.clone();
            let picture = cx.background_executor().spawn(async move { read(&job) });
            let picture = picture.await;
            let _ = weak.update(cx, |view, cx| {
                view.making.pictures.insert(next, picture);
                view.making.reading = None;
                cx.notify();
            });
        }));
    }

    /// The picture on the left of the line, while two are compared.
    pub(super) fn drawing_beside(&self) -> Option<Beside> {
        let shows = self.state.drawings_on_stage()?;
        let beside = shows.beside.as_ref()?;
        Some(Beside {
            picture: (self.making).picture(tries::made(&self.state.making, beside)?, false)?,
            at: shows.split,
            numbers: (beside.number, shows.shown.number),
        })
    }

    /// The row of tries, where the timeline is while the video has the stage.
    pub(super) fn drawings_row(
        &self,
        theme: &CecilTheme,
        (w, h): (f32, f32),
    ) -> impl IntoElement + use<> {
        let making = &self.making;
        let parts = self.state.drawings_on_stage().map(|shows| TriesParts {
            tries: making.row.len(),
            tiles: (making.row.iter().chain(&making.others))
                .map(|tile| {
                    let made = tile.made.as_ref();
                    let picture = made.and_then(|made| making.pictures.get(&id(made, SMALL)));
                    (tile.clone(), picture.cloned().flatten())
                })
                .collect(),
            shows: shows.clone(),
            shape: self.state.project.width.max(1) as f32 / self.state.project.height.max(1) as f32,
            now: std::time::UNIX_EPOCH
                .elapsed()
                .map_or(0, |since| since.as_millis() as u64),
            scroll: making.scroll.clone(),
        });
        let (theme, handler) = (*theme, self.stage_event_handler());
        crate::motion::presence_keep("drawn-tries", parts, move |parts, t| {
            let t = ((t - 0.4) / 0.6).max(0.0);
            crate::stage_drawings::tries_row(&parts, &theme, (w, h), t, &handler)
        })
        .durations(MotionSpec::REVEAL, MotionSpec::LEAVE)
    }

    pub(super) fn handle_drawings_event(&mut self, event: DrawingsEvent) {
        let making = &mut self.making;
        // A spot belongs to the picture it was clicked on.
        let keeps_spot = matches!(event, DrawingsEvent::Use);
        if !keeps_spot && self.state.pointed_spot.take().is_some() {
            self.comment_on_frame = false;
        }
        match event {
            DrawingsEvent::Show => {
                making.left = false;
                making.open = true;
                making.version = self.document_count;
                self.state.playing = false;
                self.end_playback();
                return;
            }
            DrawingsEvent::BackToVideo => {
                making.open = false;
                making.left = true;
                return;
            }
            _ => {}
        }
        let Some(mut shows) = self.state.tries.take() else {
            return;
        };
        let works = &self.state.making;
        match event {
            DrawingsEvent::Take(key) => {
                shows.plays = false;
                if key.work != shows.shown.work || key.moves != shows.shown.moves {
                    // Another thing: its tries are the row now, and there is nothing to compare.
                    shows.beside = None;
                } else if shows.beside.as_ref() == Some(&key) {
                    // The two change sides.
                    shows.beside = Some(shows.shown.clone());
                }
                // On the newest one, the next one shows by itself again.
                shows.picked = shows.beside.is_some()
                    || tries::newest(works).is_none_or(|newest| newest != key);
                shows.shown = key;
            }
            DrawingsEvent::Compare => {
                shows.plays = false;
                shows.picked = true;
                shows.split = 0.5;
                shows.beside = match shows.beside {
                    Some(_) => None,
                    None => tries::neighbor(works, &shows.shown),
                };
            }
            DrawingsEvent::Split(at) => shows.split = at.clamp(0.0, 1.0),
            DrawingsEvent::Play => {
                shows.beside = None;
                shows.picked = false;
                shows.plays = true;
                making.began = Some(now());
            }
            DrawingsEvent::Use => {
                if let Some(made) = tries::made(works, &shows.shown) {
                    let words = format!("Use {} and go on from it.", shows.shown.title());
                    let mut note = ToSend::new(words, None);
                    note.for_agent =
                        format!("Use the drawing \"{}\" and go on from it.", made.name);
                    self.send_to_agent(note, super::ChatSendIntent::Normal);
                }
            }
            DrawingsEvent::Show | DrawingsEvent::BackToVideo => {}
        }
        self.state.tries = Some(shows);
    }
}

#[cfg(test)]
mod tests {
    use cecil_agent::making::{Coming, Work};

    use super::super::tests::TestEngine;
    use super::*;
    use crate::state::{AppScreen, StageMode};
    use crate::theme::BundledFonts;

    /// A work whose pictures are real files in `folder`, one color each.
    fn work(folder: &std::path::Path, tries: u64, comes: bool) -> Work {
        let at = MakingView::new().seen + 1_000 + tries;
        let made = |number: u64| {
            let picture = folder.join(format!("{number}.png"));
            let color = image::Rgb([number as u8 * 40, 9, 9]);
            let drawn = image::RgbImage::from_pixel(64, 36, color);
            drawn.save(&picture).expect("a picture");
            Try {
                number,
                picture,
                src: None,
                name: format!("rider try {number}"),
                change: (number > 1).then(|| "a rounder helmet".to_string()),
                at,
            }
        };
        Work {
            name: "rider".into(),
            tries: (1..=tries).map(made).collect(),
            plays: None,
            under_way: Vec::from_iter(comes.then_some(Coming {
                step: None,
                change: None,
                since: at,
            })),
            at,
        }
    }

    /// The drawings come up by themselves, but never over a playing video or a question with
    /// clips, and not again once the person went back to the video. Any try can be looked at,
    /// compared, written about and taken.
    #[gpui::test]
    fn every_try_can_be_seen_compared_and_written_about(cx: &mut gpui::TestAppContext) {
        let (_engine, bridge, mut commands) = TestEngine::start("cecil-making");
        let folder = bridge.service().config().data_dir.clone();
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut state = crate::state::AppState::demo_populated();
            state.screen = AppScreen::YourVideo;
            state.stage_mode = StageMode::Live;
            (state.board, state.decision) = (None, None);
            state.settings.reduce_motion = true;
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        view.update(cx, |view, _| view.live_bridge = Some(bridge));
        cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(900.0)));
        cx.run_until_parked();
        macro_rules! with {
            ($change:expr) => {{
                view.update(cx, |view, cx| {
                    let change: &dyn Fn(&mut CecilWorkspaceView) = &$change;
                    change(view);
                    cx.notify();
                });
                cx.run_until_parked();
                view.read_with(cx, |view, _| view.drawings_on_stage())
            }};
        }
        macro_rules! press {
            ($id:expr) => {{
                let button = cx.debug_bounds($id).expect($id);
                cx.simulate_click(button.center(), gpui::Modifiers::default());
                cx.run_until_parked();
            }};
        }
        let shows = |view: &CecilWorkspaceView| view.state.tries.clone().expect("drawings");
        let mut said = || {
            std::iter::from_fn(|| commands.try_recv().ok()).find_map(|cmd| match cmd {
                crate::UiCommand::SendChat { text, .. }
                | crate::UiCommand::QueueChat { text, .. }
                | crate::UiCommand::SendSpotMessage { text, .. } => Some(text),
                _ => None,
            })
        };
        let first = work(&folder, 1, true);
        assert!(!with!(|view| view.state.playing = true));
        assert!(
            !with!(|view| view.state.making = vec![first.clone()]),
            "it plays"
        );
        assert!(with!(|view| view.state.playing = false));
        let word = view.read_with(cx, |v, _| crate::stage_word::WordsSaid::may_show(&v.state));
        assert!(!word, "no big word over a drawing");
        assert!(cx.debug_bounds("drawings-together").is_none(), "one alone");

        // The newest one shows until the person takes another, and then theirs stays.
        let three = work(&folder, 3, false);
        with!(|view| view.state.making = vec![three.clone()]);
        assert_eq!(view.read_with(cx, |v, _| shows(v).shown.number), 3);
        press!("try-0");
        let four = work(&folder, 4, false);
        with!(|view| view.state.making = vec![four.clone()]);
        assert_eq!(view.read_with(cx, |v, _| shows(v).shown.number), 1);
        let has_picture = view.read_with(cx, |v, _| v.stage_picture().is_some());
        assert!(has_picture, "the drawing is on the big picture");

        // The one with a spot on it stays when the next one is done, the newest one too.
        press!("try-3");
        view.update(cx, |view, cx| {
            view.handle_stage_event(crate::stage::StageEvent::PinSpot(0.25, 0.1), cx);
        });
        let next = work(&folder, 5, false);
        with!(|view| view.state.making = vec![next.clone()]);
        assert_eq!(view.read_with(cx, |v, _| shows(v).shown.number), 4);
        with!(|view| view.state.making = vec![four.clone()]);
        press!("try-0");

        // A message about a spot names the drawing, and no moment of the video.
        view.update(cx, |view, cx| {
            view.handle_stage_event(crate::stage::StageEvent::PinSpot(0.25, 0.1), cx);
            view.chat_draft = "looks like a ball".into();
            view.submit_chat(super::super::ChatSendIntent::Normal, cx);
        });
        let note = said().expect("a note");
        assert_eq!(
            note,
            "[About the drawing \"rider try 1\", at the spot 25% from its left and 10% from its top]\nlooks like a ball"
        );

        // Two over each other: the line goes where it is pressed.
        press!("drawings-together");
        let beside = view.read_with(cx, |v, _| shows(v).beside.map(|key| key.number));
        assert_eq!(beside, Some(2));
        let line = cx.debug_bounds("drawings-line").expect("the line");
        let at = line.origin + gpui::point(line.size.width * 0.2, line.size.height * 0.5);
        cx.simulate_click(at, gpui::Modifiers::default());
        cx.run_until_parked();
        let split = view.read_with(cx, |v, _| shows(v).split);
        assert!((split - 0.2).abs() < 0.03, "{split}");
        // Another one takes the place of the one that shows, the newest one too.
        press!("try-3");
        with!(|_| ());
        let two = view.read_with(cx, |v, _| {
            (shows(v).shown.number, shows(v).beside.map(|key| key.number))
        });
        assert_eq!(two, (4, Some(2)));
        press!("try-0");
        press!("drawings-together");
        press!("drawings-use");
        assert!(said().expect("a note").contains("\"rider try 1\""));

        press!("drawings-back");
        let five = work(&folder, 5, true);
        assert!(
            !with!(|view| view.state.making = vec![five.clone()]),
            "they left it"
        );
        press!("drawings-show");
        assert!(with!(|_| ()));

        // A question with clips comes first.
        let pick = crate::fixtures::fixture("pick").expect("fixture");
        assert!(!with!(|view| {
            view.state.stage_mode = pick.stage_mode;
            view.state.decision = pick.decision.clone();
        }));
    }
}
