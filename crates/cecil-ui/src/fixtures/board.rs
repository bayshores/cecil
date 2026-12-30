//! The storyboard while the person decides about it: its film, the versions of one shot, and a
//! look the approved storyboard did not have.

use super::{ask, editor, say};
use crate::lanes::LaneBlock;
use crate::live_bridge::board_screen::{BOARD_WORDS, ROUGH_WORDS, look_words};
use crate::state::{
    AppState, BoardMoment, BoardVersion, BoardView, DecisionKind, OpenVersions, ProjectMeta,
};

/// A shot: id, name, length in seconds.
const SHOTS: [super::Shot; 18] = [
    ("hm-harbor", "Harbor", 4.2),
    ("hm-boats", "Boats", 5.75),
    ("hm-gate", "Gate", 1.45),
    ("hm-window", "Window seats", 1.8),
    ("hm-doorway", "Doorway", 1.0),
    ("hm-steps", "Steps", 0.83),
    ("hm-cooks", "Cooks at work", 3.0),
    ("hm-table", "Long table", 2.6),
    ("hm-menu", "Fish board", 2.4),
    ("hm-lamps", "Lanterns", 3.1),
    ("hm-stalls", "Stalls", 4.4),
    ("hm-knives", "Knives", 2.2),
    ("hm-steam", "Steam", 3.4),
    ("hm-hands", "Hands", 4.6),
    ("hm-plates", "Plates", 3.2),
    ("hm-crowd", "Full house", 4.3),
    ("hm-night", "Night boats", 3.0),
    ("hm-end", "End title", 2.77),
];
const WORDS: [super::Span; 8] = [
    ("HARBOR MARKET", 10.0, 11.2),
    ("OPEN LATE", 11.5, 13.1),
    ("COOKED WHILE YOU WATCH", 15.1, 17.9),
    ("ONE TABLE. SIXTY SEATS.", 18.1, 20.5),
    ("CAUGHT TODAY", 20.7, 22.9),
    ("STAY FOR THE LIGHTS", 23.1, 26.0),
    ("EVERY NIGHT", 37.0, 40.0),
    ("SEE YOU THERE", 51.4, 53.8),
];
const EFFECTS: [super::Span; 5] = [
    ("Turn in", 10.0, 11.0),
    ("Punch in", 15.03, 16.5),
    ("Light sweep", 20.9, 22.6),
    ("Light spreads out", 23.4, 25.6),
    ("Slow push", 34.0, 37.2),
];
const COOKS: usize = 6;
const LAMPS: usize = 9;

pub(super) fn moment(name: &str) -> Option<AppState> {
    Some(match name {
        "storyboard" => storyboard(),
        "storyboard-versions" => {
            let mut s = storyboard();
            if let Some(board) = &mut s.board {
                board.open = Some(OpenVersions {
                    shot: COOKS,
                    watched: 1,
                });
            }
            s
        }
        "storyboard-new-look" => new_look(),
        "rough-question" => rough_cut(),
        _ => return None,
    })
}

fn harbor(at: f64, moment: BoardMoment) -> AppState {
    let mut s = editor("", &SHOTS, &WORDS, &[]);
    s.project = ProjectMeta {
        id: "harbor-market".into(),
        title: "Harbor market trailer".into(),
        duration_secs: SHOTS.iter().map(|shot| shot.2).sum(),
        rev: 7,
        updated_label: "Just now".into(),
        aspect_label: "16:9 1080p".into(),
        ..ProjectMeta::default()
    };
    s.projects.insert(0, s.project.clone());
    s.unread_changes_count = 0;
    s.lanes.effects = EFFECTS
        .iter()
        .enumerate()
        .map(|(i, (text, start, end))| LaneBlock {
            start: *start,
            end: *end,
            text: (*text).into(),
            layer_id: format!("effect-{i}"),
        })
        .collect();
    let version = |letter, name: &str| BoardVersion {
        letter,
        name: name.into(),
    };
    let mut versions = vec![vec![version('A', "In the video now")]; SHOTS.len()];
    versions[COOKS].extend([
        version('B', "Same kitchen, a second later"),
        version('C', "The long table instead"),
    ]);
    versions[LAMPS].push(version('B', "Lanterns from below"));
    s.board = Some(BoardView {
        moment,
        question: "C1".into(),
        opens_at: at,
        versions,
        picked: 0,
        open: None,
    });
    s.playhead_secs = at;
    s.pick_shot_at_playhead();
    s
}

fn storyboard() -> AppState {
    let mut s = harbor(16.2, BoardMoment::Storyboard);
    say(&mut s, true, "make me a trailer for the market");
    let (about, asked, answers) = BOARD_WORDS;
    ask(
        &mut s,
        DecisionKind::Storyboard,
        asked,
        &answers
            .iter()
            .map(|answer| (*answer, ""))
            .collect::<Vec<_>>(),
    );
    say_about(&mut s, about);
    s
}

fn rough_cut() -> AppState {
    let mut s = harbor(24.0, BoardMoment::NewLook);
    s.board = None;
    say(&mut s, true, "make me a trailer for the market");
    let (about, asked, answers) = ROUGH_WORDS;
    ask(
        &mut s,
        DecisionKind::RoughCut,
        asked,
        &answers
            .iter()
            .map(|answer| (*answer, ""))
            .collect::<Vec<_>>(),
    );
    say_about(&mut s, about);
    s
}

fn new_look() -> AppState {
    let mut s = harbor(24.0, BoardMoment::NewLook);
    say(&mut s, true, "looks good, make it");
    let (about, asked, answers) = look_words(&["a light that spreads out at 0:23".into()]);
    ask(
        &mut s,
        DecisionKind::NewLook,
        asked,
        &answers.map(|answer| (answer, "")),
    );
    say_about(&mut s, &about);
    s
}

fn say_about(s: &mut AppState, words: &str) {
    if let Some(decision) = &mut s.decision {
        decision.context_detail = Some(words.into());
    }
}
