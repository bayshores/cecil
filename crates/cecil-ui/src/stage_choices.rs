//! The choices under the film while the agent asks the person to pick one by eye: a name, its
//! picture and its Pick button each. A press on one plays it on the big picture.

use std::sync::Arc;

use gpui::{Div, FontWeight, RenderImage, SharedString, div, prelude::*, px};

use crate::cinema::{self, ButtonSize};
use crate::mix_choices::MixView;
use crate::reach::Reach;
use crate::stage::{FILM_SIDE, StageEvent, StageEventHandler};
use crate::state::DecisionPayload;
use crate::theme::{CecilTheme, hexa};

const GAP: f32 = 16.0;
const RADIUS: f32 = 8.0;
/// Over and under the row of choices.
const PAD: (f32, f32) = (14.0, 16.0);
/// The question's line, while the side panel does not ask it.
const ASK_H: f32 = 48.0;
const NAME_LINE: f32 = 21.0;
/// A choice this wide has its button beside its name, not under it.
const BESIDE_W: f32 = 220.0;
const BUTTON: (f32, f32) = (84.0, 38.0);

/// What is drawn; kept while it fades out.
#[derive(Clone)]
pub struct ChoiceParts {
    pub decision: DecisionPayload,
    /// One place per choice. The outer `None` is a choice that has no clip at all.
    pub pictures: Vec<Option<Option<Arc<RenderImage>>>>,
    /// Where two mixes of a song are, for a pick by ear.
    pub mix: MixView,
    /// The side panel is shut or too low, so the question is asked here.
    pub ask_here: bool,
}

/// Width and height of a choice's picture in an area of `(w, h)` with `count` choices, whole
/// (16:9) unless the area is too low for that.
fn picture_size((w, h): (f32, f32), count: usize, ask_here: bool) -> (f32, f32) {
    let count = count.max(1) as f32;
    let width = ((w - 2.0 * FILM_SIDE - GAP * (count - 1.0)) / count).clamp(60.0, 420.0);
    let words = if width >= BESIDE_W {
        2.0 * NAME_LINE
    } else {
        NAME_LINE + 8.0 + BUTTON.1
    };
    let ask = if ask_here { ASK_H } else { 0.0 };
    let room = h - PAD.0 - PAD.1 - ask - 10.0 - words;
    (width, (width * 9.0 / 16.0).min(room).max(40.0))
}

pub fn choices(
    parts: &ChoiceParts,
    theme: &CecilTheme,
    (w, h): (f32, f32),
    t: f32,
    on_event: &StageEventHandler,
) -> Div {
    let ink = cinema::ink(theme);
    let decision = &parts.decision;
    let watched = decision.watched_index;
    let (pic_w, pic_h) = picture_size((w, h), decision.options.len(), parts.ask_here);
    let beside = pic_w >= BESIDE_W;
    let mut row = div().flex().gap(px(GAP));
    for (index, option) in decision.options.iter().enumerate() {
        let picture = parts.pictures.get(index).cloned().flatten();
        let has_clip = picture.is_some();
        let (watch, pick) = (on_event.clone(), on_event.clone());
        let label = if option.pick_label.trim().is_empty() {
            format!("Pick {}", option.letter)
        } else {
            option.pick_label.clone()
        };
        let film = picture.map(|picture| {
            div()
                .id(SharedString::from(format!("decision-watch-{index}")))
                .debug_selector(|| format!("decision-watch-{index}"))
                .control(
                    gpui::Role::RadioButton,
                    format!("Play {}", option.title),
                    theme,
                )
                .aria_selected(index == watched)
                .cursor_pointer()
                .on_click(move |_, _, _| watch(StageEvent::WatchDecisionOption(index)))
                .relative()
                .flex_shrink_0()
                .w(px(pic_w))
                .h(px(pic_h))
                .rounded(px(RADIUS))
                .bg(hexa(0x00000052))
                .child(crate::motion::presence_keep(
                    ("choice-picture", index),
                    picture,
                    |picture, shown| {
                        crate::timeline_paint::cover_picture(picture, RADIUS)
                            .absolute()
                            .inset_0()
                            .opacity(shown)
                    },
                ))
                .child(crate::motion::tween_on(
                    ("choice-watched", index),
                    index == watched,
                    move |on| {
                        div()
                            .absolute()
                            .inset(px(-2.0))
                            .rounded(px(RADIUS + 2.0))
                            .border_2()
                            .border_color(ink.opacity(on))
                    },
                ))
        });
        let name = div()
            .min_w(px(0.0))
            .map(|name| if beside { name.flex_1() } else { name.w_full() })
            .text_size(px(16.0))
            .line_height(px(NAME_LINE))
            .font_weight(FontWeight::SEMIBOLD)
            .overflow_hidden()
            .text_ellipsis()
            .line_clamp(if beside { 2 } else { 1 })
            .child(option.title.clone());
        // Nothing was made to look at: its words say what it is.
        let about = (!has_clip).then(|| {
            div()
                .h(px(pic_h))
                .overflow_hidden()
                .text_size(px(15.0))
                .line_height(px(21.0))
                .child(option.detail.clone())
        });
        // The button of the one that plays is the lit one.
        let button = cinema::button(
            SharedString::from(format!("decision-pick-{index}")),
            label,
            theme,
        )
        .size(ButtonSize::Medium)
        .wide()
        .lit(if index == watched { 0.7 } else { 0.0 })
        .spoken(format!("Pick {}, {}", option.letter, option.title))
        .on_click(move |_, _, _| pick(StageEvent::PickDecisionOption(index)));
        let button = div()
            .flex_shrink_0()
            .w(if beside { px(BUTTON.0) } else { px(pic_w) })
            .child(button);
        let words = div().w_full().flex().gap(px(8.0));
        let words = if beside {
            words.items_center().h(px(2.0 * NAME_LINE))
        } else {
            words.flex_col()
        };
        row = row.child(
            div()
                .w(px(pic_w))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .children(film)
                .children(about)
                .child(words.child(name).child(button)),
        );
    }
    div()
        .absolute()
        .left_0()
        .bottom_0()
        .w(px(w))
        .h(px(h))
        .px(px(FILM_SIDE))
        .pt(px(PAD.0))
        .opacity(t)
        .occlude()
        .text_color(ink)
        .when(parts.ask_here, |el| {
            el.child(
                div()
                    .h(px(ASK_H))
                    .pb(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(16.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(20.0))
                            .line_height(px(26.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(crate::reach::says(decision.question.clone())),
                    )
                    .child(
                        div()
                            .w(px(270.0))
                            .flex_shrink_0()
                            .child(crate::decision::ways_out(decision, theme, on_event)),
                    ),
            )
        })
        .child(if decision.mixes.is_empty() {
            row
        } else {
            let ask = if parts.ask_here { ASK_H } else { 0.0 };
            let room = (w, h - PAD.0 - PAD.1 - ask);
            crate::mix_choices::mixes(decision, &parts.mix, theme, room, on_event)
        })
}

#[cfg(test)]
mod tests {
    use super::{FILM_SIDE, GAP, picture_size};

    #[test]
    fn three_choices_stand_side_by_side_in_every_window() {
        // The room under the film in the usual window, in a high one, and in a small one.
        for (area, ask_here) in [
            ((855.0, 200.0), false),
            ((1120.0, 340.0), false),
            ((540.0, 250.0), true),
        ] {
            let (w, h) = picture_size(area, 3, ask_here);
            let all = w * 3.0 + 2.0 * GAP + 2.0 * FILM_SIDE;
            assert!((all - area.0).abs() < 0.5, "{area:?}: {all}");
            assert!(h > 80.0 && w / h > 1.77, "{area:?}: {w} x {h}");
        }
    }
}
