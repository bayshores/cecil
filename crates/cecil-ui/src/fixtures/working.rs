//! The screens while an agent works on a new video.

use crate::state::*;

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
            frame_time_secs: None,
            is_frame_note: false,
            work_steps: Vec::new(),
            earlier_steps: 0,
            project_rev: None,
            answers: None,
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
}
