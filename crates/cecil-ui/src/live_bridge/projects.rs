//! Videos: making, opening, copying, deleting and restoring them.

use super::chat::{Outgoing, send_chat_message_live};
use super::swarm::launch_swarm_on_project;
use super::*;

/// Makes a new video, saves its brief and sends the person's words to the agent or a swarm.
pub(super) async fn create(
    ctx: &mut CommandCtx<'_>,
    prompt: String,
    aspect_label: String,
    fps: u32,
    starter: Option<String>,
    attachments: Vec<String>,
    team: Option<Vec<cecil_agent::swarm::SwarmWorkerSpec>>,
) {
    let (width, height) = parse_aspect_dimensions(&aspect_label);
    let mut full_prompt = combine_prompt(&prompt, starter.as_deref());
    // The line with the picked tools is not part of the name.
    let words = full_prompt.split("\n\nUse: ").next().unwrap_or_default();
    let title = project_title::short_title(words, starter.as_deref());
    let res = ask_engine(
        ctx.service,
        ToolVerb::Project,
        json!({
            "action": "new",
            "name": title,
            "width": width,
            "height": height,
            "fps": fps.max(12),
        }),
        None,
    )
    .await;

    match res {
        Ok(resp) => {
            let pid = resp
                .data
                .get("project")
                .and_then(Value::as_str)
                .map(ToString::to_string)
                .or_else(|| ctx.service.current_project().read());
            let mut flash = format!("Created \"{title}\".");
            // Told last: the window shows one line at a time.
            let mut problems = Vec::new();
            if let Some(pid) = &pid
                && !attachments.is_empty()
            {
                let paths: Vec<_> = attachments.iter().map(PathBuf::from).collect();
                let added = add_files(ctx.service, pid, &paths).await;
                problems.extend(added.refusal);
                if !added.files.is_empty() {
                    let list = named(&added.files);
                    if full_prompt.is_empty() {
                        full_prompt = format!("Make a video with these files: {list}");
                    } else {
                        full_prompt.push_str(&format!("\nAttached files: {list}"));
                    }
                }
            }
            if let Some(pid) = pid
                && !full_prompt.is_empty()
            {
                let brief = ask_engine(
                    ctx.service,
                    ToolVerb::Notes,
                    json!({
                        "action": "brief",
                        "project": pid,
                        "fields": { "ask": full_prompt },
                    }),
                    Some(pid.clone()),
                )
                .await;
                if let Err(why) = brief {
                    problems.push(format!("Could not save the brief: {why}"));
                }
                if let Some(team) = team.filter(|team| !team.is_empty()) {
                    match launch_swarm_on_project(ctx.service, ctx.rt, &pid, &full_prompt, team)
                        .await
                    {
                        Ok(count) => {
                            flash =
                                format!("Created \"{title}\". Launched swarm with {count} agents.");
                        }
                        Err(err) => problems.push(err),
                    }
                } else {
                    let message = Outgoing {
                        text: &full_prompt,
                        ..Outgoing::default()
                    };
                    match send_chat_message_live(
                        ctx.service,
                        ctx.rt,
                        &pid,
                        message,
                        ctx.queue,
                        ctx.notify,
                    )
                    .await
                    {
                        Ok((note, start)) => {
                            ctx.state.note_agent_start(&pid, &start);
                            flash = format!("Created \"{title}\". {note}");
                        }
                        Err(err) => problems.push(err.why),
                    }
                }
            }
            ctx.state.mark_storage_dirty();
            ctx.sync().await;
            ctx.say(flash);
            if !problems.is_empty() {
                ctx.fail(problems.join(" "));
            }
        }
        Err(err) => {
            ctx.fail(format!("Could not create project: {err}"));
        }
    }
}

/// Opens a video.
pub(super) async fn open(ctx: &mut CommandCtx<'_>, project_id: String) {
    match ask_engine(
        ctx.service,
        ToolVerb::Project,
        json!({ "action": "open", "id": project_id }),
        Some(project_id.clone()),
    )
    .await
    {
        Ok(_) => ctx.sync().await,
        Err(err) => {
            ctx.fail(format!("Could not open project: {err}"));
        }
    }
}

/// Copies a video and opens the copy.
pub(super) async fn duplicate(ctx: &mut CommandCtx<'_>, project_id: String) {
    match ask_engine(
        ctx.service,
        ToolVerb::Project,
        json!({ "action": "duplicate", "id": project_id, "open": true }),
        Some(project_id.clone()),
    )
    .await
    {
        Ok(resp) => {
            let name = resp
                .data
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("copy");
            ctx.state.mark_storage_dirty();
            ctx.sync().await;
            ctx.say(format!("Duplicated as \"{name}\"."));
        }
        Err(err) => {
            ctx.fail(format!("Could not duplicate project: {err}"));
        }
    }
}

/// Moves a video to the Trash.
pub(super) async fn trash(ctx: &mut CommandCtx<'_>, project_id: String) {
    match ask_engine(
        ctx.service,
        ToolVerb::Project,
        json!({ "action": "delete", "id": project_id, "permanent": false }),
        Some(project_id.clone()),
    )
    .await
    {
        Ok(_) => {
            // If current project was trashed, fall back to the first remaining active project if any.
            if ctx.service.current_project().read().is_none()
                && let Ok(remaining) = ctx.service.store().list_projects().await
                && let Some(first) = remaining.first()
            {
                let _ = ctx.service.current_project().set(Some(first.id.clone()));
            }
            ctx.sync().await;
            ctx.say("Moved project to Trash.".to_string());
        }
        Err(err) => {
            ctx.fail(format!("Could not trash project: {err}"));
        }
    }
}

/// Deletes a video for good.
pub(super) async fn delete_forever(ctx: &mut CommandCtx<'_>, project_id: String) {
    match ask_engine(
        ctx.service,
        ToolVerb::Project,
        json!({ "action": "delete", "id": project_id, "permanent": true }),
        Some(project_id.clone()),
    )
    .await
    {
        Ok(_) => {
            ctx.state.project_meta_cache.remove(&project_id);
            ctx.state.mark_storage_dirty();
            ctx.sync().await;
            ctx.say("Deleted project permanently.".to_string());
        }
        Err(err) => {
            ctx.fail(format!("Could not delete project: {err}"));
        }
    }
}

/// Takes a video out of the Trash and opens it.
pub(super) async fn restore(ctx: &mut CommandCtx<'_>, project_id: String) {
    match ctx.service.store().restore_project(&project_id).await {
        Ok(restored) => {
            let _ = ctx
                .service
                .current_project()
                .set(Some(restored.document.id.clone()));
            ctx.service.emit_event(json!({
                "type": "project_restored",
                "projectId": restored.document.id,
            }));
            ctx.sync().await;
            ctx.say(format!("Restored \"{}\".", restored.document.name));
        }
        Err(err) => {
            ctx.fail(format!("Could not restore project: {err}"));
        }
    }
}

fn parse_aspect_dimensions(label: &str) -> (f64, f64) {
    let lower = label.to_ascii_lowercase();
    if lower.contains("9:16") || lower.contains("vertical") {
        (1080.0, 1920.0)
    } else if lower.contains("1:1") || lower.contains("square") {
        (1080.0, 1080.0)
    } else if lower.contains("4:5") {
        (1080.0, 1350.0)
    } else if lower.contains("4k") || lower.contains("2160") {
        (3840.0, 2160.0)
    } else if lower.contains("720") {
        (1280.0, 720.0)
    } else {
        (1920.0, 1080.0)
    }
}

fn combine_prompt(prompt: &str, starter: Option<&str>) -> String {
    let p = prompt.trim();
    let s = starter.map(str::trim).unwrap_or("");
    if !p.is_empty() {
        p.to_string()
    } else if !s.is_empty() {
        format!("Build a {s} video")
    } else {
        String::new()
    }
}

/// The projects cecil could not read, after the others. Their ids are made up here: the ones in the
/// file may be missing or belong to another project too. When the whole file does not read, one
/// card stands for all of them, so Home never looks as if there were none.
pub(super) async fn broken_videos(service: &AgentService) -> Vec<ProjectMeta> {
    let names = match service.store().list_unread_projects().await {
        Ok(unread) => unread.into_iter().map(|project| project.name).collect(),
        Err(_) => vec!["All your videos".to_string()],
    };
    (names.into_iter().enumerate())
        .map(|(at, title)| ProjectMeta {
            id: format!("broken-{at}"),
            title,
            broken: true,
            ..ProjectMeta::default()
        })
        .collect()
}

/// The video the agent that called last is busy with. Calls the app itself makes are no agent's.
pub(super) fn agent_works_on(
    live: &[cecil_agent::crew::LivePresence],
    projects: &[ProjectMeta],
) -> Option<String> {
    let busy = (live.iter())
        .filter(|agent| agent.name != "Desktop")
        .filter(|agent| agent.running > 0 || agent.phase == "working");
    let there = |id: &&str| projects.iter().any(|p| p.id == **id && !p.trashed);
    busy.max_by(|a, b| a.at.cmp(&b.at))
        .and_then(|agent| agent.project_id.as_deref())
        .filter(there)
        .map(str::to_string)
}
