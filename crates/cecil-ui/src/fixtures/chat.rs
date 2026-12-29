//! Made-up conversations: a change that was just made, a note about a spot, and a long answer.

use super::{coastline, say};
use crate::state::AppState;

const LONG: &str = "I made three versions of the coast. In the first one the camera stays high and \
the water moves slowly under it. In the second one it comes down to the waves and follows them to \
the beach.\n\nThe third one starts at the beach and rises until the whole bay is in the picture. \
It needs four more seconds, so the borders shot gets shorter. The song still ends on its last \
note, and the words stay up long enough to read twice.\n\nWhich one should I keep?";

/// `after-change`, `spot` or `long-answer`. The film stands still.
pub(super) fn fixture(name: &str) -> AppState {
    let mut s = coastline();
    s.playing = false;
    match name {
        "long-answer" => {
            say(&mut s, true, "show me a few ways to fly over the coast");
            say(&mut s, false, LONG);
        }
        "spot" => s.pointed_spot = Some((0.72, 0.4)),
        _ => {
            say(&mut s, true, "make the last title bigger");
            let note = s.chat_messages.len() - 1;
            s.chat_messages[note].project_rev = Some(s.project.rev);
            s.project.rev += 1;
            say(&mut s, false, "I made the last title bigger.");
        }
    }
    s
}
