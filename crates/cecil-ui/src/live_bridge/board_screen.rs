//! The storyboard on the screen: its film for the player and the timeline, and what the person
//! does with its shots.

use cecil_agent::board_film::{self, BoardFilm, FilmShot};
use cecil_agent::look::{ShotPictureAnswer, ShotPictureAsk};
use cecil_agent::new_look::{self, LookAnswer};
use cecil_agent::stops::StopKind;
use cecil_schema::{Layer, LayerType, ThreeStops};

use super::*;
use crate::lanes::{LaneBlock, from_capital};
use crate::state::{AgentNext, BoardMoment, BoardVersion};

/// What the person does with one shot of the storyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoardWork {
    /// The versions were opened: make the film and the picture of each.
    ShowVersions,
    UseVersion(char),
    RemoveShot,
}

/// The film or the picture of one version, as the engine made it.
#[derive(Clone, Debug)]
pub enum VersionPart {
    Film(Arc<Document>),
    Picture(Arc<gpui::RenderImage>),
}

/// What an answer about the storyboard or a new look says to the engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BoardAnswer {
    /// The decision, and the message the agent reads.
    Storyboard(StopDecision, &'static str),
    Look(LookAnswer),
}

/// The answer on the button at `choice`, and what the person is told once it is saved. `several`:
/// the question is about more than one new thing.
pub(super) fn answer_of(
    kind: DecisionKind,
    choice: usize,
    several: bool,
) -> Option<(BoardAnswer, &'static str)> {
    use BoardAnswer::{Look, Storyboard};
    use StopDecision::{Approve, ApproveWithNotes, Reject};
    Some(match (kind, choice) {
        (DecisionKind::Storyboard, 0) => (Storyboard(Approve, ""), AgentNext::MakesVideo.words()),
        (DecisionKind::Storyboard, 1) => (
            Storyboard(ApproveWithNotes, "You decide"),
            AgentNext::Decides.words(),
        ),
        (DecisionKind::RoughCut, 0) => (Storyboard(Approve, ""), AgentNext::Finishes.words()),
        (DecisionKind::RoughCut, 1) => (
            Storyboard(Reject, START_OVER),
            AgentNext::StartsOver.words(),
        ),
        (DecisionKind::RoughCut, 2) => (
            Storyboard(ApproveWithNotes, "You decide"),
            AgentNext::Decides.words(),
        ),
        (DecisionKind::NewLook, 0) => (
            Look(LookAnswer::Keep),
            if several {
                "Okay, I kept all of that in your video."
            } else {
                "Okay, it stays in your video."
            },
        ),
        (DecisionKind::NewLook, 1) => (
            Look(LookAnswer::LeaveOut),
            if several {
                "Okay, I took all of that out of your video."
            } else {
                "Okay, I took it out of your video."
            },
        ),
        (DecisionKind::NewLook, 2) => (Look(LookAnswer::TryAnother), AgentNext::TriesElse.words()),
        _ => return None,
    })
}

/// Saves the switch "Show me first".
pub(super) async fn set_stops(
    ctx: &mut CommandCtx<'_>,
    stops: ThreeStops,
    project_id: Option<String>,
) {
    let saved =
        cecil_agent::approval_mode::set_three_stops(ctx.service, stops, project_id.as_deref())
            .await;
    // After a failed save too: the window goes back to what is saved.
    ctx.sync().await;
    if let Err(why) = saved {
        ctx.fail(not_saved(&why));
    }
}

/// What the person reads when a change was not saved: a refusal in its own words, nothing broke.
fn not_saved(why: &AgentError) -> String {
    match why {
        AgentError::InvalidInput(reason) => sentence(reason),
        _ => "Sorry, something broke and I couldn't save your change.".to_string(),
    }
}

/// `words` with a capital first and a full stop last.
pub(super) fn sentence(words: &str) -> String {
    let words = from_capital(words.trim());
    if words.ends_with(['.', '!', '?']) {
        words
    } else {
        words + "."
    }
}

/// Does what the person asked with a shot. A refusal says why.
pub(super) async fn work(
    ctx: &mut CommandCtx<'_>,
    project_id: String,
    shot: String,
    work: BoardWork,
) {
    let done = match work {
        BoardWork::ShowVersions => {
            // Beside the bridge: each version builds a whole film.
            let (service, queue) = (ctx.service.clone(), Arc::clone(ctx.queue));
            let notify = ctx.notify.clone();
            ctx.rt.spawn(async move {
                let sent = send_versions(&service, &project_id, &shot, |event| {
                    push_event(&queue, &notify, event);
                })
                .await;
                if sent.is_err() {
                    let text = "Sorry, the other versions of this clip didn't open.";
                    push_event(&queue, &notify, LiveEvent::ErrorFlash(text.to_string()));
                }
            });
            return;
        }
        BoardWork::UseVersion(letter) => {
            board_film::use_version(ctx.service, &project_id, &shot, letter).await
        }
        BoardWork::RemoveShot => board_film::remove_shot(ctx.service, &project_id, &shot).await,
    };
    ctx.sync().await;
    if let Err(why) = done {
        ctx.fail(not_saved(&why));
    }
}

/// Sends the film with each other version of `shot` in it, the nearest first.
async fn send_versions(
    service: &AgentService,
    project_id: &str,
    shot: &str,
    tell: impl Fn(LiveEvent),
) -> Result<(), AgentError> {
    let film = board_film::board_film(service, project_id).await?;
    let shots = film.map(|film| film.shots).unwrap_or_default();
    let versions = shots.into_iter().find(|own| own.id == shot);
    for version in versions.map(|own| own.versions).unwrap_or_default() {
        if version.letter != 'A' {
            let film = board_film::version_film(service, project_id, shot, version.letter).await?;
            tell(LiveEvent::Version {
                shot: shot.to_string(),
                letter: version.letter,
                part: VersionPart::Film(film.document),
            });
        }
    }
    Ok(())
}

impl LiveDesktopBridge {
    /// Makes the small picture of one version: the middle of its shot in `film`.
    pub(crate) fn request_version_picture(
        &self,
        film: Arc<Document>,
        shot: String,
        letter: char,
        time_secs: f64,
    ) {
        let (queue, notify) = (Arc::clone(&self.event_rx), self.notify_tx.clone());
        let mut ask = Some(ShotPictureAsk {
            shot_id: shot,
            slot: 0,
            scene_index: 0,
            time_secs,
            held_key: None,
        });
        self.shot_painter.paint(
            film,
            move || ask.take(),
            move |ask, answer| {
                let ShotPictureAnswer::Picture { frame, .. } = answer else {
                    return;
                };
                if let Some(picture) =
                    crate::shell::rgba_to_render_image(frame.width, frame.height, &frame.data)
                {
                    let event = LiveEvent::Version {
                        shot: ask.shot_id,
                        letter,
                        part: VersionPart::Picture(picture),
                    };
                    push_event(&queue, &notify, event);
                }
            },
        );
    }
}

/// The id of the question about the storyboard or a new look, whichever `kind` is asked now.
pub(super) fn waiting_id(state: &AgentState, kind: DecisionKind) -> Option<String> {
    match kind {
        DecisionKind::NewLook => Some(value_id(new_look::waiting(state)?).to_string()),
        _ => Some(waiting_stop(state)?.id),
    }
}

/// The question about a new look, for the screen.
pub(super) fn look_question(project_id: &str, state: &AgentState) -> Option<DecisionPayload> {
    let round = new_look::waiting(state)?;
    let items = round["items"].as_array().into_iter().flatten();
    let named = |item: &Value| {
        let at = format_short_time(item["from"].as_f64()?);
        Some(format!("{} at {at}", item["name"].as_str()?))
    };
    let names: Vec<String> = items.filter_map(named).collect();
    let (about, asked, answers) = look_words(&names);
    let target = DecisionTarget::new(project_id, value_id(round));
    Some(question(
        DecisionKind::NewLook,
        target,
        asked,
        about,
        &answers,
    ))
}

/// The message, the question and the answers about the new things `names`, each with its time.
pub(crate) fn look_words(names: &[String]) -> (String, &'static str, [&'static str; 3]) {
    let (last, before) = match names {
        [] => ("something", &[][..]),
        // More than five are counted.
        [first @ .., _] if first.len() >= COUNTS.len() => ("", &names[..COUNTS.len()]),
        [before @ .., last] => (last.as_str(), before),
    };
    if before.is_empty() {
        let about = format!("I put something new in your video: {last}.");
        let answers = ["Keep it", "Leave it out", "Try another"];
        return (about, "Want me to keep it?", answers);
    }
    let more = names.len() - before.len();
    let (count, last) = match COUNTS.get(names.len() - 1) {
        Some(count) => ((*count).to_string(), last.to_string()),
        None => (names.len().to_string(), format!("{more} more")),
    };
    let before = before.join(", ");
    let about = format!("I put {count} new things in your video: {before} and {last}.");
    let answers = ["Keep them", "Leave them out", "Try others"];
    (about, "Want me to keep them?", answers)
}

const COUNTS: [&str; 5] = ["one", "two", "three", "four", "five"];

/// The button under the rough cut. About the storyboard a person can still write it.
const START_OVER: &str = "Start over";

/// The message, the question and the answers about the storyboard.
pub(crate) const BOARD_WORDS: (&str, &str, &[&str]) = (
    "I made a rough plan for your video. Click any clip to play it.",
    "Should I make the real video from this?",
    &["Make it", "You decide"],
);

/// The message, the question and the answers about the rough cut.
pub(crate) const ROUGH_WORDS: (&str, &str, &[&str]) = (
    "I made a rough version of your video. Press Play to watch it.",
    "Should I finish the video like this?",
    &["Finish it", START_OVER, "You decide"],
);

/// The question about the rough cut that waits. Of the agent's long ask only what the person alone
/// can answer is there.
pub(super) fn rough_question(target: DecisionTarget, ask: &str) -> DecisionPayload {
    let (about, asked, answers) = ROUGH_WORDS;
    let lines = std::iter::once(about.to_string()).chain(stop_person_lines(ask));
    let about = lines.collect::<Vec<_>>().join("\n");
    question(DecisionKind::RoughCut, target, asked, about, answers)
}

fn question(
    kind: DecisionKind,
    target: DecisionTarget,
    question: &str,
    about: String,
    answers: &[&str],
) -> DecisionPayload {
    let option = |(letter, title): (char, &&str)| DecisionOption {
        id: format!("answer-{letter}"),
        letter,
        title: title.to_string(),
        detail: String::new(),
        recommended: letter == 'A',
        pick_label: title.to_string(),
    };
    DecisionPayload {
        kind,
        target,
        question: question.to_string(),
        context_detail: Some(about),
        options: ('A'..='C').zip(answers).map(option).collect(),
        watched_index: 0,
        span_start_secs: None,
        span_end_secs: None,
        message_text: String::new(),
        primary_label: answers[0].to_string(),
        secondary_label: None,
        reject_label: None,
        film: None,
        quick: Default::default(),
        mixes: Vec::new(),
    }
}

/// What the video looked like when a storyboard's question was asked: a picked idea may be in it.
pub(super) struct BeforeBuild {
    project: String,
    question: String,
    layers: Vec<Layer>,
}

/// Why the storyboard's film is on the screen without a question.
pub(super) struct FilmStays {
    question: String,
    /// The person asked for a change: what they saw stays, not what the agent works on.
    as_asked: bool,
}

/// The film of the last storyboard question that waited, as the person saw it.
pub(super) struct AskedFilm {
    project: String,
    question: String,
    film: BoardFilm,
}

/// Before the agent asks about its storyboard, the film shows what is drawn so far.
/// After the person's yes to the storyboard, or their words about what to change, its film stays:
/// until the agent's work puts the first picture in the video that was not there when it asked, or
/// until it asks again. A yes that no person gave (Auto, a setting) shows nothing. `kept` holds the
/// last question's video, so it is read once.
pub(super) async fn film_stays(
    service: &AgentService,
    kept: &mut Option<BeforeBuild>,
    state: &AgentState,
    document: &Document,
) -> Option<FilmStays> {
    let board = document.board.as_ref()?;
    let last = last_board_round(state);
    if last.is_none() && cecil_agent::board::active_approval(state).is_none() {
        // The agent still draws it, and nothing is built: the person watches it grow.
        let first = !board.shots.is_empty() && pictures_of(document).next().is_none();
        return first.then(|| FilmStays {
            question: String::new(),
            as_asked: false,
        });
    }
    let change = last.filter(|round| asks_change(round));
    let (question, asked_at) = if let Some(round) = change {
        (&round["id"], &round["rev"])
    } else {
        let yes = &state.boards[cecil_agent::board::active_approval(state)?];
        let person = matches!(yes["by"].as_str(), Some("chat" | "dashboard"));
        if !person || !yes["lapsed"].is_null() {
            return None;
        }
        (&yes["stop"], &yes["rev"])
    };
    let question = question.as_str()?;
    if !(kept.as_ref()).is_some_and(|k| k.project == document.id && k.question == question) {
        let store = service.store();
        let old = store.get_project_revision(&document.id, asked_at.as_u64()?);
        *kept = Some(BeforeBuild {
            project: document.id.clone(),
            question: question.to_string(),
            layers: pictures_of(&old.await.ok()??).cloned().collect(),
        });
    }
    let before = &kept.as_ref()?.layers;
    let nothing_new = pictures_of(document).all(|layer| before.contains(layer));
    nothing_new.then(|| FilmStays {
        question: question.to_string(),
        as_asked: change.is_some(),
    })
}

/// What the agent does about the person's last answer: about the storyboard, or about the ideas
/// when those were answered later.
pub(super) fn agent_next(state: &AgentState) -> Option<AgentNext> {
    let board = last_board_round(state);
    let board_at = board.and_then(|round| round["answeredAt"].as_str());
    let next = match board.and_then(StopStatus::of) {
        Some(StopStatus::Waiting) => return None,
        Some(status) if status.is_passing() => return Some(AgentNext::MakesVideo),
        Some(StopStatus::Rejected) if board.is_some_and(asks_change) => Some(AgentNext::ChangesIt),
        Some(StopStatus::Rejected) => Some(AgentNext::StartsOver),
        _ => None,
    };
    let ideas = list_tries(state).pop();
    let ideas = ideas.filter(|round| next.is_none() || round["pickedAt"].as_str() > board_at);
    match ideas.as_ref().and_then(|round| round["status"].as_str()) {
        Some("waiting") => None,
        Some("yours" | "allowed") => Some(AgentNext::Decides),
        Some("none") => Some(AgentNext::TriesElse),
        _ => next,
    }
}

/// The person did not want the storyboard: it is off the screen until the agent asks about the
/// next one.
pub(super) fn turned_down(state: &AgentState) -> bool {
    last_board_round(state).is_some_and(|round| {
        StopStatus::of(round) == Some(StopStatus::Rejected) && !asks_change(round)
    })
}

fn last_board_round(state: &AgentState) -> Option<&Value> {
    (state.stops.iter().rev()).find(|round| round["kind"] == "board")
}

/// The person's answer to the storyboard is words about what to change.
fn asks_change(round: &Value) -> bool {
    let words = round["answer"].as_str().unwrap_or_default().trim();
    StopStatus::of(round) == Some(StopStatus::Rejected)
        && !words.is_empty()
        && !words.eq_ignore_ascii_case(START_OVER)
}

/// Everything in the video that can be seen.
fn pictures_of(document: &Document) -> impl Iterator<Item = &Layer> {
    let layers = document.scenes.iter().flat_map(|scene| &scene.layers);
    layers.filter(|layer| layer.layer_type != LayerType::Audio)
}

/// While a question about the storyboard or a new look waits, puts what it is about on the
/// screen. The storyboard's film takes the place of the project everywhere the window draws from
/// the document; it is never saved. It can stay there without a question (`film_stays`). `asked`
/// holds the last film that was asked about.
pub(super) async fn show(
    service: &AgentService,
    payload: &mut WorkspaceSyncPayload,
    shown: &mut Option<Document>,
    asked: &mut Option<AskedFilm>,
    stays: Option<FilmStays>,
) {
    if let (Some(stays), Some(project)) = (stays, &payload.active_project) {
        // Made versions to pick from have the big picture for themselves.
        let picks = (payload.decision.as_ref()).is_some_and(|d| d.kind.is_round_of_versions());
        if picks {
            return;
        }
        let seen = (asked.as_ref()).filter(|asked| {
            stays.as_asked && asked.project == project.id && asked.question == stays.question
        });
        let film = match seen {
            Some(asked) => Some(asked.film.clone()),
            None => (board_film::board_film(service, &project.id).await).unwrap_or_default(),
        };
        if let Some(film) = film {
            show_film(payload, &film, stays.question);
            *shown = Some(Document::clone(&film.document));
        }
        return;
    }
    let (Some(decision), Some(project)) = (&payload.decision, &payload.active_project) else {
        return;
    };
    let (kind, target) = (decision.kind, decision.target.clone());
    if !matches!(kind, DecisionKind::Stop | DecisionKind::NewLook) {
        return;
    }
    let Ok(state) = service.agent_state().read(&project.id).await else {
        return;
    };
    if kind == DecisionKind::NewLook {
        let items = new_look::waiting(&state).map(look_items);
        if let Some(document) = shown {
            show_look(payload, document, target.item_id, items.unwrap_or_default());
        }
        return;
    }
    let stop = waiting_stop(&state).filter(|stop| stop.id == target.item_id);
    if stop.is_none_or(|stop| stop.kind != StopKind::Board) {
        return;
    }
    match board_film::board_film(service, &project.id).await {
        Ok(Some(film)) => {
            // Of the agent's long ask only its own open questions are the person's to answer.
            let open = (shown.iter().flat_map(|own| &own.board)).flat_map(|board| &board.open);
            let about = std::iter::once(BOARD_WORDS.0.to_string()).chain(open.cloned());
            let about = about.collect::<Vec<_>>().join("\n");
            payload.decision = Some(board_question(target.clone(), about));
            show_film(payload, &film, target.item_id.clone());
            *shown = Some(Document::clone(&film.document));
            *asked = Some(AskedFilm {
                project: target.project_id,
                question: target.item_id,
                film,
            });
        }
        Ok(None) => {}
        // The question stays and says that nothing plays.
        Err(_) => {
            let broke = "I tried to play your draft video, but something broke.";
            payload.decision = Some(board_question(target, broke.to_string()));
        }
    }
}

fn board_question(target: DecisionTarget, about: String) -> DecisionPayload {
    let (_, asked, answers) = BOARD_WORDS;
    question(DecisionKind::Storyboard, target, asked, about, answers)
}

fn show_film(payload: &mut WorkspaceSyncPayload, film: &BoardFilm, question: String) {
    let document = &*film.document;
    if let Some(project) = &mut payload.active_project {
        let of_film = project_meta_from_document(document, project.rev);
        *project = ProjectMeta {
            id: project.id.clone(),
            title: project.title.clone(),
            updated_label: project.updated_label.clone(),
            ..of_film
        };
    }
    payload.layers = timeline_layers_from_document(document);
    payload.scenes = scenes_from_document(document);
    payload.cuts = cecil_agent::look::film_cuts(document);
    payload.storyboard = (film.shots.iter().enumerate())
        .map(|(index, shot)| StoryboardShot {
            id: shot.id.clone(),
            index: index + 1,
            title: shot.name.clone(),
            duration_secs: (shot.to - shot.from).max(0.1),
            selected: false,
        })
        .collect();
    let effect = |shot: &FilmShot| LaneBlock {
        start: shot.from,
        end: shot.to,
        text: from_capital(&shot.effect),
        layer_id: shot.id.clone(),
    };
    let effects = film.shots.iter().filter(|shot| !shot.effect.is_empty());
    let effects = effects.map(effect).collect();
    let words = |shot: &FilmShot| (shot.id.clone(), shot.words.clone(), (shot.from, shot.to));
    let words = film.shots.iter().map(words).collect();
    payload.lanes = board_lanes(document, words, effects);
    payload.board = Some(BoardView {
        moment: BoardMoment::Storyboard,
        question,
        opens_at: 0.0,
        versions: film.shots.iter().map(versions_of).collect(),
        picked: 0,
        open: None,
    });
}

fn versions_of(shot: &FilmShot) -> Vec<BoardVersion> {
    let version = |own: &board_film::FilmVersion| BoardVersion {
        letter: own.letter,
        name: match own.letter {
            'A' => "In the video now".to_string(),
            _ => own.name.clone(),
        },
    };
    shot.versions.iter().map(version).collect()
}

/// The new things of the question, each from where it starts to where it ends.
fn look_items(round: &Value) -> Vec<LaneBlock> {
    let item = |item: &Value| {
        Some(LaneBlock {
            start: item["from"].as_f64()?,
            end: item["to"].as_f64()?,
            text: from_capital(item["name"].as_str()?),
            layer_id: item["layerIds"][0].as_str().unwrap_or("look").to_string(),
        })
    };
    let items = round["items"].as_array().into_iter().flatten();
    items.filter_map(item).collect()
}

/// The video itself, with the new things in the effects lane. It opens where the first one shows.
fn show_look(
    payload: &mut WorkspaceSyncPayload,
    document: &Document,
    question: String,
    items: Vec<LaneBlock>,
) {
    let mut at = 0.0;
    let words = |shot: &cecil_schema::BoardShot| {
        let (from, id) = (at, shot.id.clone());
        at += shot.dur;
        let text = match &shot.text {
            cecil_schema::BoardText::Spec(text) => text.text.clone(),
            _ => String::new(),
        };
        (id, text, (from, at))
    };
    let shots = document.board.iter().flat_map(|board| &board.shots);
    let words = shots.map(words).collect();
    // A little after it begins, so what fades in is there to see.
    let opens_at =
        (items.first()).map_or(0.0, |new| new.start + (new.end - new.start).min(1.2) / 2.0);
    payload.lanes = board_lanes(document, words, items);
    payload.board = Some(BoardView {
        moment: BoardMoment::NewLook,
        question,
        opens_at,
        versions: Vec::new(),
        picked: 0,
        open: None,
    });
}

/// The lanes under the shots: each shot's words (id, words, span), the effects, and the song.
fn board_lanes(
    document: &Document,
    words: Vec<(String, String, (f64, f64))>,
    effects: Vec<LaneBlock>,
) -> TimelineLanes {
    let scene = document.scenes.first();
    let built = scene.map(|scene| crate::lanes::build_lanes(scene, None, &[], &[]));
    let captions = (words.into_iter())
        .filter(|(_, text, _)| !text.trim().is_empty())
        .map(|(layer_id, text, (start, end))| LaneBlock {
            start,
            end,
            text,
            layer_id,
        })
        .collect();
    TimelineLanes {
        captions,
        effects,
        music_ids: built.map(|lanes| lanes.music_ids).unwrap_or_default(),
        ..TimelineLanes::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new look is named without the answers its buttons already say, and stands in the effects
    /// lane where it shows.
    #[test]
    fn a_new_look_is_asked_about_and_answered() {
        let round = json!({
            "id": "C4", "kind": "look", "status": "waiting",
            "ask": "The video now has a light at 0:23. Keep it, leave it out, or try something else?",
            "items": [{ "layerIds": ["glow"], "name": "a light", "from": 23.4, "to": 25.6 }],
        });
        let state = AgentState {
            stops: vec![round.clone()],
            ..AgentState::default()
        };
        let asked = look_question("p1", &state).expect("a question");
        assert_eq!(
            asked.context_detail.as_deref(),
            Some("I put something new in your video: a light at 0:23.")
        );
        assert_eq!(waiting_id(&state, asked.kind).as_deref(), Some("C4"));
        let items = look_items(&round);
        assert_eq!((items[0].text.as_str(), items[0].start), ("A light", 23.4));
        let names = ["a", "b", "c", "d", "e", "f", "g"].map(String::from);
        let many = [2, 5, 7].map(|count| look_words(&names[..count]));
        assert_eq!(
            many.each_ref().map(|(about, ..)| about.as_str()),
            [
                "I put two new things in your video: a and b.",
                "I put five new things in your video: a, b, c, d and e.",
                "I put 7 new things in your video: a, b, c, d, e and 2 more.",
            ]
        );
        assert_eq!(many[0].1, "Want me to keep them?");
        assert_eq!(many[0].2, ["Keep them", "Leave them out", "Try others"]);
        let answers = [0, 1, 2].map(|index| answer_of(DecisionKind::NewLook, index, false));
        assert_eq!(
            answers.map(|answer| answer.map(|(answer, _)| answer)),
            [
                LookAnswer::Keep,
                LookAnswer::LeaveOut,
                LookAnswer::TryAnother
            ]
            .map(|answer| Some(BoardAnswer::Look(answer)))
        );
        let told = [(0, false), (1, false), (0, true), (1, true)].map(|(index, several)| {
            answer_of(DecisionKind::NewLook, index, several)
                .expect("an answer")
                .1
        });
        assert_eq!(
            told,
            [
                "Okay, it stays in your video.",
                "Okay, I took it out of your video.",
                "Okay, I kept all of that in your video.",
                "Okay, I took all of that out of your video.",
            ]
        );
    }

    /// The last answer says what the agent does now, and a question that waits says nothing.
    #[test]
    fn the_agent_does_what_the_last_answer_said() {
        let next = |board: Option<(&str, &str)>, ideas: Option<(&str, &str)>| {
            let mut state = AgentState::default();
            state.stops.extend(board.map(|(status, at)| {
                json!({ "id": "C1", "kind": "board", "status": status, "answeredAt": at })
            }));
            let round = ideas.map(|(status, at)| {
                json!([{ "id": "T1", "kind": "sketch", "status": status, "pickedAt": at }])
            });
            state
                .extra
                .extend(round.map(|tries| ("tries".to_string(), tries)));
            agent_next(&state)
        };
        let (early, late) = ("2026-12-28T10:00:00Z", "2026-12-28T11:00:00Z");
        assert_eq!(next(None, None), None);
        assert_eq!(next(None, Some(("waiting", ""))), None);
        assert_eq!(next(None, Some(("yours", early))), Some(AgentNext::Decides));
        assert_eq!(
            next(None, Some(("none", early))),
            Some(AgentNext::TriesElse)
        );
        let yours = Some(("yours", early));
        assert_eq!(next(Some(("waiting", "")), yours), None);
        assert_eq!(
            next(Some(("approved", late)), yours),
            Some(AgentNext::MakesVideo)
        );
        assert_eq!(
            next(Some(("rejected", late)), yours),
            Some(AgentNext::StartsOver)
        );
        let change = json!({ "id": "C1", "kind": "board", "status": "rejected",
            "answer": "Make the end brighter", "answeredAt": late });
        let state = AgentState {
            stops: vec![change],
            ..AgentState::default()
        };
        assert_eq!(agent_next(&state), Some(AgentNext::ChangesIt));
        assert!(!turned_down(&state));
        let again = Some(("yours", late));
        assert_eq!(
            next(Some(("rejected", early)), again),
            Some(AgentNext::Decides)
        );
    }

    #[test]
    fn a_refused_change_says_why_and_only_a_real_error_says_sorry() {
        let told = [
            AgentError::InvalidInput("a video keeps one shot".into()),
            AgentError::Internal("lock poisoned".into()),
        ]
        .map(|why| not_saved(&why));
        let sorry = "Sorry, something broke and I couldn't save your change.";
        assert_eq!(told, ["A video keeps one shot.".to_string(), sorry.into()]);
    }
}
