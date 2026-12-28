//! What stands under the film while the person decides about the storyboard: the buttons for the
//! picked shot, and the shot's versions in the place of the timeline's lanes.

use std::sync::Arc;

use gpui::{Div, FontWeight, Hsla, RenderImage, SharedString, div, prelude::*, px};

use crate::cinema::{self, ButtonSize, button};
use crate::motion::mix;
use crate::reach::Reach;
use crate::stage::{StageEvent, StageEventHandler};
use crate::state::{BoardMoment, BoardVersion, BoardView};
use crate::theme::CecilTheme;

/// What the person does with the storyboard's picked shot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoardEvent {
    RemoveShot,
    OpenVersions,
    /// Put the version on the big picture into the film. The one that is in it stays.
    UseVersion,
}

/// The buttons for the picked shot, none once the question is answered. A new look in a video is only looked at: it has none.
pub(crate) fn board_buttons(
    board: Option<&BoardView>,
    (tight, bare): (bool, bool),
    theme: &CecilTheme,
    on_event: Option<&StageEventHandler>,
) -> Div {
    let pill = |id: &'static str, label: SharedString, event: BoardEvent| {
        let on_event = on_event.cloned();
        button(id, label, theme)
            .size(if bare {
                ButtonSize::Small
            } else {
                ButtonSize::Medium
            })
            .on_click(move |_, _, _| {
                if let Some(handler) = &on_event {
                    handler(StageEvent::Board(event.clone()));
                }
            })
    };
    let row = div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(if tight { 4.0 } else { 8.0 }));
    let Some(board) = board.filter(|board| board.moment == BoardMoment::Storyboard) else {
        return row;
    };
    if let Some(version) = board.watched() {
        // The first version is the one in the film: there is nothing to change.
        let here = board.open.as_ref().is_some_and(|open| open.watched == 0);
        let word = if here { "Keep" } else { "Use" };
        let label = format!("{word} version {}", version.letter);
        return row.child(
            pill("board-use-version", label.into(), BoardEvent::UseVersion)
                .width(if bare { 116.0 } else { 132.0 })
                .lit(0.6)
                .spoken(format!(
                    "{word} version {}, {}",
                    version.letter, version.name
                )),
        );
    }
    let (remove, others) = if tight {
        ("Remove", "Versions")
    } else {
        ("Remove shot", "Other versions")
    };
    row.child(
        pill("board-remove-shot", remove.into(), BoardEvent::RemoveShot)
            .disabled(board.versions.len() < 2)
            .spoken("Remove shot"),
    )
    .child(
        pill("board-versions", others.into(), BoardEvent::OpenVersions)
            .disabled(!board.picked_has_versions())
            .spoken("Other versions"),
    )
}

/// The most a card is wide, and the room between two.
const CARD_W: f32 = 276.0;
const CARD_GAP: f32 = 8.0;
const CARD_ROUND: f32 = 6.0;

/// The versions of a shot, side by side.
#[derive(Clone)]
pub(crate) struct VersionCards {
    pub versions: Vec<BoardVersion>,
    /// A picture of each version, once it is made.
    pub pictures: Vec<Option<Arc<RenderImage>>>,
    pub watched: usize,
    /// How wide one second-long still is for its height.
    pub aspect: f32,
    /// The fill at rest, and of the one that plays.
    pub fills: (Hsla, Hsla),
}

/// How wide `count` cards are in a row `room` wide, one of them and all together.
pub(crate) fn cards_width(room: f32, count: usize) -> (f32, f32) {
    let n = count.max(1) as f32;
    let gaps = CARD_GAP * (n - 1.0);
    let one = ((room - gaps) / n).min(CARD_W).floor();
    (one, one * n + gaps)
}

/// The cards in a row `room` wide and `height` high. A press puts a version on the big picture.
pub(crate) fn version_cards(
    cards: VersionCards,
    (room, height): (f32, f32),
    theme: &CecilTheme,
    on_watch: impl Fn(usize, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
) -> Div {
    let ink = cinema::ink(theme);
    let (card_w, _) = cards_width(room, cards.versions.len());
    // In a narrow window the names need the room more than the pictures do.
    let narrow = card_w < 240.0;
    let most = card_w * if narrow { 0.4 } else { 0.52 };
    let picture_w = (height * cards.aspect).min(most).round();
    let name_h = if narrow { 51.0 } else { 34.0 };
    let (rest, lit) = cards.fills;
    let mut row = div().flex().flex_row().gap(px(CARD_GAP));
    for (index, version) in cards.versions.into_iter().enumerate() {
        let picture = cards.pictures.get(index).cloned().flatten();
        let watched = index == cards.watched;
        let on_watch = on_watch.clone();
        let words = div()
            .absolute()
            .left(px(picture_w + 12.0))
            .right(px(8.0))
            .top_0()
            .bottom_0()
            .flex()
            .flex_col()
            .justify_center()
            .overflow_hidden()
            .child(
                div()
                    .text_size(px(20.0))
                    .line_height(px(23.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(version.letter.to_string()),
            )
            .child(
                div()
                    .text_size(px(14.0))
                    .line_height(px(17.0))
                    .max_h(px(name_h))
                    .overflow_hidden()
                    .font_weight(FontWeight::MEDIUM)
                    .child(version.name.clone()),
            );
        row = row.child(
            div()
                .id(SharedString::from(format!("board-version-{index}")))
                .debug_selector(|| format!("board-version-{index}"))
                .control(
                    gpui::Role::RadioButton,
                    format!("Version {}, {}", version.letter, version.name),
                    theme,
                )
                .aria_selected(watched)
                .relative()
                .w(px(card_w))
                .h(px(height))
                .rounded(px(CARD_ROUND))
                .overflow_hidden()
                // The timeline is under it: a press here must not move the playhead.
                .occlude()
                .cursor_pointer()
                .text_color(ink)
                .child(crate::motion::tween_on(
                    ("board-version-lit", index),
                    watched,
                    move |t| {
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(CARD_ROUND))
                            .bg(mix(rest, lit, t))
                    },
                ))
                .child(crate::components::control_wash(CARD_ROUND, false, theme))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .w(px(picture_w))
                        .h(px(height))
                        .child(crate::motion::presence_keep(
                            ("board-version-picture", index),
                            picture,
                            |picture, t| {
                                crate::timeline_paint::cover_picture(picture, CARD_ROUND)
                                    .size_full()
                                    .opacity(t)
                            },
                        )),
                )
                .child(words)
                .on_click(move |_, window, cx| on_watch(index, window, cx)),
        );
    }
    row
}

#[cfg(test)]
mod tests {
    use super::cards_width;

    #[test]
    fn three_versions_stand_side_by_side_in_every_window() {
        assert_eq!(cards_width(1248.0, 3), (276.0, 844.0));
        let (one, all) = cards_width(608.0, 3);
        assert!(one > 190.0 && all <= 608.0);
    }
}
