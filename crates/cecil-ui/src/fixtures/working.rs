//! The screens while an agent works on a new video.

use super::{first_cut_talk, godspeed, say};
use crate::state::*;

/// The film is being saved.
pub(super) fn saving() -> AppState {
    let mut s = godspeed();
    first_cut_talk(&mut s);
    say(&mut s, true, "looks good, save it");
    say(
        &mut s,
        false,
        "Saving now. I checked the sound and the cuts first, and found nothing to fix.",
    );
    s.voice.working = true;
    s.voice.headline = "Saving the film".into();
    s.voice.active_render = Some(ActiveRender {
        format_label: "MP4".into(),
        progress_pct: 62,
        eta_label: "about 20 seconds left".into(),
        frames_done: 856,
        frames_total: 1380,
        project_id: s.project.id.clone(),
        path: "/Users/you/Movies/godspeed Trailer.mp4".into(),
        takes_stage: true,
        ..ActiveRender::default()
    });
    s
}

impl AppState {
    /// A brand-new video while the agent works on the first prompt and has no picture yet: the
    /// stage desk holds the prompt, a file, a song and a search, and the chat's steps say what
    /// each call touched. With `looking_in_folders` the newest call lists macOS-guarded folders
    /// and is still running; without it the file is newest.
    pub fn demo_agent_working(looking_in_folders: bool) -> Self {
        use crate::desk::{DeskEntry, DeskItem};
        let prompt = "make me a trailer for my app godspeed which is found in ~/Code/learnharness. \
                      should be 40-50 seconds long. use Scorned - Rawthing as the song.";
        let mut s = Self::demo_empty_1s();
        s.stage_mode = StageMode::Live;
        s.shows_next = Some(cecil_agent::ideas_stop::ShowsNext::Ideas);
        s.drawer_open = true;
        s.scenes.clear();
        s.layers.clear();
        s.media.clear();
        s.project.title = "godspeed trailer".into();
        s.voice.working = true;
        s.chat_messages = vec![ChatMessage {
            id: "m-1".into(),
            sender: "You".into(),
            is_user: true,
            text: prompt.into(),
            timestamp_label: "10:15 PM".into(),
            at_ms: None,
            frame_time_secs: None,
            is_about_frame: false,
            work_steps: Vec::new(),
            earlier_steps: 0,
            project_rev: None,
            answers: None,
            terminal: None,
        }];
        let readme = "/Users/you/Code/learnharness/README.md";
        let song_search = "mdfind -name \"Scorned\"; ls -la ~/Downloads ~/Music ~/Desktop | grep -iE \"scorn|raw\"";
        s.live_steps = vec![
            WorkStep {
                summary: "Reading a file".into(),
                done: true,
                target: readme.into(),
                at_ms: Some(1_000),
                ..Default::default()
            },
            WorkStep {
                summary: "Running a command".into(),
                done: true,
                detail: "List the app's screens".into(),
                target: "ls ~/Code/learnharness/app/screens".into(),
                at_ms: Some(2_000),
                ..Default::default()
            },
        ];
        let reply = |id: &str, text: &str, work_steps: Vec<WorkStep>| ChatMessage {
            id: id.into(),
            sender: "Agent".into(),
            is_user: false,
            text: text.into(),
            work_steps,
            project_rev: None,
            answers: None,
            terminal: None,
            ..s.chat_messages[0].clone()
        };
        let replies = [
            reply(
                "m-2",
                "I'll look at the app's real screens first, then find your song.",
                s.live_steps.clone(),
            ),
            reply(
                "m-3",
                "Found four screens that can carry the trailer. Now the song.",
                Vec::new(),
            ),
        ];
        s.chat_messages.extend(replies);
        if looking_in_folders {
            s.live_steps.push(WorkStep {
                summary: "Running a command".into(),
                done: false,
                detail: "Look for the song Scorned by Rawthing".into(),
                target: song_search.into(),
                places: ["your whole Mac", "Downloads", "Music", "Desktop"]
                    .map(String::from)
                    .to_vec(),
                ..Default::default()
            });
        }
        let wave: Vec<f32> = (0..crate::desk::WAVE_BARS)
            .map(|i| {
                let t = i as f32 / crate::desk::WAVE_BARS as f32;
                let swell = if t > 0.38 { 0.95 } else { 0.35 + t };
                (swell * (0.55 + 0.45 * (i as f32 * 0.9).sin().abs())).min(1.0)
            })
            .collect();
        let entry = |key: &str, item: DeskItem| DeskEntry {
            key: key.into(),
            item,
        };
        let mut desk = vec![
            entry(
                "brief",
                DeskItem::Brief {
                    text: prompt.into(),
                },
            ),
            entry(
                "song",
                DeskItem::Sound {
                    name: "Scorned - Rawthing.m4a".into(),
                    src: String::new(),
                    peaks: wave,
                },
            ),
            entry(
                "screens",
                DeskItem::Words {
                    said: "List the app's screens".into(),
                    target: "ls ~/Code/learnharness/app/screens".into(),
                },
            ),
            entry(
                "readme",
                DeskItem::FileText {
                    name: "README.md".into(),
                    lines: [
                        "# godspeed",
                        "",
                        "Learn anything at the speed you think.",
                        "",
                        "godspeed turns any article, lecture or PDF into a",
                        "short daily run of questions that adapt to you.",
                        "",
                        "## Screens",
                        "- Today: the run for the day, one question at a time",
                        "- Library: everything you have added",
                        "- Streak: the days you kept going",
                    ]
                    .map(String::from)
                    .to_vec(),
                },
            ),
        ];
        if looking_in_folders {
            desk.push(entry(
                "song-search",
                DeskItem::Access {
                    places: ["your whole Mac", "Downloads", "Music", "Desktop"]
                        .map(String::from)
                        .to_vec(),
                    said: "Look for the song Scorned by Rawthing".into(),
                    running: true,
                },
            ));
        }
        s.desk = desk;
        s
    }

    /// The agent asked another model to watch a shot, and tells what that one saw.
    pub fn demo_agent_asks() -> Self {
        let mut s = Self::demo_agent_draws();
        s.crew[0].place = None;
        s.crew[0].tool = Some(cecil_agent::call_work::Tool::Paper);
        s.crew[0].leads = true;
        s.crew[0].asks = Some(crate::state::Asked::Watch);
        s.crew[0].next = String::new();
        s.crew[0].why = "Yes, the title comes in before the bike.".into();
        s.crew.push(crate::state::CrewMember {
            id: "watcher".into(),
            app: "Antigravity".into(),
            name: "Gemini Helium".into(),
            helper: true,
            leads: false,
            asks: None,
            why: "Does the title come in before the bike?".into(),
            tool: Some(cecil_agent::call_work::Tool::Magnifier),
            place: Some(crate::state::WorkPlace {
                tool: cecil_agent::call_work::Tool::Magnifier,
                scene_id: s.scenes[s.active_scene_index].id.clone(),
                start_secs: 4.5,
                end_secs: 7.0,
            }),
            ..s.crew[0].clone()
        });
        s.voice.work_phase = "Had another agent watch the video".into();
        for step in s.live_steps.iter_mut().filter(|step| !step.done) {
            step.summary = "Had another agent watch the video".into();
            step.detail = "does the title come in first".into();
        }
        s
    }

    /// Two edits stand in the chat, and the agent draws the next thing.
    pub fn demo_agent_draws() -> Self {
        let mut s = Self::demo_populated();
        let now = i64::try_from(crate::live_bridge::now_epoch_ms()).unwrap_or(i64::MAX);
        let before = |seconds: i64| Some(now - seconds * 1000);
        s.crew.truncate(1);
        let scene = s.scenes[s.active_scene_index].id.clone();
        for agent in &mut s.crew {
            agent.working = true;
            agent.last_call_ms = now;
            agent.since_ms = Some(now - 37_000);
            agent.place = Some(crate::state::WorkPlace {
                tool: cecil_agent::call_work::Tool::Brush,
                scene_id: scene.clone(),
                start_secs: 4.5,
                end_secs: 13.0,
            });
        }
        s.voice.working = true;
        s.voice.work_phase = "Drawing".into();
        s.voice.work_started_at_ms = before(160);
        let words = [
            (
                true,
                "Make a teaser for my bike shop, the title big and early.",
                900,
            ),
            (
                false,
                "The first cut is in. The title lands on the second beat.",
                640,
            ),
            (true, "earlier, and draw me a rider with a real helmet", 160),
        ];
        s.chat_messages = (words.iter().enumerate())
            .map(|(index, (is_user, text, ago))| ChatMessage {
                id: format!("d-{index}"),
                sender: if *is_user { "You" } else { "Agent" }.into(),
                is_user: *is_user,
                text: (*text).into(),
                timestamp_label: "14:10".into(),
                at_ms: before(*ago),
                frame_time_secs: None,
                is_about_frame: false,
                work_steps: Vec::new(),
                earlier_steps: 0,
                project_rev: None,
                answers: None,
                terminal: None,
            })
            .collect();
        let edit = |id: &str, words: &str, ago: i64| ActivityTurn {
            id: id.into(),
            summary: words.into(),
            at_ms: before(ago),
            after_rev: 3,
            can_revert: true,
            ..ActivityTurn::default()
        };
        s.activity_turns = vec![
            edit("T3", "the title comes in on the first beat", 120),
            edit("T2", "cut the shots to the song, and 3 more", 700),
            edit("T1", "put the shop's clips in order", 820),
        ];
        s.activity_turns[0].can_undo = true;
        s.activity_turns[0].calls = vec![ToolCallItem {
            id: "T3-0".into(),
            summary: "the title comes in on the first beat".into(),
            tool_name: "edit".into(),
            ..ToolCallItem::default()
        }];
        let step = |summary: &str, why: &str, ago: i64, done: bool| WorkStep {
            summary: summary.into(),
            detail: why.into(),
            at_ms: before(ago),
            done,
            ..WorkStep::default()
        };
        s.live_steps = vec![
            step("Editing", "the title comes in on the first beat", 120, true),
            step(
                "Looking at frames",
                "does the title cover the bike",
                100,
                true,
            ),
            step("Searching library", "how helmets are drawn", 74, true),
            step("Drawing", "the rider, seen from the front", 48, true),
            step("Drawing", "the rider with a real helmet", 37, false),
        ];
        s
    }
}
