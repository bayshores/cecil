//! Why a change the person asked for in the storyboard was not made, in the words the app shows.
//! All of them stand here: they are tested on readers who have never seen cecil.

use std::fmt;

use crate::numbers::round;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Refused {
    OnlyShot {
        name: String,
    },
    /// The clips beside the shot cannot fill its `seconds`.
    NoFill {
        name: String,
        seconds: f64,
        /// There is a clip before it and one after it.
        between: bool,
    },
    /// The effect of the shot after it is timed to the song or the whole video.
    NextStays {
        name: String,
        next: String,
    },
    /// The version has fewer seconds to play than its place needs.
    VersionTooShort {
        name: String,
        has: f64,
        needs: f64,
    },
    /// The shot, or that version of it, is not in the storyboard any more.
    Gone,
    WouldNotPlay,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OnlyShot { name } => write!(
                f,
                "I couldn't remove \"{name}\" because it is the only clip in your video."
            ),
            Self::NoFill {
                name,
                seconds: left,
                between,
            } => {
                let clips = match between {
                    true => "The clips before and after it are",
                    false => "The clip next to it is",
                };
                let left = seconds(*left, 1);
                write!(
                    f,
                    "I kept \"{name}\" in the video. {clips} too short to fill the {left} it would leave empty."
                )
            }
            Self::NextStays { name, next } => write!(
                f,
                "I kept \"{name}\" in your video. The next clip, \"{next}\", has an effect timed to the rest of the video, so it cannot start any sooner."
            ),
            Self::VersionTooShort { name, has, needs } => {
                // Two lengths that differ never read the same.
                let places = if round(*has, 1) == round(*needs, 1) { 2 } else { 1 };
                let (has, needs) = (seconds(*has, places), seconds(*needs, places));
                write!(
                    f,
                    "I couldn't swap in \"{name}\" because it is only {has} long and that spot needs {needs}. I kept the old clip."
                )
            }
            Self::Gone => f.write_str(
                "I can't change that clip because it was already taken out of the video.",
            ),
            Self::WouldNotPlay => f.write_str(
                "I left your video the way it was. Making that change would have stopped the video from playing.",
            ),
        }
    }
}

/// "3 seconds", "1.8 seconds", "1 second".
fn seconds(value: f64, places: i32) -> String {
    let value = round(value, places);
    let unit = if value == 1.0 { "second" } else { "seconds" };
    format!("{value} {unit}")
}

#[cfg(test)]
mod tests {
    use super::Refused::{self, *};

    #[test]
    fn every_refusal_reads_as_it_was_tested() {
        let name = || "Night".to_string();
        let fill = |seconds, between| NoFill {
            name: name(),
            seconds,
            between,
        };
        let short = |has, needs| VersionTooShort {
            name: name(),
            has,
            needs,
        };
        let next = "Windows".to_string();
        let told: [(Refused, &str); 9] = [
            (
                OnlyShot { name: name() },
                "I couldn't remove \"Night\" because it is the only clip in your video.",
            ),
            (
                fill(3.0, true),
                "I kept \"Night\" in the video. The clips before and after it are too short to fill the 3 seconds it would leave empty.",
            ),
            (
                fill(1.0, false),
                "I kept \"Night\" in the video. The clip next to it is too short to fill the 1 second it would leave empty.",
            ),
            (
                NextStays { name: name(), next },
                "I kept \"Night\" in your video. The next clip, \"Windows\", has an effect timed to the rest of the video, so it cannot start any sooner.",
            ),
            (
                short(2.0, 3.0),
                "I couldn't swap in \"Night\" because it is only 2 seconds long and that spot needs 3 seconds. I kept the old clip.",
            ),
            (
                short(1.0, 1.8),
                "I couldn't swap in \"Night\" because it is only 1 second long and that spot needs 1.8 seconds. I kept the old clip.",
            ),
            (
                short(1.96, 2.0),
                "I couldn't swap in \"Night\" because it is only 1.96 seconds long and that spot needs 2 seconds. I kept the old clip.",
            ),
            (
                Gone,
                "I can't change that clip because it was already taken out of the video.",
            ),
            (
                WouldNotPlay,
                "I left your video the way it was. Making that change would have stopped the video from playing.",
            ),
        ];
        for (refused, words) in told {
            assert_eq!(refused.to_string(), words);
        }
    }
}
