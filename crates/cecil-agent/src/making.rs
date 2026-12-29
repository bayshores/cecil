//! What the agent is making for a video right now, try by try, for the person who watches.
//!
//! Nothing is recorded twice: the list is read from what is there already.
//! - Pictures the agent drew (`draw_picture`): their record says of what, which try, which step.
//! - Drawings under way in this cecil.
//! - One folder the agent named (`notes {action:"making", text, fields:{folder, plays?}}`), for work
//!   it does with tools of its own. Only picture files that lie directly in it are read.
//!
//! Drawings that are steps of one movement are one [`Work`] that plays.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cecil_store::{AgentState, MediaLibrary, MediaRecord};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::AgentService;
use crate::draw_picture::DRAWN;
use crate::tool_target::{looks_secret, protected_places};
use crate::types::{AgentError, ToolResponse};

/// Works listed, newest first.
const MOST_WORKS: usize = 6;
/// Pictures of one work, newest kept.
const MOST_TRIES: usize = 60;
/// Files looked at in a named folder.
const MOST_FILES: usize = 2_000;
const MOST_BYTES: u64 = 25 * 1024 * 1024;
/// Drawings a second of a movement when nothing else is said.
const PLAYS: f64 = 8.0;
/// Where the named folder is kept in the project's agent state.
const KEPT: &str = "making";

/// One picture of a work.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Try {
    /// Its number: which try, or which step of a movement.
    pub number: u64,
    pub picture: PathBuf,
    /// Its address in the media library; none for a file in the agent's own folder.
    pub src: Option<String>,
    /// Its name in the library, or the file's name.
    pub name: String,
    /// What was to change from the picture before it, in the agent's words. None for a new one.
    #[serde(default)]
    pub change: Option<String>,
    /// When it was made, in milliseconds.
    pub at: u64,
}

/// A picture that is being drawn at this moment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Coming {
    /// Which step of a movement it is.
    pub step: Option<u64>,
    pub change: Option<String>,
    /// When it began, in milliseconds.
    pub since: u64,
}

/// One thing the agent makes, with every try of it, oldest first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Work {
    pub name: String,
    pub tries: Vec<Try>,
    /// Drawings a second, when the pictures are the steps of one movement.
    pub plays: Option<f64>,
    /// Pictures being drawn at this moment, the oldest first.
    pub under_way: Vec<Coming>,
    /// When something last happened to it, in milliseconds.
    pub at: u64,
}

struct Running {
    id: u64,
    project: String,
    name: String,
    coming: Coming,
}

static RUNNING: LazyLock<Mutex<(u64, Vec<Running>)>> = LazyLock::new(Default::default);

/// A drawing under way, listed until this is dropped.
pub(crate) struct UnderWay {
    svc: AgentService,
    project: String,
    id: u64,
}

fn now_ms() -> u64 {
    u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0)
}

/// Enough of an agent's order to a picture to tell the tries apart.
fn first_sentence(words: &str) -> String {
    let end = words.find(['.', '\n']).unwrap_or(words.len());
    words[..end].trim().chars().take(80).collect()
}

/// Lists a drawing of `name` until the answer is dropped, and tells the app at both ends.
pub(crate) fn under_way(
    svc: &AgentService,
    project: &str,
    name: &str,
    step: Option<u64>,
    change: Option<&str>,
) -> UnderWay {
    let id = {
        let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        running.0 += 1;
        let id = running.0;
        running.1.push(Running {
            id,
            project: project.to_string(),
            name: name.to_string(),
            coming: Coming {
                step,
                change: change.map(first_sentence),
                since: now_ms(),
            },
        });
        id
    };
    svc.emit_event(json!({ "type": "making", "projectId": project }));
    UnderWay {
        svc: svc.clone(),
        project: project.to_string(),
        id,
    }
}

impl Drop for UnderWay {
    fn drop(&mut self) {
        let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        running.1.retain(|one| one.id != self.id);
        drop(running);
        (self.svc).emit_event(json!({ "type": "making", "projectId": self.project }));
    }
}

/// How long after the last picture a folder is still looked at.
const WATCHED_FOR: Duration = Duration::from_secs(30 * 60);

/// The folder an agent draws into with its own tools. Nobody tells cecil about a picture there, and
/// an agent that draws for minutes calls no tool meanwhile, so the app looks at it.
#[derive(Clone, Debug)]
pub struct WatchedFolder {
    folder: PathBuf,
    changed: Option<SystemTime>,
    until: SystemTime,
}

impl WatchedFolder {
    /// The one the agent named, while it is in use.
    pub fn of(state: &AgentState) -> Option<Self> {
        let folder = folder_of(state)?;
        let named = state.extra.get(KEPT)?["at"].as_u64().unwrap_or(0);
        let named = UNIX_EPOCH + Duration::from_millis(named);
        let changed = changed_at(&folder);
        let until = changed.map_or(named, |changed| changed.max(named)) + WATCHED_FOR;
        (SystemTime::now() < until).then_some(Self {
            folder,
            changed,
            until,
        })
    }

    pub fn changed(&self) -> bool {
        changed_at(&self.folder) != self.changed
    }

    pub fn rests(&self) -> bool {
        SystemTime::now() >= self.until
    }
}

fn changed_at(folder: &Path) -> Option<SystemTime> {
    folder.metadata().and_then(|meta| meta.modified()).ok()
}

/// The folder the agent named, if it did.
fn folder_of(state: &AgentState) -> Option<PathBuf> {
    let kept = state.extra.get(KEPT)?;
    kept["folder"].as_str().map(PathBuf::from)
}

/// What the agent makes for `project`, the newest first. `records` are the ones of `library`.
pub fn works(
    library: &MediaLibrary,
    records: &[MediaRecord],
    state: &AgentState,
    project: &str,
) -> Vec<Work> {
    let mut works = drawn_works(library, records, project);
    add_running(&mut works, project);
    works.extend(folder_work(state));
    works.sort_by_key(|work| std::cmp::Reverse(work.at));
    works.truncate(MOST_WORKS);
    works
}

fn drawn_works(library: &MediaLibrary, records: &[MediaRecord], project: &str) -> Vec<Work> {
    // By name, without regard to capitals: a movement holds the newest try of each step.
    let mut works: BTreeMap<(String, bool), Work> = BTreeMap::new();
    for record in records {
        if record.project_id.as_deref() != Some(project) {
            continue;
        }
        let Some(drawn) = record.extra.get(DRAWN) else {
            continue;
        };
        let (Some(of), Some(number)) = (drawn["of"].as_str(), drawn["try"].as_u64()) else {
            continue;
        };
        let step = drawn["step"].as_u64();
        let picture = library.media_path(&record.id);
        let at = file_time(&picture);
        let made = Try {
            number: step.unwrap_or(number),
            picture,
            src: record.src.clone(),
            // As `draw` calls it, so the same words find it again.
            name: (record.name.as_deref())
                .map(|name| name.trim_end_matches(".png").to_string())
                .unwrap_or_default(),
            change: (drawn["words"].as_str())
                .filter(|_| drawn["from"].is_string())
                .map(first_sentence),
            at,
        };
        let work = works
            .entry((of.to_lowercase(), step.is_some()))
            .or_insert_with(|| Work {
                name: of.to_string(),
                tries: Vec::new(),
                plays: step.map(|_| PLAYS),
                under_way: Vec::new(),
                at: 0,
            });
        work.at = work.at.max(at);
        match work.tries.iter_mut().find(|t| t.number == made.number) {
            Some(before) if before.at <= made.at => *before = made,
            Some(_) => {}
            None => work.tries.push(made),
        }
    }
    let mut works: Vec<Work> = works.into_values().collect();
    for work in &mut works {
        work.tries.sort_by_key(|t| t.number);
        let over = work.tries.len().saturating_sub(MOST_TRIES);
        work.tries.drain(..over);
    }
    works
}

fn add_running(works: &mut Vec<Work>, project: &str) {
    let running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
    for one in running.1.iter().filter(|one| one.project == project) {
        let known = works.iter_mut().find(|work| {
            work.plays.is_some() == one.coming.step.is_some()
                && work.name.eq_ignore_ascii_case(&one.name)
        });
        match known {
            Some(work) => {
                work.under_way.push(one.coming.clone());
                work.at = work.at.max(one.coming.since);
            }
            None => works.push(Work {
                name: one.name.clone(),
                tries: Vec::new(),
                plays: one.coming.step.map(|_| PLAYS),
                under_way: vec![one.coming.clone()],
                at: one.coming.since,
            }),
        }
    }
}

fn file_time(file: &Path) -> u64 {
    let changed = file.metadata().and_then(|meta| meta.modified()).ok();
    let since = changed.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    since.map_or(0, |since| since.as_millis() as u64)
}

fn is_picture(file: &Path) -> bool {
    let ending = file.extension().map(|e| e.to_string_lossy().to_lowercase());
    matches!(ending.as_deref(), Some("png" | "jpg" | "jpeg" | "webp"))
}

/// Why cecil does not look into this folder.
fn refused(folder: &Path) -> Option<&'static str> {
    if !folder.is_absolute() {
        return Some("folder is a whole path, such as /Users/me/film/drawings.");
    }
    if !protected_places(&folder.to_string_lossy()).is_empty() || looks_secret(folder) {
        return Some("cecil does not look into that folder. Draw into one inside your project.");
    }
    // Too wide to be a folder of drawings: the disk, /Users, or somebody's home.
    if folder.components().count() < 4 {
        return Some("name the folder that holds only the drawings.");
    }
    (!folder.is_dir()).then_some("there is no such folder yet. Make it first.")
}

fn folder_work(state: &AgentState) -> Option<Work> {
    let kept = state.extra.get(KEPT)?;
    let folder = folder_of(state)?;
    if refused(&folder).is_some() {
        return None;
    }
    let files = std::fs::read_dir(&folder).ok()?.flatten().take(MOST_FILES);
    let mut found: Vec<(PathBuf, u64)> = files
        .filter_map(|file| {
            let path = file.path();
            // `DirEntry::metadata` does not follow a link, so a link out of the folder is no file.
            let meta = file.metadata().ok()?;
            let fits = meta.is_file() && meta.len() > 0 && meta.len() <= MOST_BYTES;
            let hidden = file.file_name().to_string_lossy().starts_with('.');
            (fits && !hidden && is_picture(&path) && !looks_secret(&path))
                .then(|| (path.clone(), file_time(&path)))
        })
        .collect();
    let plays = kept["plays"].as_f64();
    // A movement runs in the order of its file names, tries in the order they were made.
    match plays {
        Some(_) => found.sort_by_key(|(path, _)| name_order(path)),
        None => found.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0))),
    }
    let at = found.iter().map(|(_, at)| *at).max()?;
    let first = found.len().saturating_sub(MOST_TRIES);
    let tries = (found.into_iter().enumerate().skip(first))
        .map(|(index, (picture, at))| Try {
            number: index as u64 + 1,
            name: (picture.file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            src: None,
            change: None,
            picture,
            at,
        })
        .collect();
    Some(Work {
        name: kept["name"].as_str().unwrap_or_default().to_string(),
        tries,
        plays,
        under_way: Vec::new(),
        at,
    })
}

/// `f2` before `f10`: the last number of the name, then the name.
fn name_order(path: &Path) -> (u64, String) {
    let name = (path.file_stem()).map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let digits = |c: char| c.is_ascii_digit();
    let end = name.rfind(digits).map_or(0, |at| at + 1);
    let start = name[..end].rfind(|c| !digits(c)).map_or(0, |at| {
        at + name[at..].chars().next().map_or(1, char::len_utf8)
    });
    (name[start..end].parse().unwrap_or(0), name)
}

/// `notes {action:"making", text:"<what it is>", fields:{folder, plays?}}`; without a folder cecil
/// stops looking into the one named before.
pub(crate) async fn notes_making(
    svc: &AgentService,
    project: &str,
    input: &Value,
) -> Result<ToolResponse, AgentError> {
    let bad = |text: &str| AgentError::InvalidInput(text.to_string());
    let fields = &input["fields"];
    let text = |value: &Value| {
        let text = value.as_str().map(str::trim).unwrap_or_default();
        text.chars().take(60).collect::<String>()
    };
    let folder = fields["folder"].as_str().map(str::trim);
    let Some(folder) = folder.filter(|folder| !folder.is_empty()) else {
        let update = |state: &mut AgentState| state.extra.remove(KEPT).is_some();
        let was = svc.agent_state().update(project, update).await?;
        svc.emit_event(json!({ "type": "making", "projectId": project }));
        return match was {
            true => Ok(ToolResponse::ok(
                json!({}),
                "cecil no longer looks into that folder.",
            )),
            false => Err(bad(
                "making needs fields.folder: notes {action:\"making\", text:\"<what it is>\", fields:{folder:\"<whole path>\", plays?:<drawings a second, for a movement>}}",
            )),
        };
    };
    let name = text(&input["text"]);
    if name.is_empty() {
        return Err(bad(
            "making needs text: what you make, in a few words (\"the rider\").",
        ));
    }
    let folder = PathBuf::from(folder);
    if let Some(why) = refused(&folder) {
        return Err(bad(why));
    }
    let plays = match &fields["plays"] {
        Value::Null => None,
        given => Some(
            (given.as_f64())
                .filter(|plays| (1.0..=60.0).contains(plays))
                .ok_or_else(|| bad("plays is drawings a second, 1 to 60."))?,
        ),
    };
    let kept = json!({ "name": name, "folder": folder, "plays": plays, "at": now_ms() });
    let work = {
        let keep = |state: &mut AgentState| {
            state.extra.insert(KEPT.to_string(), kept);
            folder_work(state)
        };
        svc.agent_state().update(project, keep).await?
    };
    svc.emit_event(json!({ "type": "making", "projectId": project }));
    let pictures = work.map_or(0, |work| work.tries.len());
    Ok(ToolResponse::ok(
        json!({ "folder": folder, "pictures": pictures }),
        format!(
            "The person sees every picture that lands in {} ({pictures} now). Write each one under a new name, whole: make it elsewhere and move it in.",
            folder.display()
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{TempWorkspace, create_sample_project};
    use crate::{CallerContext, ToolVerb};

    fn picture(file: &Path) {
        image::RgbImage::from_pixel(8, 8, image::Rgb([9, 9, 9]))
            .save(file)
            .expect("picture");
    }

    #[tokio::test]
    async fn pictures_that_land_in_the_named_folder_are_listed_in_order() {
        let space = TempWorkspace::new("making");
        let svc = space.service();
        let project = create_sample_project(&svc, "Night ride").await;
        let folder = space.dir.join("drawings");
        std::fs::create_dir_all(&folder).unwrap();
        let name = |fields: Value| {
            let input = json!({ "action": "making", "project": project, "text": "the lean",
                "fields": fields });
            svc.call(ToolVerb::Notes, input, CallerContext::for_channel("mcp"))
        };
        name(json!({ "folder": folder, "plays": 12 }))
            .await
            .expect("named");
        // The agent is silent while it draws: cecil sees by itself that something landed.
        let state = svc.agent_state().read(&project).await.unwrap();
        let watched = WatchedFolder::of(&state).expect("a folder in use");
        assert!(!watched.changed() && !watched.rests());
        for file in ["lean 10.png", "lean 2.png", "my-token.png", ".half.png"] {
            picture(&folder.join(file));
        }
        assert!(watched.changed());
        std::fs::write(folder.join("notes.txt"), "no picture").unwrap();
        let outside = space.dir.join("outside.png");
        picture(&outside);
        std::os::unix::fs::symlink(&outside, folder.join("lean 3.png")).unwrap();

        let state = svc.agent_state().read(&project).await.unwrap();
        let works = works(svc.media(), &[], &state, &project);
        let names: Vec<&str> = works[0].tries.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["lean 2.png", "lean 10.png"]);
        assert_eq!(
            (works[0].name.as_str(), works[0].plays),
            ("the lean", Some(12.0))
        );

        let home = name(json!({ "folder": "/Users/somebody" })).await;
        assert!(
            home.is_err() || !home.unwrap().ok,
            "a home folder is too wide"
        );
    }
}
