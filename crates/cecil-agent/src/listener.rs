//! `look {mode:"audio", ask:"<question>"}`: an agent whose model hears nothing asks one that does.
//! `look {mode:"video", ask}`: one whose model cannot watch asks the same one, with the picture too.
//!
//! cecil makes one stretch of the video's sound (and its stills, `watcher`) and gives it with the
//! question to a model of another app, for one turn. That turn gets no tool, no file and no other
//! word of the video, and is ended when it reaches for one. The person is asked once per video for
//! the sound and once for the video, because it leaves this Mac. What cecil measured stands beside
//! what the model heard: its times are rough there, and whether something is right is for the
//! person to say.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, PoisonError};
use std::time::Duration;

use cecil_schema::{Document, Scene};
use cecil_store::usage::{StartedBy, WorkKind};
use cecil_store::{AgentCodes, LISTEN, WATCH};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, watch};

use crate::AgentService;
use crate::call_work::{CallWork, Tool};
use crate::crew::{CallHints, CrewMember, Leaves};
use crate::provider_models::{BinaryKey, ModelCache, ModelListEntry, ask_models, now_secs};
use crate::providers::{
    ChatStreamEvent, Given, McpServerSpec, ProviderConfig, ProviderKind, ProviderToolsMode,
    run_provider_turn,
};
use crate::types::{AgentError, CallerContext, ToolResponse, ToolVerb};
use crate::usage_logs::AgentLog;
use crate::watcher::Shape;

/// The apps that take a sound and stills inside a message, the one that is picked first at first.
const APPS: [ProviderKind; 2] = [ProviderKind::Agy, ProviderKind::Codex];
/// `agents.listener` of the settings when nobody may listen.
pub const NOBODY: &str = "off";
/// The longest stretch for one question.
const MOST_SECONDS: f64 = 60.0;
const GONE: &str = "the model the person picked is not here now; they pick one in the agent menu";
const NO_MODEL: &str = "no app on this computer has a model that hears";
const MOST_ASK: usize = 400;
const MOST_HEARD: usize = 1_500;
const MOST_STARTS: usize = 40;
const LONGEST: Duration = Duration::from_secs(90);
/// Answers kept: the same sound and question get the same words, without a new turn.
const MOST_KEPT: usize = 32;

/// What was heard before, by the sound, the question and the model. The oldest goes first.
#[derive(Debug, Default)]
pub struct HeardBefore {
    kept: StdMutex<VecDeque<(String, String)>>,
    /// One listens at a time: a question that comes twice at once waits and gets the same words.
    turn: tokio::sync::Mutex<()>,
}

impl HeardBefore {
    fn get(&self, key: &str) -> Option<String> {
        let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let found = kept.iter().find(|(known, _)| known == key);
        found.map(|(_, heard)| heard.clone())
    }

    fn keep(&self, key: String, heard: String) {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.push_back((key, heard));
        if kept.len() > MOST_KEPT {
            kept.pop_front();
        }
    }
}

/// The model that listens.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ear {
    app: ProviderKind,
    name: String,
    model: Option<String>,
    effort: Option<String>,
    program: PathBuf,
}

/// The models that listened well when cecil was tried with them, the one it picks by itself first.
const TRIED: [&str; 2] = ["helium", "neon"];

/// Which of these models (id, name, hears) Settings offers, as id and name. The first one listens
/// while the person has not picked. Without a tried one it is every model that hears.
pub fn hearing_models<'a>(
    models: impl Iterator<Item = (&'a str, &'a str, bool)>,
) -> Vec<(String, String)> {
    let hears: Vec<(String, String)> = models
        .filter(|(id, _, hears)| *hears && !id.contains("orchestrator"))
        .map(|(id, name, _)| (id.to_string(), name.to_string()))
        .collect();
    let tried = |family: &&str| (hears.iter().find(|(id, _)| id.contains(*family))).cloned();
    let known: Vec<(String, String)> = TRIED.iter().filter_map(tried).collect();
    if known.is_empty() { hears } else { known }
}

/// A model that can watch and listen for others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watcher {
    pub app: ProviderKind,
    pub id: String,
    /// What the person knows it by.
    pub name: String,
}

/// Who can watch for the others among the models (id, name, watches) of each app, in the order
/// they are offered.
pub fn watchers<'a, I>(models: impl Fn(ProviderKind) -> I) -> Vec<Watcher>
where
    I: Iterator<Item = (&'a str, &'a str, bool)>,
{
    let of = |app: ProviderKind| {
        let mut found = hearing_models(models(app));
        if app == ProviderKind::Codex {
            // Its newest one, by the name of the app: its models have no other name people know.
            found.truncate(1);
            found
                .iter_mut()
                .for_each(|(_, name)| *name = app.label().to_string());
        }
        (found.into_iter()).map(move |(id, name)| Watcher { app, id, name })
    };
    APPS.into_iter().flat_map(of).collect()
}

/// The model that listens with this setting: the agent's own app when that can, and without a
/// choice the fast one.
fn pick(
    setting: &str,
    own: Option<ProviderKind>,
    cache: &ModelCache,
    programs: &BTreeMap<&'static str, PathBuf>,
) -> Result<Ear, &'static str> {
    let listed = |app| {
        let models = cache.models(app).iter();
        models.map(|m| (&*m.id, &*m.name, m.watches_video))
    };
    let mut all = watchers(listed);
    all.retain(|one| programs.contains_key(one.app.as_str()));
    let chosen = match all.iter().find(|one| Some(one.app) == own) {
        Some(own) => own,
        None if setting == NOBODY => return Err("the person picked Nobody in the agent menu"),
        None if setting.is_empty() => all.first().ok_or(NO_MODEL)?,
        // Never another one than the person picked: it may be another company's.
        None => all.iter().find(|one| one.id == setting).ok_or(GONE)?,
    };
    let launch = cache.launch(chosen.app, Some(&chosen.id), Some("medium"));
    let program = programs.get(chosen.app.as_str()).ok_or(NO_MODEL)?.clone();
    Ok(Ear {
        app: chosen.app,
        name: chosen.name.clone(),
        model: launch.model,
        effort: launch.effort,
        program,
    })
}

/// Adds the app's list of models, which cecil has not kept yet.
async fn ask_for_models(
    app: ProviderKind,
    program: &Path,
    env: &BTreeMap<String, String>,
    mut cache: ModelCache,
) -> ModelCache {
    let folder = crate::import_jobs::download_folder("models");
    let list = ask_models(app, program, &folder, &alone(env, &folder)).await;
    let _ = std::fs::remove_dir_all(&folder);
    if let (Ok(list), Some(key)) = (list, BinaryKey::of(program)) {
        let entry = ModelListEntry {
            key,
            fetched_at: now_secs(),
            models: list.models,
            default_efforts: list.default_efforts,
            version: 0,
        };
        cache.entries.insert(app.as_str().to_string(), entry);
    }
    cache
}

/// A sound as a WAV file: one channel, 16 bit, at half the rate when that still holds all that a
/// voice and most sounds have.
fn wav(samples: &[f32], rate: f64) -> Vec<u8> {
    let half: Vec<f32>;
    let (samples, rate) = match rate >= 44_000.0 {
        true => {
            let pairs = samples.as_chunks::<2>().0.iter();
            half = pairs.map(|[a, b]| (a + b) * 0.5).collect();
            (half.as_slice(), rate / 2.0)
        }
        false => (samples, rate),
    };
    let (rate, long) = (rate.round() as u32, samples.len() as u32 * 2);
    let mut file = Vec::with_capacity(44 + long as usize);
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&(36 + long).to_le_bytes());
    file.extend_from_slice(b"WAVEfmt ");
    file.extend_from_slice(&16u32.to_le_bytes());
    file.extend_from_slice(&1u16.to_le_bytes());
    file.extend_from_slice(&1u16.to_le_bytes());
    file.extend_from_slice(&rate.to_le_bytes());
    file.extend_from_slice(&(rate * 2).to_le_bytes());
    file.extend_from_slice(&2u16.to_le_bytes());
    file.extend_from_slice(&16u16.to_le_bytes());
    file.extend_from_slice(b"data");
    file.extend_from_slice(&long.to_le_bytes());
    for sample in samples {
        let level = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16;
        file.extend_from_slice(&level.to_le_bytes());
    }
    file
}

/// When the sharpest sounds start, in seconds of the video.
fn starts(samples: &[f32], rate: f64, from: f64) -> Vec<f64> {
    let mut found = crate::sound_code::sharp_starts(samples, rate.round() as usize);
    found.sort_by(|a, b| b.1.total_cmp(&a.1));
    found.truncate(MOST_STARTS);
    found.sort_by_key(|(tick, _)| *tick);
    let seconds = found.iter().map(|(tick, _)| from + *tick as f64 / 100.0);
    seconds.collect()
}

fn question(ask: &str, seconds: f64) -> String {
    format!(
        "You are the ears of someone who cannot hear. Listen to the attached sound ({seconds:.1} s) \
         and answer their question about it.\n\nTheir question: {ask}\n\nUse no tool, and do not \
         look for files. Your first line, alone: the answer in at most 8 everyday words. Then the \
         details. Say only what you really hear, in short lines, each with its seconds from \
         the start of the sound. Give spoken words as they are said. Write \"unsure\" where you are \
         not sure, and \"nothing\" when what they ask about is not there. Do not judge whether the \
         sound is good."
    )
}

/// Antigravity starts the MCP servers the person gave it, cecil too: that one gets this empty
/// folder and never sees a video.
fn alone(env: &BTreeMap<String, String>, folder: &Path) -> BTreeMap<String, String> {
    let empty = folder.join("cecil").to_string_lossy().into_owned();
    let mut env = env.clone();
    env.insert("CECIL_DATA_DIR".to_string(), empty);
    env
}

/// One turn of `ear` with what it hears and watches, and the question.
async fn listen(
    ear: &Ear,
    env: &BTreeMap<String, String>,
    given: Given,
    asked: &str,
    mut tell: impl FnMut(&ChatStreamEvent),
) -> Result<String, String> {
    let folder = crate::import_jobs::download_folder("listen");
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let config = ProviderConfig {
        kind: ear.app,
        program: ear.program.clone(),
        cwd: folder.clone(),
        folder: folder.clone(),
        mcp: McpServerSpec::default(),
        session: None,
        model: ear.model.clone(),
        effort: ear.effort.clone(),
        tools: ProviderToolsMode::Nothing,
        stream: true,
        watches_video: false,
        side_chat: false,
        helpers: 0,
        given: Some(Arc::new(given)),
        env_overrides: alone(env, &folder),
    };
    let (stop, stopped) = watch::channel(false);
    let mut reached_out = false;
    let mut none = mpsc::unbounded_channel().1;
    let on_event = |event: ChatStreamEvent| {
        tell(&event);
        if matches!(event, ChatStreamEvent::Tool { .. }) {
            reached_out = true;
            let _ = stop.send(true);
        }
    };
    let turn = run_provider_turn(&config, asked, on_event, stopped, &mut none);
    let turn = tokio::time::timeout(LONGEST, turn).await;
    let _ = std::fs::remove_dir_all(&folder);
    let turn = match turn {
        Ok(turn) => turn.map_err(|e| e.to_string())?,
        Err(_) => return Err(format!("it said nothing for {} s", LONGEST.as_secs())),
    };
    if reached_out {
        return Err("it wanted to use a tool, so cecil ended it".to_string());
    }
    let heard: String = turn.text.trim().chars().take(MOST_HEARD).collect();
    match (turn.ok, heard.is_empty()) {
        (true, false) => Ok(heard),
        _ => Err(turn.error.unwrap_or_else(|| "it said nothing".to_string())),
    }
}

/// What the call asks to be heard; `None` when it only wants the picture of the sound.
fn asked(input: &Value) -> Result<Option<&str>, AgentError> {
    let ask = input["ask"].as_str().map(str::trim);
    match ask.filter(|ask| !ask.is_empty()) {
        Some(ask) if ask.chars().count() > MOST_ASK => Err(AgentError::InvalidInput(format!(
            "ask is one question of {MOST_ASK} characters or fewer."
        ))),
        ask => Ok(ask),
    }
}

/// One call for the sound of the video, or for the whole of it, with all it needs.
pub(crate) struct AskCall<'a> {
    /// The picture is asked about too.
    pub watches: bool,
    pub svc: &'a AgentService,
    pub caller: &'a CallerContext,
    pub project: &'a str,
    pub rev: u64,
    pub doc: &'a Document,
    pub scene: &'a Scene,
    pub codes: &'a AgentCodes,
    pub input: &'a Value,
}

/// The ear for a call, once the person allowed it.
enum Ready {
    Ear(Box<ReadyEar>),
    Nobody(&'static str),
    /// The person has to answer first, or said no.
    Waits(Box<ToolResponse>),
}

struct ReadyEar {
    ear: Ear,
    env: BTreeMap<String, String>,
}

/// The question of a call for the whole video. Without one the agent gets the file itself.
pub(crate) fn asks_a_watcher(input: &Value) -> bool {
    matches!(asked(input), Ok(Some(_)) | Err(_))
}

/// The model's short answer, which is its first line, for the bubble of the agent that asked.
pub(crate) fn in_short(answer: &Value) -> Option<String> {
    let mut lines = answer["heard"]["text"].as_str()?.lines().map(str::trim);
    lines.find(|line| !line.is_empty()).map(str::to_string)
}

impl AskCall<'_> {
    /// What a model that watches says about the video.
    pub(crate) async fn watch(&self) -> Result<ToolResponse, AgentError> {
        let ask = asked(self.input)?.unwrap_or_default();
        let ready = match self.ready().await? {
            Ready::Waits(answer) => return Ok(*answer),
            ready => ready,
        };
        let data = json!({ "mode": "video", "project": self.project, "rev": self.rev, "scene": self.scene.id });
        let mut answer = ToolResponse::ok(data, String::new());
        self.add_heard(ask, ready, &mut answer).await?;
        answer.text = answer.text.trim_start().to_string();
        Ok(answer)
    }

    /// The picture and the numbers of the sound and, with `ask`, what a model that hears says.
    pub(crate) async fn look(&self) -> Result<ToolResponse, AgentError> {
        let ask = asked(self.input)?;
        let ready = match ask {
            Some(_) => Some(self.ready().await?),
            None => None,
        };
        if let Some(Ready::Waits(answer)) = ready {
            return Ok(*answer);
        }
        let mut answer = crate::sound_sheet::look_audio(
            self.svc,
            self.project,
            self.rev,
            self.doc,
            self.scene,
            self.codes,
            self.input,
        )
        .await?;
        if let (Some(ask), Some(ready)) = (ask, ready) {
            self.add_heard(ask, ready, &mut answer).await?;
        }
        Ok(answer)
    }

    fn span(&self) -> Result<(f64, f64), AgentError> {
        let whole = (0.0, self.scene.duration.max(0.1));
        let span = crate::review::stretch(self.input, self.scene)?.unwrap_or(whole);
        if span.1 - span.0 > MOST_SECONDS {
            return Err(AgentError::InvalidInput(format!(
                "one question is about {MOST_SECONDS} s or less: give from and to."
            )));
        }
        Ok(span)
    }

    /// Finds who listens and asks the person, before anything is made or sent.
    async fn ready(&self) -> Result<Ready, AgentError> {
        self.span()?;
        let svc = self.svc;
        if svc.config().no_outside || cecil_platform::is_outside_blocked() {
            return Ok(Ready::Nobody("this cecil reaches nothing outside"));
        }
        let env = svc.ready_probe().effective_env().await;
        let setting = svc.dashboard_state().settings().agents.listener;
        let programs: BTreeMap<&'static str, PathBuf> = (APPS.into_iter())
            .filter_map(|app| Some((app.as_str(), crate::ready::find_provider(app, &env)?)))
            .collect();
        let env: BTreeMap<String, String> = (["PATH", "HOME"].into_iter())
            .filter_map(|key| Some((key.to_string(), env.get(key)?.clone())))
            .collect();
        let kept = ModelCache::path_in(&svc.config().data_dir);
        let mut cache = ModelCache::load(&kept);
        for app in APPS {
            if let Some(program) = programs.get(app.as_str())
                && cache.models(app).is_empty()
            {
                cache = ask_for_models(app, program, &env, cache).await;
                // Kept, so the agent menu can offer them. Without it they are asked for again.
                let _ = cache.save(&kept);
            }
        }
        let own = (self.caller.client.as_deref()).and_then(ProviderKind::parse);
        let ear = match pick(&setting, own, &cache, &programs) {
            Ok(ear) => ear,
            Err(why) => return Ok(Ready::Nobody(why)),
        };
        let to_app = vec![ear.app.as_str().to_string()];
        let known = svc.dashboard_state();
        // A yes to the whole video is one to its sound. A yes to the sound is none to the picture.
        if !self.watches && known.person_allowed(self.project, WATCH, &to_app) {
            return Ok(Ready::Ear(Box::new(ReadyEar { ear, env })));
        }
        let (kind, what, can) = match self.watches {
            true => (WATCH, "picture and sound", "watch"),
            false => (LISTEN, "sound", "hear"),
        };
        let (name, app) = (&ear.name, ear.app.label());
        let whose = match name == app {
            true => name.clone(),
            false => format!("{name}, in {app}"),
        };
        let what = format!("sending {what} of this video to a model that can {can} it ({whose})");
        let mut question = crate::approvals::ask(kind, &what, Some(to_app));
        question.spec = Some(json!({
            "deaf": own == Some(ProviderKind::ClaudeCode),
            "to": ear.name,
            "own": own == Some(ear.app),
        }));
        let after = match self.watches {
            true => {
                "Nothing was sent yet. look {mode:\"review\"} shows you stills of the same video."
            }
            false => {
                "Nothing was sent yet. look {mode:\"audio\"} without ask shows what cecil measures by itself."
            }
        };
        let project = Some(self.project);
        let (caller, input) = (self.caller, self.input);
        let waits = crate::record_ask::person_allows(
            svc,
            caller,
            question,
            project,
            (ToolVerb::Look, input),
            after,
        );
        Ok(match waits.await? {
            Some(waits) => Ready::Waits(Box::new(waits)),
            None => Ready::Ear(Box::new(ReadyEar { ear, env })),
        })
    }

    /// Adds what the ear hears to `answer`, the picture of the same sound.
    async fn add_heard(
        &self,
        ask: &str,
        ready: Ready,
        answer: &mut ToolResponse,
    ) -> Result<(), AgentError> {
        let said = match ready {
            Ready::Ear(ready) => self.hear(ask, &ready).await?,
            Ready::Nobody(why) => Err(why.to_string()),
            Ready::Waits(_) => return Ok(()),
        };
        match said {
            Ok((name, heard)) => {
                let (from, to) = self.span()?;
                let says = match self.watches {
                    true => format!(
                        "\n{name} watched {from:.1}-{to:.1} s and says (its times are the video's):\n{heard}\nIt names what happens; whether the video is good is for the person to say."
                    ),
                    false => format!(
                        "\n{name} listened to {from:.1}-{to:.1} s (its seconds count from {from:.1}) and says:\n{heard}\nIts times can be off by a second: take them from the sharp starts above. It names sounds; whether one is right is for the person's ear."
                    ),
                };
                answer.text.push_str(&says);
                answer.data["heard"] = json!({ "by": name, "text": heard });
                // Of a call the person allowed, the agent is told the first line.
                if self.caller.approved.is_some() {
                    let heard = heard.split_whitespace().collect::<Vec<_>>().join(" ");
                    let did = if self.watches { "saw" } else { "heard" };
                    let first =
                        format!("{name} {did} (the same call again has all of it): {heard}\n");
                    answer.text.insert_str(0, &first);
                }
            }
            Err(why) => {
                let note = match self.watches {
                    true => format!(
                        "\nNobody watched: {why}. look {{mode:\"review\"}} shows you stills, and {{mode:\"audio\"}} what cecil measured of the sound."
                    ),
                    false => {
                        format!("\nNobody listened: {why}. Above is what cecil measured.")
                    }
                };
                answer.text.push_str(&note);
                answer.data["heard"] = Value::Null;
            }
        }
        Ok(())
    }

    async fn hear(
        &self,
        ask: &str,
        ready: &ReadyEar,
    ) -> Result<Result<(String, String), String>, AgentError> {
        let (svc, span, ear) = (self.svc, self.span()?, &ready.ear);
        let layer = crate::sound_sheet::asked_layer(self.doc, self.codes, self.input)?;
        let (samples, rate) =
            crate::sound_sheet::stretch_sound(svc, self.scene, layer, span).await?;
        let silent = samples.iter().all(|level| level.abs() < 0.0005);
        if silent && !self.watches {
            return Ok(Err("nothing sounds here".to_string()));
        }
        let sound = (!silent).then(|| wav(&samples, rate));
        let starts = (!silent && self.watches).then(|| starts(&samples, rate, span.0));
        // The app shows who watches while its stills are drawn.
        let shown = self.show(ask, ear, span.0);
        let shape = match ear.app {
            ProviderKind::Codex => Shape::Sheets,
            _ => Shape::Film,
        };
        let stills = match self.watches {
            true => match crate::watcher::stills(svc, self.doc, self.scene, span, shape).await {
                Ok(stills) => Some(stills),
                Err(error) => {
                    svc.crew().helper_left(svc, &shown.0, Leaves::AtOnce);
                    return Err(error);
                }
            },
            false => None,
        };
        let asked = match &stills {
            Some(made) => {
                crate::watcher::question(ask, span, made.a_second, starts.as_deref(), shape)
            }
            None => question(ask, span.1 - span.0),
        };
        let mut key = Sha256::new();
        key.update(sound.as_deref().unwrap_or_default());
        key.update(stills.as_ref().map_or("", |made| &made.key));
        key.update(format!("{:?} {:?} {asked}", ear.model, ear.effort));
        let key = format!("{:x}", key.finalize());
        let _turn = svc.heard_before().turn.lock().await;
        if let Some(heard) = svc.heard_before().get(&key) {
            svc.crew().helper_left(svc, &shown.0, Leaves::Done);
            return Ok(Ok((ear.name.clone(), heard)));
        }
        // Its tokens count for this video.
        let tell = |event: &ChatStreamEvent| {
            svc.usage().from_run(ear.app, Some(self.project), event);
            if let ChatStreamEvent::Session { id } = event {
                let log = AgentLog {
                    app: ear.app.usage_app(),
                    by: StartedBy::Cecil,
                    session: Some(id.clone()),
                };
                let work = Some(WorkKind::Checking);
                svc.usage().called(&log, None, Some(self.project), work);
            }
        };
        let (picture, sheets) = stills.map_or((None, Vec::new()), |made| (made.film, made.sheets));
        let given = Given {
            picture,
            sheets,
            sound,
        };
        let heard = listen(ear, &ready.env, given, &asked, tell).await;
        let (id, member) = shown;
        if let Ok(heard) = &heard {
            let first = heard.lines().next().unwrap_or_default().trim();
            svc.crew().helper_says(&member, first);
            let said = json!({ "heard": first });
            let project = Some(self.project);
            (svc.crew()).record_call(&member, project, self.job(), None, true, Some(&said));
        }
        let how = match heard {
            Ok(_) => Leaves::Done,
            Err(_) => Leaves::AtOnce,
        };
        svc.crew().helper_left(svc, &id, how);
        Ok(heard.map(|heard| {
            svc.heard_before().keep(key, heard.clone());
            (ear.name.clone(), heard)
        }))
    }

    /// What the app calls this work.
    fn job(&self) -> &'static str {
        if self.watches { "watch" } else { "listen" }
    }

    /// The app shows who listens, at the seconds it listens to. Gives its id and who it is.
    fn show(&self, ask: &str, ear: &Ear, from: f64) -> (String, CrewMember) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = format!("ear-{}", NEXT.fetch_add(1, Ordering::Relaxed));
        let leader = self.caller.session_id.as_deref().unwrap_or_default();
        let session = format!("{leader}/{id}");
        let (svc, project) = (self.svc, Some(self.project));
        let member = svc.crew().register_or_touch(
            Some(&session),
            None,
            Some(&ear.name),
            Some(ear.app.as_str()),
            project,
        );
        let work = CallWork {
            tool: match self.watches {
                true => Tool::Magnifier,
                false => Tool::Headphones,
            },
            layers: (self.input["layer"].as_str().into_iter())
                .map(str::to_string)
                .collect(),
            scene: Some(self.scene.id.clone()),
            time: Some(from),
        };
        let hints = CallHints {
            scene: Some(&self.scene.id),
            layer: None,
            time: Some(from),
            why: Some(ask),
            next: None,
            job: Some(ask),
            work: Some(&work),
        };
        svc.crew()
            .presence_start(svc, &member, project, self.job(), hints);
        (id, member)
    }
}

#[cfg(test)]
#[path = "listener_tests.rs"]
mod tests;
