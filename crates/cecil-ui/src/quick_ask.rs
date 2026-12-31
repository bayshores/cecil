//! A question with answers to tap, over the message box: one row an answer, "You decide" as the last
//! one, and rows with a check box when the person may take several. A question that was answered
//! stands in the conversation as a box of its own, with "Change".

use std::sync::Arc;

use gpui::{Div, FontWeight, RenderImage, Role, SharedString, Window, div, prelude::*, px};

use crate::cinema::{self, ButtonSize};
use crate::decision::YOU_DECIDE;
use crate::drawer::DrawerEvent;
use crate::stage::{StageEvent, StageEventHandler};
use crate::state::{AnsweredQuestion, DecisionOption, DecisionPayload};
use crate::theme::CecilTheme;

const ROW_H: f32 = 64.0;
const RADIUS: f32 = 12.0;
const GAP: f32 = 8.0;
/// Between the edge of a row and its words, a check box, or its picture.
const WORDS_PAD: f32 = 16.0;
const PICTURE_PAD: f32 = 8.0;
const PICTURE: (f32, f32) = (85.0, 48.0);
const CHECK_BOX: f32 = 24.0;
const CHECK: &str = "M9.6 18.4 L3.6 12.4 L5.7 10.3 L9.6 14.2 L18.3 5.5 L20.4 7.6 Z";

/// One place per answer. The outer `None` is an answer without a clip.
pub type Pictures = [Option<Option<Arc<RenderImage>>>];

/// The question's own words and its answers.
pub fn render_answers(
    decision: &DecisionPayload,
    pictures: &Pictures,
    theme: &CecilTheme,
    on_event: &StageEventHandler,
) -> Div {
    let several = decision.quick.several;
    let pictures = if decision.quick.one_picture {
        &[]
    } else {
        pictures
    };
    let rows = decision.options.iter().enumerate().map(|(index, option)| {
        let picture = pictures.get(index).cloned().flatten();
        // Only a checked answer is lit at rest: one press answers, so nothing is chosen before it.
        let lit = several && decision.quick.picked.contains(&index);
        let plays = decision.quick.clips && index == decision.watched_index;
        let event = if several {
            StageEvent::ToggleAnswer(index)
        } else {
            StageEvent::PickDecisionOption(index)
        };
        let mark = several.then(|| check_box(lit, theme));
        let words = answer_words(option, theme);
        let has_picture = picture.is_some();
        let inner = row_inner()
            .pl(px(if has_picture { PICTURE_PAD } else { WORDS_PAD }))
            .children(picture.map(|picture| small_picture(&option.id, picture, plays, theme)))
            .children(mark)
            .child(words);
        let row = answer_row(
            format!("decision-answer-{index}"),
            option.title.clone(),
            lit,
            theme,
            on_event,
            event,
            inner,
        );
        // The one under the pointer plays on the big picture.
        let watch = on_event.clone();
        div()
            .id(SharedString::from(format!("answer-{index}")))
            .w_full()
            .when(has_picture, |el| {
                el.on_hover(move |over, _, _| {
                    if *over {
                        watch(StageEvent::WatchDecisionOption(index));
                    }
                })
            })
            .child(row)
    });
    let help = match (several, decision.quick.clips) {
        (true, _) => Some("Pick as many as you want."),
        (_, true) if !decision.quick.one_picture => Some("Mouse over to watch, click to pick one."),
        _ => None,
    };
    let end = if several {
        use_these(decision, theme, on_event).pt(px(GAP / 2.0))
    } else {
        let words = div().text_size(px(17.0)).line_height(px(22.0));
        let inner = row_inner()
            .pl(px(WORDS_PAD))
            .child(words.font_weight(FontWeight::SEMIBOLD).child(YOU_DECIDE));
        div().w_full().child(answer_row(
            "decision-your-call".to_string(),
            YOU_DECIDE.to_string(),
            false,
            theme,
            on_event,
            StageEvent::DecisionYourCall,
            inner,
        ))
    };
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(GAP))
        .children(help.map(|help| {
            div()
                .mt(px(-GAP))
                .pb(px(GAP / 2.0))
                .text_size(px(16.0))
                .line_height(px(23.0))
                .child(crate::reach::says(help))
        }))
        .children(rows)
        .child(end)
}

fn row_inner() -> Div {
    div()
        .w_full()
        .min_h(px(ROW_H))
        .pr(px(WORDS_PAD))
        .flex()
        .items_center()
        .gap(px(WORDS_PAD))
}

/// A row that lights up like a button; one press answers.
fn answer_row(
    id: String,
    spoken: String,
    lit: bool,
    theme: &CecilTheme,
    on_event: &StageEventHandler,
    event: StageEvent,
    inner: Div,
) -> impl IntoElement {
    let on_event = on_event.clone();
    let light = SharedString::from(format!("{id}-light"));
    let selector = id.clone();
    let row = div()
        .id(SharedString::from(id))
        .debug_selector(move || selector.clone())
        .role(Role::Button)
        .aria_label(spoken)
        .aria_selected(lit)
        .w_full()
        .flex_none()
        .min_h(px(ROW_H))
        .on_click(move |_, _, _| on_event(event.clone()));
    // Under the strength that throws light on the rows around it.
    let rest = if lit { 0.65 } else { 0.0 };
    let glow = cinema::rest_glow(theme);
    cinema::lit_box(light, row, RADIUS, glow, rest, theme, inner)
        .glass()
        .grows()
}

/// The answer, what it means when it says so, and whether it is the agent's own pick.
fn answer_words(option: &DecisionOption, theme: &CecilTheme) -> Div {
    let about = option.detail.trim();
    let words = div()
        .flex_1()
        .min_w(px(0.0))
        .py(px(10.0))
        .flex()
        .flex_col()
        .child(
            div()
                .text_size(px(17.0))
                .line_height(px(22.0))
                .font_weight(FontWeight::SEMIBOLD)
                .line_clamp(2)
                .child(option.title.clone()),
        )
        .children((!about.is_empty()).then(|| {
            div()
                .text_size(px(15.0))
                .line_height(px(20.0))
                .line_clamp(2)
                .child(about.to_string())
        }));
    div()
        .flex_1()
        .min_w(px(0.0))
        .flex()
        .items_center()
        .gap(px(GAP))
        .text_color(cinema::ink(theme))
        .child(words)
        .children(option.recommended.then(|| {
            div()
                .flex_shrink_0()
                .text_size(px(15.0))
                .line_height(px(20.0))
                .child("I'd pick this")
        }))
}

/// The small picture of an answer, with a ring while its clip `plays` on the big picture.
fn small_picture(
    answer: &str,
    picture: Option<Arc<RenderImage>>,
    plays: bool,
    theme: &CecilTheme,
) -> Div {
    let ink = cinema::ink(theme);
    let ring = crate::motion::tween_on(
        SharedString::from(format!("plays-{answer}")),
        plays,
        move |on| {
            div()
                .absolute()
                .inset(px(-3.0))
                .rounded(px(9.0))
                .border_2()
                .border_color(ink.opacity(on))
        },
    );
    div()
        .relative()
        .flex_shrink_0()
        .w(px(PICTURE.0))
        .h(px(PICTURE.1))
        .child(crate::motion::presence_keep(
            SharedString::from(format!("picture-{answer}")),
            picture,
            |picture, shown| {
                crate::timeline_paint::cover_picture(picture, 6.0)
                    .absolute()
                    .inset_0()
                    .opacity(shown)
            },
        ))
        .child(ring)
}

fn check_box(on: bool, theme: &CecilTheme) -> Div {
    let ink = cinema::ink(theme);
    let under = theme.bg0;
    div()
        .flex_shrink_0()
        .size(px(CHECK_BOX))
        .rounded(px(6.0))
        .bg(if on { ink } else { ink.opacity(0.12) })
        .flex()
        .items_center()
        .justify_center()
        .children(on.then(|| cinema::path_mark(CHECK, 16.0, under)))
}

/// "You decide" beside the button that sends the checked answers.
fn use_these(decision: &DecisionPayload, theme: &CecilTheme, on_event: &StageEventHandler) -> Div {
    let count = decision.quick.picked.len();
    let label = match count {
        0 => "Use these".to_string(),
        1 => "Use this one".to_string(),
        n => format!("Use these {n}"),
    };
    let press = |event: StageEvent| {
        let on_event = on_event.clone();
        move |_: &gpui::ClickEvent, _: &mut Window, _: &mut gpui::App| on_event(event.clone())
    };
    let half = |id: &'static str, button: cinema::Button| {
        div()
            .debug_selector(move || id.to_string())
            .flex_1()
            .min_w(px(0.0))
            .child(button.size(ButtonSize::Large).wide())
    };
    let leave = cinema::button("answers-your-call", YOU_DECIDE, theme)
        .on_click(press(StageEvent::DecisionYourCall));
    let send = cinema::button("answers-use", label, theme)
        .lit(if count == 0 { 0.0 } else { 0.65 })
        .disabled(count == 0)
        .on_click(press(StageEvent::UseAnswers));
    div()
        .w_full()
        .flex()
        .gap(px(GAP))
        .child(half("decision-your-call", leave))
        .child(half("decision-use-these", send))
}

/// A question the person answered, in the conversation: what was asked, their answer, "Change".
pub fn render_answered<F>(
    asked: &AnsweredQuestion,
    answer: &str,
    theme: &CecilTheme,
    on_event: F,
) -> Div
where
    F: Fn(DrawerEvent, &mut Window, &mut gpui::App) + 'static,
{
    let id = asked.id.clone();
    let change = asked.can_change.then(|| {
        cinema::button(
            SharedString::from(format!("answer-change-{id}")),
            "Change",
            theme,
        )
        .size(ButtonSize::Small)
        .spoken(format!("Change your answer to: {}", asked.question))
        .on_click(move |_, window, cx| on_event(DrawerEvent::ChangeAnswer(id.clone()), window, cx))
    });
    let change = change.map(|change| {
        div()
            .debug_selector(|| "chat-answer-change".into())
            .flex_shrink_0()
            .child(change)
    });
    div()
        .w_full()
        .min_h(px(ROW_H))
        .py(px(10.0))
        .pl(px(WORDS_PAD))
        .pr(px(GAP + 4.0))
        .rounded(px(RADIUS))
        .bg(theme.boxes.shade)
        .flex()
        .items_center()
        .gap(px(GAP))
        .text_color(cinema::ink(theme))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(px(15.0))
                        .line_height(px(20.0))
                        .child(crate::reach::says(asked.question.clone())),
                )
                .child(
                    div()
                        .text_size(px(17.0))
                        .line_height(px(23.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(crate::reach::says(answer.to_string())),
                ),
        )
        .children(change)
}
