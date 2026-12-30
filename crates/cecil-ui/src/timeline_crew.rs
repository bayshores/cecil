//! The agents at work, standing under the film at the parts their calls name. `crew_walk` says
//! where and how; this draws them, 12 drawings a second at most and only when one differs.

use std::rc::Rc;
use std::time::Duration;

use cecil_agent::call_work::Tool;
use cecil_store::usage::UsageApp;
use gpui::{
    App, Bounds, IntoElement, MouseButton, Pixels, RenderOnce, Role, SharedString, Window, canvas,
    div, fill, point, prelude::*, px, rgb, size,
};

use super::says::BubblePictures;
use super::strip::{StripDrawn, Strips};
use super::{Place, Sheet, TimelineEvent, Track, plain};
use crate::crew_says::{Speaker, Talks, words};
use crate::crew_walk::{Drawn, Helping, View, Walks, Worker};
use crate::mascot_art::{Pose, runs};
use crate::mascot_work::Who;
use crate::mascots::Clock;
use crate::motion::{motion_reduced, wake_at};
use crate::reach::Reach;
use crate::state::{AppState, CrewMember, WorkPlace};
use crate::theme::CecilTheme;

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

fn now_ms() -> i64 {
    i64::try_from(crate::live_bridge::now_epoch_ms()).unwrap_or(i64::MAX)
}

/// Everyone at work on the video, those that were done a moment ago too. One alone has the big
/// picture to itself (`stage_follow`) and is not drawn.
fn at_work(state: &AppState) -> Vec<&CrewMember> {
    let working = state.crew.iter().filter(|agent| agent.working);
    let all: Vec<_> = working.chain(&state.crew_leaving).collect();
    if all.len() < 2 { Vec::new() } else { all }
}

/// The part of the scene on the timeline where `agent` works.
fn place_of<'a>(state: &AppState, agent: &'a CrewMember) -> Option<&'a WorkPlace> {
    let scene = state.scenes.get(state.active_scene_index)?;
    (agent.place.as_ref()).filter(|place| place.scene_id == scene.id)
}

/// The agents that have a place in the scene on the timeline.
pub(crate) fn workers(state: &AppState) -> Vec<Worker> {
    (at_work(state).into_iter())
        .filter_map(|agent| worker(state, agent, place_of(state, agent)?.into()))
        .collect()
}

/// The one agent at work, which is not drawn: only its part has its color.
pub(super) fn alone(state: &AppState) -> Vec<Worker> {
    let mut working = state.crew.iter().filter(|agent| agent.working);
    let (Some(agent), None) = (working.next(), working.next()) else {
        return Vec::new();
    };
    (place_of(state, agent).and_then(|place| worker(state, agent, place.into())))
        .into_iter()
        .collect()
}

/// The agents at work without such a place, who stand on the note box: the one that leads first.
pub(crate) fn on_note_box(state: &AppState) -> Vec<Worker> {
    let mut all: Vec<&CrewMember> = (at_work(state).into_iter())
        .filter(|agent| agent.working && place_of(state, agent).is_none())
        .filter(|agent| !is_leaving(state, &agent.id))
        .collect();
    all.sort_by_key(|agent| !agent.leads);
    (all.into_iter())
        .filter_map(|agent| {
            let at = At {
                tool: agent.tool.unwrap_or(Tool::Magnifier),
                part: (0.0, 0.0),
            };
            let mut worker = worker(state, agent, at)?;
            // A call that is no job, like reading the outline, needs no tool.
            worker.busy &= agent.tool.is_some();
            // One that leads waits for the others; it does not rest.
            worker.quiet &= !agent.leads;
            Some(worker)
        })
        .collect()
}

/// True while `agent` is drawn as a character, so no other row has to say what it does.
pub(crate) fn is_drawn(state: &AppState, agent: &CrewMember) -> bool {
    who(agent).is_some() && at_work(state).iter().any(|one| one.id == agent.id)
}

/// What an agent works with, and at which seconds.
struct At {
    tool: Tool,
    part: (f64, f64),
}

impl From<&WorkPlace> for At {
    fn from(place: &WorkPlace) -> Self {
        Self {
            tool: place.tool,
            part: (place.start_secs, place.end_secs),
        }
    }
}

fn is_leaving(state: &AppState, id: &str) -> bool {
    state.crew_leaving.iter().any(|agent| agent.id == id)
}

fn who(agent: &CrewMember) -> Option<Who> {
    Who::of(match agent.app.as_str() {
        "Claude Code" => UsageApp::ClaudeCode,
        "Codex" => UsageApp::Codex,
        "Antigravity" => UsageApp::Agy,
        _ => UsageApp::Other,
    })
}

fn worker(state: &AppState, agent: &CrewMember, At { tool, part }: At) -> Option<Worker> {
    let now = now_ms();
    let leaving = is_leaving(state, &agent.id);
    let lately = agent.since_ms.is_some() || now - agent.last_call_ms < STILL_BUSY_MS;
    Some(Worker {
        words: words(agent, tool, lately),
        did: words(agent, tool, true),
        saved_rev: agent.saved_rev,
        news: now - agent.last_call_ms < NEWS_MS,
        helper: (agent.helper || leaving).then(|| Helping {
            since_ms: agent.came_ms,
            left_ms: leaving.then_some(agent.last_call_ms),
        }),
        note: agent.note.clone(),
        id: agent.id.clone(),
        who: who(agent)?,
        at_secs: (part.0 + part.1) / 2.0,
        part,
        tool,
        quiet: agent.since_ms.is_none() && now - agent.last_call_ms > QUIET_MS,
        busy: lately,
        name: [&agent.role, &agent.app]
            .into_iter()
            .find(|n| !n.is_empty())?
            .clone(),
    })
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

/// What can stand in each worker's bubble and on its card.
pub(super) fn pictures(state: &AppState) -> Vec<BubblePictures> {
    (workers(state).iter())
        .map(|worker| BubblePictures::of(state, worker))
        .collect()
}

pub(super) type OnEvent = Rc<dyn Fn(TimelineEvent, &mut Window, &mut App)>;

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
    /// What can stand in each worker's bubble and on its card.
    pub pictures: Vec<BubblePictures>,
    pub theme: CecilTheme,
    pub on_event: OnEvent,
}

#[derive(Default)]
struct Stage {
    walks: Walks,
    clock: Clock,
    talks: Talks,
    strips: Strips,
    /// The agents under the pointer, the newest last: its card is open.
    pointed: Vec<(Spot, String)>,
    /// The agent whose card the keyboard opened.
    picked: Option<String>,
}

/// What of an agent the pointer is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    Body,
    Bubble,
    Card,
}

impl Stage {
    /// Everyone and every note at `beat`.
    fn draw(&self, width: f32, beat: u64, still: bool) -> (Vec<Drawn>, Vec<StripDrawn>) {
        let mut drawn = self.walks.drawn(beat, still);
        let strips = self.strips.draw(&mut drawn, width, beat);
        (drawn, strips)
    }

    fn point(&mut self, on: bool, spot: Spot, agent: &str) {
        self.pointed
            .retain(|(at, id)| (*at, id.as_str()) != (spot, agent));
        if on {
            self.picked = None;
            self.pointed.push((spot, agent.to_string()));
        }
    }

    /// Whose card is open.
    fn open(&self) -> Option<String> {
        let pointed = self.pointed.last().map(|(_, id)| id);
        pointed.or(self.picked.as_ref()).cloned()
    }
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
                .filter(|(one, _)| !one.quiet && self.height >= CREW_H + SAYS_H)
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
        let ((drawn, strips), mut said, open, due) = stage.update(cx, |stage, _| {
            let beat = stage.clock.beat(runs, crate::motion::now());
            stage.walks.follow(&self.workers, view, beat, still);
            let here = |id: &String| self.workers.iter().any(|worker| worker.id == *id);
            stage.pointed.retain(|(_, id)| here(id));
            stage.picked = stage.picked.take().filter(here);
            let width = self.track.width;
            let standing = stage.walks.drawn(beat, still);
            (stage.strips).follow(&self.workers, &standing, width, beat, still);
            let drawn = stage.draw(width, beat, still);
            stage.talks.follow(&speaks(&stage.walks, beat), beat);
            let said = stage.talks.said(beat, still);
            let next = (beat + 1..beat + 24).find(|at| {
                stage.draw(width, *at, false) != drawn || stage.talks.said(*at, false) != said
            });
            // Once all are out, the bars wait for their place.
            let rest = if drawn.0.is_empty() { 1 } else { 24 };
            let due = runs.then(|| stage.clock.wait_for(next.unwrap_or(beat + rest)));
            // While the person plays or drags, nothing opens.
            let open = stage.open().filter(|_| self.moves);
            (drawn, said, open, due.flatten())
        });
        if let Some(due) = due {
            wake_at(due, window, cx);
        }
        let points = |spot: Spot, id: &str| {
            let (stage, id) = (stage.clone(), id.to_string());
            move |on: &bool, _: &mut Window, cx: &mut App| {
                stage.update(cx, |stage, cx| {
                    stage.point(*on, spot, &id);
                    cx.notify();
                });
            }
        };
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
                    .on_hover(points(Spot::Body, &one.id))
                    .control(
                        Role::Button,
                        format!("{}: {}", worker.name, worker.words),
                        &self.theme,
                    )
                    .also_by_key({
                        let (stage, id) = (stage.clone(), one.id.clone());
                        move |window, cx| {
                            stage.update(cx, |stage, cx| {
                                let opens = stage.picked.as_ref() != Some(&id);
                                stage.picked = opens.then(|| id.clone());
                                cx.notify();
                            });
                            on_key(TimelineEvent::SeekTo(at), window, cx);
                        }
                    })
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        on_click(TimelineEvent::SeekTo(at), window, cx);
                        cx.stop_propagation();
                    }),
            );
        }
        for one in &mut said {
            if open.as_ref() == Some(&one.id) {
                one.since = u64::MAX;
            }
        }
        let bubbles = super::says::Bubbles::of(
            &said,
            &drawn,
            &self.workers,
            &self.pictures,
            (self.track.width, self.height),
            open.as_deref(),
            window,
        );
        for (id, place) in &bubbles.places {
            row = row.child(
                div()
                    .absolute()
                    .left(px(place.x))
                    .top(px(place.y))
                    .w(px(place.w))
                    .h(px(place.h))
                    .id(SharedString::from(format!("crew-says-{id}")))
                    .on_hover(points(Spot::Bubble, id)),
            );
        }
        let card = open.and_then(|id| {
            let index = self.workers.iter().position(|worker| worker.id == id)?;
            let x = drawn.iter().find(|one| one.id == id)?.x;
            let worker = &self.workers[index];
            if (worker.helper.as_ref()).is_some_and(|helper| helper.left_ms.is_none()) {
                // Its seconds go on.
                wake_at(crate::motion::now() + Duration::from_secs(1), window, cx);
            }
            Some(super::card::card(
                worker,
                self.pictures.get(index)?,
                super::card::Beside {
                    x,
                    width: self.track.width,
                    height: self.height,
                    now_ms: now_ms(),
                },
                &self.theme,
                points(Spot::Card, &id),
                self.on_event.clone(),
                window,
            ))
        });
        let strips: Vec<_> = (strips.iter())
            .flat_map(|one| super::strip::marks(one, self.height, window))
            .collect();
        let picture = canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                for one in &drawn {
                    paint(bounds, one, window);
                }
                bubbles.paint(bounds, window, cx);
                for mark in &strips {
                    mark.paint(bounds.origin, window, cx);
                }
            },
        );
        row.child(picture.absolute().inset_0()).children(card)
    }
}

/// Draws one character on whole pixels of the display, its feet on the row's foot.
pub(super) fn paint(bounds: Bounds<Pixels>, one: &Drawn, window: &mut Window) {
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
    use super::*;

    #[test]
    fn the_card_stays_while_the_pointer_goes_from_the_agent_to_it() {
        let mut stage = Stage {
            picked: Some("a".into()),
            ..Stage::default()
        };
        assert_eq!(stage.open().as_deref(), Some("a"), "opened by the keyboard");
        stage.point(true, Spot::Body, "b");
        // Which of the two the pointer tells first is not known.
        stage.point(true, Spot::Card, "b");
        stage.point(false, Spot::Body, "b");
        assert_eq!(stage.open().as_deref(), Some("b"));
        stage.point(false, Spot::Card, "b");
        assert_eq!(stage.open(), None);
    }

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
        // The others stand on the note box, the one that leads first.
        let on_box = |state: &AppState| -> Vec<String> {
            let all = on_note_box(state);
            all.into_iter().map(|worker| worker.id).collect()
        };
        assert_eq!(on_box(&state), ["b", "c"]);
        state.crew[2].leads = true;
        assert_eq!(on_box(&state), ["c", "b"]);
        assert!(state.crew.iter().all(|agent| is_drawn(&state, agent)));
    }
}
