//! `project {action:"draw", name, options:{words, from?, like?}}`: a picture drawn from words, in
//! the project's own shape, by the Codex app the person is signed in to.
//!
//! Each call with the same name is the next try of the same thing ("rider try 1", "rider try 2"),
//! kept in the media library with its words. `from` changes one earlier try and keeps the rest of
//! it; `like` holds up to [`MOST_LIKE`] pictures to go by. `step` makes it one drawing of a movement,
//! which plays for the person as soon as it has two (making.rs).
//!
//! The person is asked once per video, because the words and the pictures leave this Mac. Codex runs
//! without a shell, without the person's Codex settings and plugins, in an empty folder of its own.
//! cecil never reads its sign-in: it only takes the finished picture out of the folder Codex saves
//! it in.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{LazyLock, Mutex as StdMutex, PoisonError};
use std::time::{Duration, Instant};

use cecil_schema::Document;
use cecil_store::usage::{UsageApp, WorkKind};
use cecil_store::{DRAW_PICTURE, MediaRecord, document_media_ids, parse_media_source};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{Mutex, Semaphore, watch};

use crate::AgentService;
use crate::call_target::need_project_tool_project;
use crate::import_jobs::{LongJob, download_folder, once, tell};
use crate::providers::{ProviderKind, failure_words, sanitized_agent_env};
use crate::types::{AgentError, CallerContext, ToolResponse};
use crate::usage_logs::CodexUsage;

/// The record field of a drawn picture: `{of, try, step?, words, from?, like?, seconds}`.
pub(crate) const DRAWN: &str = "drawn";

const MOST_LIKE: usize = 4;
const MOST_WORDS: usize = 6_000;
const MOST_NAME: usize = 60;
/// Steps of one movement.
const MOST_STEPS: u64 = 60;
/// Drawings made at once: each is a program of its own.
static TURNS: Semaphore = Semaphore::const_new(4);
/// Held while a picture gets its number and joins the library.
static NUMBERING: Mutex<()> = Mutex::const_new(());
/// Codex says something at least this often while it works; a longer silence is a stuck run.
const SILENT: Duration = Duration::from_secs(150);
const LONGEST: Duration = Duration::from_secs(400);
/// Longest side of the copy the agent is shown.
const SHOWN_EDGE: u32 = 1024;

/// What the person's Stop ends, by project.
static STOPS: LazyLock<StdMutex<HashMap<String, watch::Sender<u64>>>> =
    LazyLock::new(StdMutex::default);

fn stops_of(project: &str) -> watch::Receiver<u64> {
    let mut stops = STOPS.lock().unwrap_or_else(PoisonError::into_inner);
    stops.retain(|of, tell| of == project || tell.receiver_count() > 0);
    stops
        .entry(project.to_string())
        .or_insert_with(|| watch::channel(0).0)
        .subscribe()
}

/// Ends the drawings under way for this project.
pub(crate) fn stop(project: &str) {
    let stops = STOPS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(tell) = stops.get(project) {
        tell.send_modify(|times| *times += 1);
    }
}

/// One drawing, as asked for.
struct Drawing {
    project: String,
    name: String,
    /// Which drawing of a movement it is.
    step: Option<u64>,
    words: String,
    width: f64,
    height: f64,
    from: Option<MediaRecord>,
    like: Vec<MediaRecord>,
}

pub(crate) async fn action(
    svc: &AgentService,
    input: &Value,
    caller: &CallerContext,
) -> Result<ToolResponse, AgentError> {
    let env = svc.ready_probe().effective_env().await;
    draw_with(svc, input, caller, env).await
}

/// [`action`] with the programs and the Codex folder that `env` names.
async fn draw_with(
    svc: &AgentService,
    input: &Value,
    caller: &CallerContext,
    env: HashMap<String, String>,
) -> Result<ToolResponse, AgentError> {
    let project = need_project_tool_project(svc, input, caller)?;
    let entry = svc.store().get_project_readonly(&project).await?;
    let entry =
        entry.ok_or_else(|| AgentError::NotFound(format!("Project \"{project}\" not found.")))?;
    let drawing = read_call(svc, input, &project, &entry.document)?;
    // Before the person is asked: without Codex there is nothing to allow.
    let Some(codex) = crate::ready::find_provider(ProviderKind::Codex, &env) else {
        return Err(AgentError::NotFound(format!(
            "cecil draws pictures with the Codex app, and it is not on this computer. The person can install it ({}) and sign in with {}. Until then, use a picture they have.",
            ProviderKind::Codex.install_url(),
            ProviderKind::Codex.sign_in_command()
        )));
    };
    let ask = crate::approvals::ask(
        DRAW_PICTURE,
        "drawing pictures for this video with Codex (the words and the pictures it goes by are sent to it)",
        Some(vec![ProviderKind::Codex.as_str().to_string()]),
    );
    let after = "Nothing was sent yet. When they allow it, cecil draws this one by itself; send any other drawing again.";
    let waits =
        crate::record_ask::person_says(svc, caller, ask, Some(&project), input, after).await?;
    if let Some(waits) = waits {
        return Ok(waits);
    }

    let mut again = vec![("action", json!("draw"))];
    for key in ["project", "id", "name", "options"] {
        if let Some(value) = input.get(key) {
            again.push((key, value.clone()));
        }
    }
    let what = json!({ "draw": project, "call": again });
    let again = crate::footage_finder::call_text("project", &again);
    let wait = match caller.approved {
        // Nobody makes the call again to read its answer: the inbox tells the agent.
        Some(_) => Duration::from_secs(3_600),
        None => crate::background::patience(crate::import_jobs::WAIT),
    };
    let data_dir = svc.config().data_dir.clone();
    let work = {
        let svc = svc.clone();
        async move { draw(&svc, drawing, &codex, &env).await }
    };
    let mut answer = once(LongJob::Drawing, &data_dir, &what, &again, wait, work).await?;
    if answer.data.get("path").is_some() {
        crate::look::attach_pictures(&mut answer, input)?;
    }
    Ok(answer)
}

fn read_call(
    svc: &AgentService,
    input: &Value,
    project: &str,
    doc: &Document,
) -> Result<Drawing, AgentError> {
    let bad = |text: String| AgentError::InvalidInput(text);
    let options = input.get("options").unwrap_or(&Value::Null);
    let text = |of: &Value, key: &str| {
        let text = of.get(key).and_then(Value::as_str).map(str::trim);
        text.filter(|t| !t.is_empty()).map(str::to_string)
    };
    let help = "draw {name:\"<what it is>\", options:{words:\"<the picture in plain words>\", from?:\"<a try to change>\", step?:<n of a movement>, like?:[\"<picture to go by>\"]}}";
    let name = text(input, "name").ok_or_else(|| bad(format!("draw needs a name. {help}")))?;
    let words =
        text(options, "words").ok_or_else(|| bad(format!("draw needs options.words. {help}")))?;
    if name.chars().count() > MOST_NAME {
        return Err(bad(format!(
            "name is at most {MOST_NAME} characters: say what it is."
        )));
    }
    if words.chars().count() > MOST_WORDS {
        return Err(bad(format!("words is at most {MOST_WORDS} characters.")));
    }
    let like: Vec<&str> = match options.get("like") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::String(one)) => vec![one],
        Some(Value::Array(many)) => many.iter().filter_map(Value::as_str).collect(),
        Some(_) => return Err(bad("like is a list of pictures by name.".to_string())),
    };
    if like.len() > MOST_LIKE {
        return Err(bad(format!("like holds at most {MOST_LIKE} pictures.")));
    }
    let step = match options.get("step") {
        None | Some(Value::Null) => None,
        Some(step) => Some(
            (step.as_u64())
                .filter(|step| (1..=MOST_STEPS).contains(step))
                .ok_or_else(|| bad(format!("step is 1 to {MOST_STEPS}.")))?,
        ),
    };
    let from = text(options, "from");
    let records = match like.is_empty() && from.is_none() {
        true => Vec::new(),
        false => svc.media().read_all_records()?,
    };
    let find = |wanted: &str| find_picture(&records, project, doc, wanted);
    let scene = (doc.scenes.first()).ok_or_else(|| bad("The video has no scene.".to_string()))?;
    Ok(Drawing {
        project: project.to_string(),
        name,
        step,
        words,
        width: scene.width,
        height: scene.height,
        from: from.as_deref().map(find).transpose()?,
        like: like.into_iter().map(find).collect::<Result<_, _>>()?,
    })
}

/// A picture by its name, its address or its id. Only pictures of this project and pictures it
/// uses: another video's pictures never leave this Mac with a yes given for this one.
fn find_picture(
    records: &[MediaRecord],
    project: &str,
    doc: &Document,
    wanted: &str,
) -> Result<MediaRecord, AgentError> {
    let id = parse_media_source(wanted).map_or_else(|| wanted.to_string(), |source| source.id);
    let named = |r: &MediaRecord| {
        let name = r.name.as_deref().unwrap_or_default();
        let bare = name.rsplit_once('.').map_or(name, |(bare, _)| bare);
        r.id == id || name.eq_ignore_ascii_case(wanted) || bare.eq_ignore_ascii_case(wanted)
    };
    let used = document_media_ids(doc);
    let ours = |r: &MediaRecord| r.project_id.as_deref() == Some(project) || used.contains(&r.id);
    let is_picture = |r: &MediaRecord| {
        matches!(
            r.mime.as_deref(),
            Some("image/png" | "image/jpeg" | "image/webp")
        )
    };
    let found = (records.iter()).rfind(|r| named(r) && is_picture(r) && ours(r));
    found.cloned().ok_or_else(|| {
        let known: Vec<&str> = (records.iter())
            .filter(|r| is_picture(r) && r.project_id.as_deref() == Some(project))
            .filter_map(|r| r.name.as_deref())
            .collect();
        let known = &known[known.len().saturating_sub(12)..];
        AgentError::NotFound(match known.is_empty() {
            true => format!("no picture \"{wanted}\" in this project. Import it first."),
            false => format!(
                "no picture \"{wanted}\" in this project. It has: {}.",
                known.join(", ")
            ),
        })
    })
}

/// What Codex is told: the picture's shape, what each attached picture is for, and the words.
fn prompt(drawing: &Drawing) -> String {
    let (w, h) = (drawing.width, drawing.height);
    let shape = match w / h {
        r if r > 1.05 => "landscape",
        r if r < 0.95 => "portrait",
        _ => "square",
    };
    let mut said = format!(
        "Use your built-in image generation tool to make exactly ONE {shape} picture, {w} wide to {h} high. Do not search the web and do not write code.\n\n"
    );
    let first = usize::from(drawing.from.is_some());
    if drawing.from.is_some() {
        said.push_str("Picture 1 (attached) is the picture to change. Keep its drawing style, its colors, its framing and everything that is not named below. Change only this:\n");
        said.push_str(&drawing.words);
    } else {
        said.push_str("The picture:\n");
        said.push_str(&drawing.words);
    }
    if !drawing.like.is_empty() {
        let numbers: Vec<String> = (1..=drawing.like.len())
            .map(|n| (n + first).to_string())
            .collect();
        said.push_str(&format!(
            "\n\nAttached to go by, never to copy whole (picture {}): take from them only what the words above say, or else their way of drawing and their colors.",
            numbers.join(", ")
        ));
    }
    said.push_str("\n\nNo words, letters, logo or signature in the picture unless asked for above. When the picture is made, answer with one word. If you cannot make it, say why in one sentence.");
    said
}

/// How one run of Codex ended.
enum Ended {
    Drew(PathBuf),
    /// Codex answered without a picture: a refusal, a limit, not signed in.
    Said(String),
    /// Silent for too long, or gone.
    Stuck(String),
    Stopped,
}

async fn draw(
    svc: &AgentService,
    drawing: Drawing,
    codex: &Path,
    env: &HashMap<String, String>,
) -> Result<ToolResponse, AgentError> {
    let mut stops = stops_of(&drawing.project);
    let stopped = || AgentError::Stopped("The person stopped the drawing.".to_string());
    tell("waiting for its turn", 0, 0);
    let _turn = tokio::select! {
        turn = TURNS.acquire() => turn.map_err(|e| AgentError::Internal(e.to_string()))?,
        _ = stops.changed() => return Err(stopped()),
    };
    tell("drawing", 0, 0);
    let (project, name) = (&drawing.project, &drawing.name);
    let change = drawing.from.as_ref().map(|_| drawing.words.as_str());
    let _listed = crate::making::under_way(svc, project, name, drawing.step, change);
    let folder = download_folder("draw");
    std::fs::create_dir_all(&folder)?;
    let begun = Instant::now();
    let mut ended = run(svc, &drawing, codex, env, &folder, &mut stops).await;
    if matches!(ended, Ok(Ended::Stuck(_))) {
        tell("drawing it once more", 0, 0);
        ended = run(svc, &drawing, codex, env, &folder, &mut stops).await;
    }
    let made = match ended {
        Ok(Ended::Drew(file)) => keep(svc, &drawing, &file, begun.elapsed()).await,
        Ok(Ended::Said(why)) => Err(AgentError::InvalidInput(format!(
            "Codex drew nothing: {why}"
        ))),
        Ok(Ended::Stuck(why)) => Err(AgentError::Internal(format!(
            "Codex drew nothing, twice: {why}"
        ))),
        Ok(Ended::Stopped) => Err(stopped()),
        Err(error) => Err(error),
    };
    let _ = std::fs::remove_dir_all(&folder);
    made
}

/// Ends Codex and the programs it started.
struct Group(Option<u32>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(pid) = self.0.and_then(|pid| i32::try_from(pid).ok()) {
            // The group was made for this run alone (`process_group(0)`).
            unsafe { libc::kill(-pid, libc::SIGKILL) };
        }
    }
}

async fn run(
    svc: &AgentService,
    drawing: &Drawing,
    codex: &Path,
    env: &HashMap<String, String>,
    folder: &Path,
    stops: &mut watch::Receiver<u64>,
) -> Result<Ended, AgentError> {
    let mut command = Command::new(codex);
    command
        .args(["exec", "--json", "--skip-git-repo-check"])
        .args(["--ignore-user-config", "--ephemeral"])
        .args(["--disable", "shell_tool"])
        .args(["-c", "sandbox_mode=\"read-only\""])
        .args(["-c", "model_reasoning_effort=\"low\""])
        .arg("-C")
        .arg(folder);
    for picture in drawing.from.iter().chain(&drawing.like) {
        command.arg("-i").arg(svc.media().media_path(&picture.id));
    }
    // The words go in by standard input: `-i` would take them for one more picture.
    command
        .arg("-")
        .current_dir(folder)
        .env_clear()
        .envs(sanitized_agent_env(env, &Default::default()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    let mut child = (command.spawn())
        .map_err(|e| AgentError::Internal(format!("Codex could not start: {e}")))?;
    let _group = Group(child.id());
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(prompt(drawing).as_bytes()).await;
    }
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(AgentError::Internal("Codex gave no output.".to_string()));
    };
    let errors = tokio::spawn(async move {
        let mut said = Vec::new();
        let _ = stderr.take(16 * 1024).read_to_end(&mut said).await;
        String::from_utf8_lossy(&said).into_owned()
    });

    let mut lines = BufReader::new(stdout).lines();
    let (mut thread, mut last_words, mut failed) = (None::<String>, String::new(), None::<String>);
    let begun = Instant::now();
    loop {
        let patience = SILENT.min(LONGEST.saturating_sub(begun.elapsed()));
        let line = tokio::select! {
            line = tokio::time::timeout(patience, lines.next_line()) => line,
            _ = stops.changed() => return Ok(Ended::Stopped),
        };
        let line = match line {
            Err(_) => return Ok(Ended::Stuck("it stopped answering.".to_string())),
            Ok(Ok(Some(line))) => line,
            Ok(Ok(None) | Err(_)) => break,
        };
        let Ok(event) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        match event["type"].as_str().unwrap_or_default() {
            "thread.started" => thread = event["thread_id"].as_str().map(str::to_string),
            "item.completed" if event["item"]["type"] == "agent_message" => {
                last_words = event["item"]["text"]
                    .as_str()
                    .unwrap_or("")
                    .trim()
                    .to_string();
            }
            // This run keeps no log (`--ephemeral`): its numbers are only here.
            "turn.completed" => {
                let used: CodexUsage =
                    serde_json::from_value(event["usage"].clone()).unwrap_or_default();
                let (app, work) = (UsageApp::Codex, WorkKind::Drawing);
                let project = Some(drawing.project.as_str());
                (svc.usage()).used(app, project, None, work, used.tokens());
            }
            "turn.failed" | "error" => {
                let why = event
                    .pointer("/error/message")
                    .or_else(|| event.get("message"));
                failed = why.and_then(Value::as_str).map(str::to_string);
            }
            _ => {}
        }
    }
    let code = child.wait().await.ok().and_then(|status| status.code());
    if let Some(file) = thread.and_then(|thread| take_picture(env, &thread, folder)) {
        return Ok(Ended::Drew(file));
    }
    // What a program it started still holds open is not waited for.
    let errors = tokio::time::timeout(Duration::from_secs(2), errors).await;
    let errors = errors.ok().and_then(Result::ok).unwrap_or_default();
    Ok(match (failed, code) {
        (Some(why), _) => Ended::Said(failure_words(ProviderKind::Codex, &why, code)),
        (None, Some(0)) if !last_words.is_empty() => Ended::Said(last_words),
        (None, _) => {
            let why = failure_words(ProviderKind::Codex, &errors, code);
            match crate::providers::is_signed_out_text(&errors) {
                true => Ended::Said(why),
                false => Ended::Stuck(why),
            }
        }
    })
}

/// Moves the picture of this run out of the folder where Codex saves what it makes.
fn take_picture(env: &HashMap<String, String>, thread: &str, folder: &Path) -> Option<PathBuf> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
    if thread.is_empty() || !thread.chars().all(plain) {
        return None;
    }
    let home = match env.get("CODEX_HOME").filter(|home| !home.is_empty()) {
        Some(home) => PathBuf::from(home),
        None => Path::new(env.get("HOME")?).join(".codex"),
    };
    let saved = home.join("generated_images").join(thread);
    let newest = (std::fs::read_dir(&saved).ok()?.flatten())
        .map(|file| file.path())
        .filter(|path| path.extension().is_some_and(|ending| ending == "png"))
        .max_by_key(|path| path.metadata().and_then(|meta| meta.modified()).ok())?;
    let taken = folder.join("picture.png");
    std::fs::copy(&newest, &taken).ok()?;
    // Made for this run alone, and it is in cecil's library now.
    let _ = std::fs::remove_dir_all(&saved);
    Some(taken)
}

/// Puts the picture in the project's library as the next try of its name.
async fn keep(
    svc: &AgentService,
    drawing: &Drawing,
    file: &Path,
    took: Duration,
) -> Result<ToolResponse, AgentError> {
    let picture = image::ImageReader::open(file)?.with_guessed_format()?;
    let picture = (picture.decode())
        .map_err(|e| AgentError::Internal(format!("the drawn picture does not open: {e}")))?;
    let (width, height) = (picture.width(), picture.height());
    let _numbering = NUMBERING.lock().await;
    let records = svc.media().read_all_records()?;
    let last = (records.iter())
        .filter(|r| r.project_id.as_deref() == Some(drawing.project.as_str()))
        .filter_map(|r| r.extra.get(DRAWN))
        .filter(|drawn| {
            (drawn["of"].as_str()).is_some_and(|of| of.eq_ignore_ascii_case(&drawing.name))
        })
        .filter(|drawn| drawn["step"].as_u64() == drawing.step)
        .filter_map(|drawn| drawn["try"].as_u64())
        .max();
    let number = last.unwrap_or(0) + 1;
    let name = match drawing.step {
        Some(step) => format!("{} step {step} try {number}", drawing.name),
        None => format!("{} try {number}", drawing.name),
    };
    let seconds = took.as_secs();
    let mut drawn = json!({ "of": drawing.name, "try": number, "words": drawing.words,
        "seconds": seconds });
    if let Some(step) = drawing.step {
        drawn["step"] = json!(step);
    }
    if let Some(from) = &drawing.from {
        drawn["from"] = json!(from.id);
    }
    if !drawing.like.is_empty() {
        let like: Vec<&str> = drawing.like.iter().map(|r| r.id.as_str()).collect();
        drawn["like"] = json!(like);
    }
    let fields = Map::from_iter([
        (DRAWN.to_string(), drawn),
        (
            "credit".to_string(),
            json!({ "source": "cecil", "title": name, "creator": "Codex", "page": "",
                "license": "drawn for this project",
                "line": format!("\"{name}\" drawn with Codex for this project") }),
        ),
    ]);
    let made = crate::media_import::import_for_project_with(
        svc,
        file,
        Some(&format!("{name}.png")),
        Some(drawing.project.clone()),
        fields,
    )
    .await?;
    let shown = picture.thumbnail(SHOWN_EDGE, SHOWN_EDGE).to_rgba8();
    let (w, h) = shown.dimensions();
    let shown = cecil_render_gpu::ffmpeg_pipe::RgbaFrameBuffer::new(w, h, shown.into_raw())?;
    let data_dir = &svc.config().data_dir;
    let path = crate::look::cache_picture(data_dir, &drawing.project, "drawn", number, &shown)?;
    let src = made.record.src.clone().unwrap_or_default();
    let change = crate::footage_finder::call_text(
        "project",
        &[
            ("action", json!("draw")),
            ("name", json!(drawing.name)),
            (
                "options",
                json!({ "from": name, "words": "<what to change>" }),
            ),
        ],
    );
    Ok(ToolResponse::ok(
        json!({ "name": name, "src": src, "try": number, "width": width, "height": height,
            "seconds": seconds, "path": path }),
        format!(
            "drew \"{name}\" ({width}x{height}, {seconds} s): {src}\nIt is in the project's media, not in the video yet: add_layer image with that src. To change this one: {change}"
        ),
    ))
}

#[cfg(test)]
#[path = "draw_picture_tests.rs"]
mod tests;
