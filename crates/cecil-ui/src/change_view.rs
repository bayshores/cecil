//! What the agent's last change did, under its reply: the same moment before and after, and a
//! button that plays it. The pictures are made once for each pair of versions, in the background
//! (`cecil_agent::change_pictures`), and only the newest pair is held.

use std::cell::RefCell;
use std::sync::Arc;

use cecil_agent::change_pictures::{ChangePictures, ChangedMoment};
use gpui::{App, Div, FontWeight, ObjectFit, RenderImage, Window, div, img, prelude::*, px};

use crate::cinema::{ButtonSize, button, ink};
use crate::drawer::DrawerEvent;
use crate::state::AppState;
use crate::theme::CecilTheme;

/// The two versions a pair of pictures shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeAsk {
    pub project_id: String,
    pub before_rev: u64,
    pub after_rev: u64,
}

/// A pair of pictures, ready to draw.
#[derive(Clone, Debug)]
pub struct ChangePair {
    pub moment: ChangedMoment,
    pub before: Arc<RenderImage>,
    pub after: Arc<RenderImage>,
}

impl ChangePair {
    /// Builds the images; call it off the window's thread.
    pub(crate) fn from_pictures(made: ChangePictures) -> Option<Self> {
        let image = |frame: &cecil_render_gpu::ffmpeg_pipe::RgbaFrameBuffer| {
            crate::shell::rgba_to_render_image(frame.width, frame.height, &frame.data)
        };
        Some(Self {
            moment: made.moment,
            before: image(&made.before)?,
            after: image(&made.after)?,
        })
    }
}

#[derive(Default)]
struct Held {
    asked: Option<ChangeAsk>,
    /// `None` while it is made, and when the change cannot be seen.
    pair: Option<ChangePair>,
}

thread_local! {
    static HELD: RefCell<Held> = RefCell::default();
}

/// The versions to compare and the reply they belong to: the person's newest message changed the
/// video, and the agent is done with it.
fn change_of(state: &AppState) -> Option<(ChangeAsk, &str)> {
    if state.any_agent_working() || state.decision.is_some() || state.shows_storyboard_film() {
        return None;
    }
    let asked = state
        .chat_messages
        .iter()
        .rposition(|msg| msg.is_user && msg.project_rev.is_some())?;
    let before_rev = state.chat_messages[asked].project_rev?;
    let reply = state.chat_messages[asked..]
        .iter()
        .rfind(|msg| !msg.is_user && !msg.is_about_frame)?;
    (before_rev > 0 && before_rev < state.project.rev).then(|| {
        let ask = ChangeAsk {
            project_id: state.project.id.clone(),
            before_rev,
            after_rev: state.project.rev,
        };
        (ask, reply.id.as_str())
    })
}

/// The pair to make now, once: the window hands it to the bridge.
pub(crate) fn next_ask(state: &AppState) -> Option<ChangeAsk> {
    let (ask, _) = change_of(state)?;
    HELD.with_borrow_mut(|held| {
        (held.asked.as_ref() != Some(&ask)).then(|| {
            held.asked = Some(ask.clone());
            ask
        })
    })
}

/// Keeps a pair that was made, unless the video went on since. The pair it replaces, or the late
/// one, comes back so the window can free it.
pub(crate) fn keep(ask: &ChangeAsk, pair: Option<ChangePair>) -> Option<ChangePair> {
    HELD.with_borrow_mut(|held| {
        if held.asked.as_ref() == Some(ask) {
            std::mem::replace(&mut held.pair, pair)
        } else {
            pair
        }
    })
}

/// The pair under the reply `msg_id`.
fn pair_under(state: &AppState, msg_id: &str) -> Option<ChangePair> {
    let (ask, reply) = change_of(state)?;
    if reply != msg_id {
        return None;
    }
    let held = HELD.with_borrow(|held| {
        let current = held.asked.as_ref() == Some(&ask);
        held.pair.clone().filter(|_| current)
    });
    held.or_else(crate::fixtures::fixture_change)
}

/// The two pictures under the reply `msg_id`, when it is the one that changed the video.
pub(crate) fn render_change<F>(
    state: &AppState,
    msg_id: &str,
    theme: &CecilTheme,
    on_event: F,
) -> Option<Div>
where
    F: Fn(DrawerEvent, &mut Window, &mut App) + 'static,
{
    let pair = pair_under(state, msg_id)?;
    let ink = ink(theme);
    // A tall video gets a tall box, no higher than a square.
    let (w, h) = (state.project.width.max(1), state.project.height.max(1));
    let share = (h as f32 / w as f32).min(1.0);
    let picture = |word: &'static str, image: Arc<RenderImage>| {
        div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                img(image)
                    .w_full()
                    .h(px(176.0 * share))
                    .rounded(px(8.0))
                    .object_fit(ObjectFit::Cover),
            )
            .child(
                div()
                    .pl(px(4.0))
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink)
                    .child(crate::reach::says(word)),
            )
    };
    let moment = pair.moment;
    let watch = button("chat-watch-change", "Watch this part", theme)
        .size(ButtonSize::Small)
        .on_click(move |_, window, cx| on_event(DrawerEvent::WatchChange(moment), window, cx));
    let pictures = div()
        .w_full()
        .flex()
        .flex_row()
        .gap(px(8.0))
        .child(picture("Before", pair.before))
        .child(picture("After", pair.after));
    Some(
        div()
            .w_full()
            .pb(px(12.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(pictures)
            .child(div().flex().child(watch)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_shown_once_the_agent_is_done_and_only_for_the_newest_note() {
        let mut state = AppState::demo_populated();
        (state.crew, state.decision, state.board) = (Vec::new(), None, None);
        state.voice = Default::default();
        state.project.rev = 9;
        state.chat_messages.truncate(2);
        let reply = state.chat_messages[1].id.clone();
        let (ask, under) = change_of(&state).expect("the note changed the video");
        assert_eq!((ask.before_rev, ask.after_rev), (1, 9));
        assert_eq!(under, reply);

        assert_eq!(next_ask(&state), Some(ask.clone()));
        assert_eq!(next_ask(&state), None, "each pair is made once");
        let late = ChangeAsk {
            after_rev: 8,
            ..ask
        };
        assert!(keep(&late, None).is_none() && pair_under(&state, &reply).is_none());

        state.voice.working = true;
        assert_eq!(change_of(&state), None, "still at work");
        state.voice.working = false;
        state.project.rev = 1;
        assert_eq!(change_of(&state), None, "nothing was saved");
    }
}
