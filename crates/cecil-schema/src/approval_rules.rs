//! What an agent asks the person before it does it: the kinds, their rules, and what Auto mode lets
//! go on by itself. The saved rules themselves are part of [`crate::DashboardSettings`].

use serde::{Deserialize, Serialize};

pub const APPROVAL_KINDS: [&str; 13] = [
    "final-render",
    "delete-scene",
    "delete-project",
    "overwrite-export",
    "large-import",
    "share-link",
    "crew-budget",
    // Filming: a web page cecil opens itself, something on this Mac's screen, and a button that
    // sends, deletes, pays, publishes or invites while filming.
    "film-site",
    "film-app",
    "film-risky",
    // A picture made by the person's own Codex: words and pictures of the video go to its maker.
    "draw-picture",
    // Sound of the video goes to a model that can hear it.
    "listen",
    // Its picture goes too, to a model that can watch it.
    "watch",
];

/// The kind of a final that goes out with known problems, by the person's click.
pub const EXPORT_ANYWAY: &str = "export-anyway";

/// Kinds the person answers every single time. Ask and Never are the only rules for them: a saved
/// Allow is dropped when the settings are read, and counts as Ask until then.
/// "Export anyway" lets one film out as it is now, so its yes is never a rule either.
pub const ALWAYS_ASK_KINDS: [&str; 2] = ["film-risky", EXPORT_ANYWAY];

pub const STOP_KINDS: [&str; 4] = ["board", "rough", "color", "sound"];
pub const STOP_APPROVAL_KINDS: [&str; 4] = [
    "checkpoint-board",
    "checkpoint-rough",
    "checkpoint-color",
    "checkpoint-sound",
];

/// The three stops of every new video, where the person sees the work: its ideas, its storyboard,
/// its rough cut. [`ThreeStops`] turns them off and on together, and Auto mode never passes them.
pub const THREE_STOP_KINDS: [&str; 3] =
    ["checkpoint-ideas", "checkpoint-board", "checkpoint-rough"];

/// What Auto mode allows without asking: work inside the project that can be undone or made again.
/// Never a share link, deleting a project, writing over an export or filming this Mac's screen,
/// and never one of the [`THREE_STOP_KINDS`].
pub const AUTO_KINDS: [&str; 7] = [
    "final-render",
    "large-import",
    "delete-scene",
    "crew-budget",
    "film-site",
    "checkpoint-color",
    "checkpoint-sound",
];

/// Approval policy for guarded actions and checkpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalPolicy {
    #[default]
    Ask,
    Allow,
    Deny,
}

/// Whether cecil asks the person at each stop (Ask), or lets the kinds in [`AUTO_KINDS`] go on by
/// themselves (Auto). A rule the person saved for one kind always wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalMode {
    #[default]
    Ask,
    Auto,
}

/// Whether the agent waits for the person at the three stops of a new video
/// ([`THREE_STOP_KINDS`]). Off, each goes on by itself, recorded as let through by this switch and
/// never as approved. A rule the person saved for one stop always wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThreeStops {
    #[default]
    On,
    Off,
}
