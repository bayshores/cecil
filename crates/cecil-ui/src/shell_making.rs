//! The agent's drawings on the big picture: when they have it, when the video gets it back, and
//! what the buttons under them do. How the sheets lie is in `light_table.rs`.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Instant;

use cecil_agent::making::Try;
use cecil_store::MediaLibrary;
use gpui::{Context, Task, Window};

use super::CecilWorkspaceView;
use super::note::Note;
use crate::light_table::LightTable;
use crate::motion::{now, since};
use crate::stage_drawings::DrawingsEvent;
use crate::stage_frames::{FrameAsk, StageFrame, StagePainter};

/// What the window keeps about the drawings of the open video.
pub(super) struct MakingView {
    project: String,
    table: LightTable,
    /// The table's clock runs from here: its first picture. None until that is drawn.
    began: Option<Instant>,
    /// What was drawn before this moment (in milliseconds) does not come up by itself.
    seen: u64,
    /// `seen` as the drawings came up: what is newer lands on the table.
    since: u64,
    open: bool,
    /// The person went back to the video: the drawings wait until they ask for them.
    left: bool,
    /// The table's picture has the stage.
    on_stage: bool,
    /// The version of the video when the drawings came up.
    version: u64,
    painter: Option<Painter>,
    asked: Option<usize>,
}

/// A thread that draws the table, and the folder with a link to each picture it reads.
struct Painter {
    stage: StagePainter,
    folder: PathBuf,
    _frames: Task<()>,
}

impl MakingView {
    pub fn new() -> Self {
        Self {
            project: String::new(),
            table: LightTable::default(),
            began: None,
            seen: std::time::UNIX_EPOCH
                .elapsed()
                .map_or(0, |since| since.as_millis() as u64),
            since: 0,
            open: false,
            left: false,
            on_stage: false,
            version: 0,
            painter: None,
            asked: None,
        }
    }

    fn clock(&self) -> f64 {
        self.began.map_or(0.0, |began| since(began).as_secs_f64())
    }
}

/// The address of a picture for the renderer: a link in a folder of its own, because a drawing may
/// lie in the agent's folder. `None`: the file is gone.
fn linked(folder: &Path, made: &Try) -> Option<String> {
    let mut hasher = DefaultHasher::new();
    (&made.picture, made.at).hash(&mut hasher);
    let ending = made.picture.extension()?.to_str()?.to_ascii_lowercase();
    let name = format!("{:016x}.{ending}", hasher.finish());
    let link = folder.join(&name);
    if !link.exists() {
        std::os::unix::fs::symlink(&made.picture, &link).ok()?;
    }
    Some(format!("/api/media/{name}"))
}

impl CecilWorkspaceView {
    /// The drawings have the big picture: the film's frame is not asked for.
    pub(super) fn drawings_on_stage(&self) -> bool {
        self.state.drawings_on_stage().is_some()
    }

    /// Follows what the agent draws. Called on every draw of the window.
    pub(super) fn aim_making(
        &mut self,
        window: &mut Window,
        reduce_motion: bool,
        cx: &mut Context<Self>,
    ) {
        let newest = self.state.making.first();
        let at = newest.map_or(0, |work| work.at);
        let draws = newest.is_some_and(|work| work.under_way > 0);
        let making = &mut self.making;
        if making.project != self.state.project.id {
            *making = MakingView {
                project: self.state.project.id.clone(),
                painter: making.painter.take(),
                ..MakingView::new()
            };
        }
        if self.state.playing && making.open {
            making.open = false;
            making.left = true;
        }
        let news = draws || at > making.seen;
        if news && !making.left && !making.open && self.state.drawings_may_show() {
            making.open = true;
            making.since = making.seen;
            making.version = self.document_count;
        }
        let t = making.clock();
        // The agent went on to the video: that is what there is to see now.
        let rests = !draws && !making.table.moves(t) && !making.table.shows().fanned;
        if making.open && rests && self.document_count != making.version {
            making.open = false;
        }
        if draws || !rests {
            making.version = self.document_count;
        }
        if making.open
            && let Some(work) = newest
        {
            let canvas = (self.state.project.width, self.state.project.height);
            making
                .table
                .follow(work, making.since, canvas, t, reduce_motion);
            making.seen = making.seen.max(at);
        }
        let shows = (making.open && !making.table.is_empty()).then(|| making.table.shows());
        self.state.table = shows;
        if !self.drawings_on_stage() {
            if std::mem::take(&mut self.making.on_stage) {
                // The film comes back under the leaving table.
                self.dissolve_stage();
                self.shown.last_ask = None;
            }
            return;
        }
        self.paint_table(t, window, cx);
    }

    fn paint_table(&mut self, t: f64, window: &mut Window, cx: &mut Context<Self>) {
        if self.making.painter.is_none() {
            self.making.painter = self.start_table_painter(cx);
        }
        let shown_height = self.stage_frame_size.get().1 * self.stage_scale;
        let shade = if self.theme().mode.is_dark() {
            0.62
        } else {
            0.26
        };
        let making = &mut self.making;
        let Some(painter) = &making.painter else {
            return;
        };
        let source = |made: &Try| linked(&painter.folder, made);
        if shown_height >= 1.0
            && let Some(document) = making.table.document(t, shade, source)
        {
            // The table gives the same document as long as nothing on it moves.
            let this = std::sync::Arc::as_ptr(&document) as usize ^ shown_height.to_bits() as usize;
            if making.asked.replace(this) != Some(this) {
                painter.stage.ask(FrameAsk {
                    document,
                    time_secs: 0.0,
                    shown_height,
                    scene_index: 0,
                    full_quality: false,
                    see_through: true,
                    shot_picture: None,
                });
            }
        }
        if making.began.is_some() && making.table.moves(t) && window.is_visible() {
            window.request_animation_frame();
        }
    }

    fn start_table_painter(&self, cx: &mut Context<Self>) -> Option<Painter> {
        // A window test allows no thread beside it.
        if cfg!(test) {
            return None;
        }
        let data = &self.live_bridge.as_ref()?.service().config().data_dir;
        let folder = data.join("cache").join("light-table");
        // Only links lie there, and the last run's are of no use.
        for old in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            if old.file_type().is_ok_and(|kind| kind.is_symlink()) {
                let _ = std::fs::remove_file(old.path());
            }
        }
        let library = MediaLibrary::open(&folder).ok()?;
        let (stage, mut frames) = StagePainter::start(library);
        let task = cx.spawn(async move |weak, cx| {
            while let Some(frame) = frames.recv().await {
                let alive = weak.update(cx, |view, cx| {
                    view.take_table_frame(frame);
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
        });
        Some(Painter {
            stage,
            folder,
            _frames: task,
        })
    }

    fn take_table_frame(&mut self, frame: StageFrame) {
        match frame {
            StageFrame::Drawn { image, .. } if self.drawings_on_stage() => {
                self.making.began.get_or_insert_with(now);
                if !std::mem::replace(&mut self.making.on_stage, true) {
                    self.dissolve_stage();
                }
                self.show_stage_image(Some(image));
            }
            StageFrame::Problem(problem) => eprintln!("cecil: the light table: {problem}"),
            StageFrame::Drawn { .. } | StageFrame::ShotPictureKept => {}
        }
    }

    pub(super) fn handle_drawings_event(&mut self, event: &DrawingsEvent) {
        let t = self.making.clock();
        let making = &mut self.making;
        match event {
            DrawingsEvent::Show => {
                making.left = false;
                making.open = true;
                making.since = making.seen;
                making.version = self.document_count;
                self.state.playing = false;
                self.end_playback();
            }
            DrawingsEvent::BackToVideo => {
                making.open = false;
                making.left = true;
            }
            DrawingsEvent::FanOut => {
                let out = !making.table.shows().fanned;
                making.table.fan(out, t);
            }
            DrawingsEvent::Take(x, y) => {
                making.table.take((f64::from(*x), f64::from(*y)), t);
            }
            DrawingsEvent::TakeSpot(spot) => {
                making.table.take_spot(*spot, t);
            }
            DrawingsEvent::Use => {
                if let Some(picked) = making.table.shows().picked {
                    let words = format!("Use the drawing \"{picked}\" and go on from it.");
                    let note = Note::new(words, None);
                    self.send_note(note, super::ChatSendIntent::Normal);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use cecil_agent::making::Work;

    use super::super::tests::TestEngine;
    use super::*;
    use crate::state::{AppScreen, StageMode};
    use crate::theme::BundledFonts;

    fn work(tries: u64, under_way: usize) -> Work {
        let at = MakingView::new().seen + 1_000 + tries;
        let made = |number| Try {
            number,
            picture: PathBuf::from(format!("/drawings/{number}.png")),
            src: None,
            name: format!("rider try {number}"),
            at,
        };
        Work {
            name: "rider".into(),
            tries: (1..=tries).map(made).collect(),
            plays: None,
            under_way,
            at,
        }
    }

    /// The drawings come up by themselves, but never over a playing video or a question with
    /// clips, and not again once the person went back to the video.
    #[gpui::test]
    fn drawings_come_up_until_the_person_goes_back_to_the_video(cx: &mut gpui::TestAppContext) {
        let (_engine, bridge, mut commands) = TestEngine::start("cecil-making");
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut state = crate::state::AppState::demo_populated();
            state.screen = AppScreen::YourVideo;
            state.stage_mode = StageMode::Live;
            state.board = None;
            state.decision = None;
            state.settings.reduce_motion = true;
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        view.update(cx, |view, _| view.live_bridge = Some(bridge));
        cx.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(800.0)));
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
        assert!(!with!(|view| view.state.playing = true));
        assert!(
            !with!(|view| view.state.making = vec![work(1, 1)]),
            "it plays"
        );
        assert!(
            with!(|view| view.state.playing = false),
            "an empty sheet waits"
        );
        let word = view.read_with(cx, |v, _| crate::stage_word::WordsSaid::may_show(&v.state));
        assert!(!word, "no big word over a drawing");

        // An older drawing is taken from the spread sheets, and the agent goes on from it.
        with!(|view| view.state.making = vec![work(3, 0)]);
        press!("drawings-all");
        let canvas = cx.debug_bounds("stage-drawings").expect("the sheets");
        let first = canvas.origin + gpui::point(canvas.size.width * 0.25, canvas.size.height * 0.5);
        cx.simulate_click(first, gpui::Modifiers::default());
        cx.run_until_parked();
        press!("drawings-use");
        let sent = std::iter::from_fn(|| commands.try_recv().ok()).find_map(|cmd| match cmd {
            crate::UiCommand::SendChat { text, .. } | crate::UiCommand::QueueChat { text, .. } => {
                Some(text)
            }
            _ => None,
        });
        assert!(sent.expect("a note").contains("rider try 1"));

        press!("drawings-back");
        assert!(
            !with!(|view| view.state.making = vec![work(4, 1)]),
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
