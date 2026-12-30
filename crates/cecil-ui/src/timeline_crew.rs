//! The agents at work, standing under the film at the parts their calls name. `crew_walk` says
//! where and how; this draws them, 12 drawings a second at most and only when one differs.

use std::rc::Rc;

use cecil_store::usage::UsageApp;
use gpui::{
    App, Bounds, IntoElement, MouseButton, Pixels, RenderOnce, Role, SharedString, Window, canvas,
    div, fill, point, prelude::*, px, rgb, size,
};

use super::says::BubblePictures;
use super::{Place, Sheet, TimelineEvent, Track, plain};
use crate::crew_says::{Speaker, Talks, words};
use crate::crew_walk::{Drawn, View, Walks, Worker};
use crate::mascot_art::{Pose, runs};
use crate::mascot_work::Who;
use crate::mascots::Clock;
use crate::motion::{motion_reduced, wake_at};
use crate::reach::Reach;
use crate::state::AppState;

/// How high the row is: the tallest character with its headphones on.
pub(super) const CREW_H: f32 = 76.0;
/// The room over it for what they say.
pub(super) const SAYS_H: f32 = super::says::HIGH;
/// An edit is news for this long.
const NEWS_MS: i64 = 12_000;
/// A call that ended is still work for this long: most calls are shorter than a look at them.
const STILL_BUSY_MS: i64 = 2_500;
/// An agent that has not called for this long sits down.
const QUIET_MS: i64 = 45_000;

/// The agents that have a place in the scene on the timeline. One alone has the big picture to
/// itself (`stage_follow`) and is not drawn here.
pub(crate) fn workers(state: &AppState) -> Vec<Worker> {
    let all = || (state.crew.iter().filter(|agent| agent.working)).chain(&state.crew_leaving);
    if all().count() < 2 {
        return Vec::new();
    }
    let scene = state.scenes.get(state.active_scene_index);
    let now = i64::try_from(crate::live_bridge::now_epoch_ms()).unwrap_or(i64::MAX);
    all()
        .filter_map(|agent| {
            let place = agent.place.as_ref()?;
            scene.filter(|scene| scene.id == place.scene_id)?;
            let app = match agent.app.as_str() {
                "Claude Code" => UsageApp::ClaudeCode,
                "Codex" => UsageApp::Codex,
                "Antigravity" => UsageApp::Agy,
                _ => UsageApp::Other,
            };
            let lately = agent.since_ms.is_some() || now - agent.last_call_ms < STILL_BUSY_MS;
            Some(Worker {
                words: words(agent, place.tool, lately),
                did: words(agent, place.tool, true),
                saved_rev: agent.saved_rev,
                news: now - agent.last_call_ms < NEWS_MS,
                id: agent.id.clone(),
                who: Who::of(app)?,
                at_secs: (place.start_secs + place.end_secs) / 2.0,
                part: (place.start_secs, place.end_secs),
                tool: place.tool,
                quiet: agent.since_ms.is_none() && now - agent.last_call_ms > QUIET_MS,
                busy: lately,
                name: [&agent.role, &agent.app]
                    .into_iter()
                    .find(|n| !n.is_empty())?
                    .clone(),
            })
        })
        .collect()
}

/// Each worker's part has its color along the foot of the shots, over the lines of others there.
pub(super) fn mark_parts(
    sheet: &mut Sheet,
    workers: &[Worker],
    track: Track,
    foot: f32,
    strength: f32,
) {
    for (index, worker) in workers.iter().enumerate() {
        let (from, to) = worker.part;
        let under = (workers[..index].iter())
            .filter(|other| other.part.0 < to && from < other.part.1)
            .count() as f32;
        if let Some((left, w)) = track.span(from, to) {
            let place = Place::new(left, foot - 5.0 * (under + 1.0), w.max(24.0), 5.0);
            sheet.add(strength, plain(place, 0.0, rgb(worker.who.color()).into()));
        }
    }
}

/// What can stand in each worker's bubble, or nothing when the row has no room for bubbles.
pub(super) fn pictures(state: &AppState, row_h: f32) -> Vec<BubblePictures> {
    if row_h < CREW_H + SAYS_H {
        return Vec::new();
    }
    (workers(state).iter())
        .map(|worker| BubblePictures::of(state, worker))
        .collect()
}

type OnEvent = Rc<dyn Fn(TimelineEvent, &mut Window, &mut App)>;

/// The row of characters.
#[derive(IntoElement)]
pub(super) struct CrewRow {
    pub workers: Vec<Worker>,
    pub track: Track,
    pub top: f32,
    /// False while the person plays or drags: everyone holds still.
    pub moves: bool,
    /// How far the row is in view, 0 to 1.
    pub shown: f32,
    pub height: f32,
    /// What stands in each worker's bubble; none at all in a window without room for bubbles.
    pub pictures: Vec<BubblePictures>,
    pub on_event: OnEvent,
}

#[derive(Default)]
struct Stage {
    walks: Walks,
    clock: Clock,
    talks: Talks,
    /// The agent under the pointer: its bubble is open.
    over: Option<String>,
}

impl RenderOnce for CrewRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let stage = window.use_keyed_state("timeline-crew", cx, |_, _| Stage::default());
        let still = motion_reduced(cx);
        let runs = self.moves && !still && window.is_window_active();
        let view = View {
            start: self.track.start,
            seconds: self.track.seconds,
            width: self.track.width,
        };
        let speaks = |walks: &Walks, beat| -> Vec<Speaker> {
            (self.workers.iter().zip(&self.pictures))
                .filter(|(one, _)| !one.quiet)
                .map(|(one, pictures)| Speaker {
                    id: one.id.clone(),
                    there: walks.is_there(&one.id, beat),
                    part: one.part,
                    words: one.words.clone(),
                    did: one.did.clone(),
                    busy: one.busy,
                    saved: one.saved_rev.map(|rev| (rev, pictures.known)),
                    news: one.news,
                })
                .collect()
        };
        let (drawn, mut said, over, due) = stage.update(cx, |stage, _| {
            let beat = stage.clock.beat(runs, crate::motion::now());
            stage.walks.follow(&self.workers, view, beat, still);
            let drawn = stage.walks.drawn(beat, still);
            stage.talks.follow(&speaks(&stage.walks, beat), beat);
            let said = stage.talks.said(beat, still);
            let next = (beat + 1..beat + 24).find(|at| {
                stage.walks.drawn(*at, false) != drawn || stage.talks.said(*at, false) != said
            });
            // Once all are out, the bars wait for their place.
            let rest = if drawn.is_empty() { 1 } else { 24 };
            let due = runs.then(|| stage.clock.wait_for(next.unwrap_or(beat + rest)));
            (drawn, said, stage.over.clone(), due.flatten())
        });
        if let Some(due) = due {
            wake_at(due, window, cx);
        }
        let mut row = div()
            .absolute()
            .top(px(self.top))
            .left_0()
            .w_full()
            .h(px(self.height))
            .opacity(self.shown);
        for one in &drawn {
            let Some(worker) = self.workers.iter().find(|worker| worker.id == one.id) else {
                continue;
            };
            let (at, on_click, on_key) =
                (worker.at_secs, self.on_event.clone(), self.on_event.clone());
            row = row.child(
                div()
                    .absolute()
                    .left(px(one.x - 34.0))
                    .bottom_0()
                    .w(px(68.0))
                    .h(px(CREW_H))
                    .id(SharedString::from(format!("crew-{}", one.id)))
                    .cursor_pointer()
                    .on_hover({
                        let (stage, id) = (stage.clone(), one.id.clone());
                        move |on, _, cx| {
                            stage.update(cx, |stage, cx| {
                                if *on {
                                    stage.over = Some(id.clone());
                                } else if stage.over.as_ref() == Some(&id) {
                                    stage.over = None;
                                }
                                cx.notify();
                            });
                        }
                    })
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!(
                        "{}: {}",
                        worker.name, worker.words
                    )))
                    .also_by_key(move |window, cx| on_key(TimelineEvent::SeekTo(at), window, cx))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        on_click(TimelineEvent::SeekTo(at), window, cx);
                        cx.stop_propagation();
                    }),
            );
        }
        for one in &mut said {
            if over.as_ref() == Some(&one.id) {
                one.since = u64::MAX;
            }
        }
        let bubbles = super::says::Bubbles::of(
            &said,
            &drawn,
            &self.workers,
            &self.pictures,
            (self.track.width, self.height),
            window,
        );
        let picture = canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                for one in &drawn {
                    paint(bounds, one, window);
                }
                bubbles.paint(bounds, window, cx);
            },
        );
        row.child(picture.absolute().inset_0())
    }
}

/// Draws one character on whole pixels of the display, its feet on the row's foot.
fn paint(bounds: Bounds<Pixels>, one: &Drawn, window: &mut Window) {
    let dots = window.scale_factor();
    let on_dots = |v: Pixels| f32::from(v) * dots;
    let cell = (one.who.cell() * dots).round().max(1.0);
    let middle = (on_dots(bounds.origin.x) + one.x * dots).round();
    let ground = on_dots(bounds.origin.y + bounds.size.height).round();
    for run in runs(Pose::Work(one.who, one.does, one.to_left)).iter() {
        let corner = point(
            px((middle + run.x as f32 * cell) / dots),
            px((ground - (run.up + 1) as f32 * cell) / dots),
        );
        let area = size(px(run.w as f32 * cell / dots), px(cell / dots));
        window.paint_quad(fill(Bounds::new(corner, area), rgb(run.rgb)));
    }
}

#[cfg(test)]
mod tests {
    use cecil_agent::call_work::Tool;

    use super::*;
    use crate::state::WorkPlace;

    #[test]
    fn agents_stand_at_real_places_of_this_scene_and_one_alone_does_not() {
        let mut state = AppState::demo_populated();
        let scene = state.scenes[state.active_scene_index].id.clone();
        let at = |scene_id: &str| {
            Some(WorkPlace {
                tool: Tool::Brush,
                scene_id: scene_id.into(),
                start_secs: 2.0,
                end_secs: 4.0,
            })
        };
        let one = state.crew[0].clone();
        let agent = |id: &str, app: &str, place| crate::state::CrewMember {
            id: id.into(),
            app: app.into(),
            working: true,
            place,
            ..one.clone()
        };
        state.crew = vec![agent("a", "Claude Code", at(&scene))];
        assert!(workers(&state).is_empty(), "the big picture follows it");
        // A helper that was done a moment ago still counts.
        state.crew_leaving = vec![agent("h", "Claude Code", at(&scene))];
        assert_eq!(workers(&state).len(), 2);
        state.crew_leaving.clear();
        state.crew.push(agent("b", "Codex", at("elsewhere")));
        state.crew.push(agent("c", "Codex", None));
        state.crew.push(agent("d", "Antigravity", at(&scene)));
        let shown = workers(&state);
        let who: Vec<(&str, Who)> = shown.iter().map(|w| (w.id.as_str(), w.who)).collect();
        assert_eq!(who, [("a", Who::Claude), ("d", Who::Agy)]);
        assert_eq!((shown[0].at_secs, shown[0].part), (3.0, (2.0, 4.0)));
    }
}
