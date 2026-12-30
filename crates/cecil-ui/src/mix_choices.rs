//! Two mixes of one song under the film, for the person to pick by ear: the film in small pictures,
//! and each mix as the wave that is heard, with what the agent changed over it. A press on a mix
//! plays it from where the other one was.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{Div, FontWeight, MouseButton, RenderImage, SharedString, div, prelude::*, px};

use crate::cinema::{self, ButtonSize};
use crate::reach::Reach;
use crate::stage::{FILM_SIDE, StageEvent, StageEventHandler};
use crate::state::{DecisionPayload, MixMark};
use crate::theme::CecilTheme;
use crate::timeline::song_rows::part_name;
use crate::timeline_paint::{EDGE_FADE, Mark, Place, Sheet, cover_picture};

/// The most a value of a wave covers: a bar each on a wide screen.
const BARS: usize = 400;
const PICTURES: usize = 14;
const GAP: f32 = 10.0;
/// A mix's name at the left, and its button at the right.
const NAME_W: f32 = 104.0;
const BUTTON_W: f32 = 132.0;
const LINE: f32 = 18.0;
/// Under this height the small pictures of the film are left out.
const LOW: f32 = 190.0;

/// What is heard and seen of a round, read once.
#[derive(Clone, Default)]
pub struct Heard {
    pub seconds: f64,
    /// The loudness of each mix, 0 to 1, evenly spaced.
    pub waves: Vec<Vec<f32>>,
    pub film: Vec<Arc<RenderImage>>,
}

impl Heard {
    /// Reads the clips of the mixes. Slow: never on the window's thread.
    pub fn read(clips: &[PathBuf]) -> Self {
        let sounds: Vec<_> = clips.iter().map(|clip| wave_of(clip)).collect();
        let loudest = (sounds.iter().flat_map(|(_, wave)| wave)).fold(0.001_f32, |a, b| a.max(*b));
        let first = clips.first();
        Self {
            seconds: sounds
                .iter()
                .map(|(seconds, _)| *seconds)
                .fold(0.0, f64::max),
            waves: (sounds.into_iter())
                .map(|(_, wave)| wave.into_iter().map(|level| level / loudest).collect())
                .collect(),
            film: first.map_or_else(Vec::new, |clip| {
                crate::choice_clips::pictures(clip, 160, PICTURES)
            }),
        }
    }
}

/// How long a clip's sound is, and how loud it is over its length.
fn wave_of(clip: &Path) -> (f64, Vec<f32>) {
    const RATE: u32 = 16_000;
    let Ok(Some(sound)) = cecil_audio::decode_media_sound(clip, RATE) else {
        return (0.0, Vec::new());
    };
    let step = (sound.left.len() / BARS).max(1);
    let loud = |part: &[f32]| (part.iter().map(|s| s * s).sum::<f32>() / part.len() as f32).sqrt();
    let seconds = sound.left.len() as f64 / f64::from(RATE);
    (seconds, sound.left.chunks(step).map(loud).collect())
}

/// What each mix changes, from the round's options: parts that change together are one mark.
/// Empty for a round that is not about two mixes.
pub fn marks_of(round: &serde_json::Value) -> Vec<Vec<MixMark>> {
    if round["kind"] != "sound" {
        return Vec::new();
    }
    let from = round["from"].as_f64().unwrap_or(0.0);
    let options = round["options"].as_array().into_iter().flatten();
    options
        .map(|option| {
            let mut found: Vec<(f64, String, Vec<&str>)> = Vec::new();
            for mark in option["marks"].as_array().into_iter().flatten() {
                let part = cecil_schema::SongPart::ALL
                    .into_iter()
                    .find(|part| mark["part"] == part.name());
                let (Some(part), Some(at)) = (part, mark["from"].as_f64()) else {
                    continue;
                };
                let how = mark["how"].as_str().unwrap_or("changed");
                let name = match part {
                    cecil_schema::SongPart::Other => "The rest",
                    part => part_name(part),
                };
                match found.iter_mut().find(|m| m.0 == at && m.1 == how) {
                    Some(together) => together.2.push(name),
                    None => found.push((at, how.to_string(), vec![name])),
                }
            }
            // A song that was cut up: what plays, by the part of the song it comes from.
            for mark in option["marks"].as_array().into_iter().flatten() {
                if let (Some(kind), Some(at)) = (mark["section"].as_str(), mark["from"].as_f64()) {
                    found.push((at, crate::state::song_stage::section_name(kind), Vec::new()));
                }
            }
            // What stops is said first: of two at one moment only the first may have room.
            let sounds = |how: &str| how != "off";
            found.sort_by(|a, b| a.0.total_cmp(&b.0).then(sounds(&a.1).cmp(&sounds(&b.1))));
            (found.into_iter())
                .map(|(at, how, parts)| MixMark {
                    at: (at - from).max(0.0),
                    words: match parts.as_slice() {
                        [] => how,
                        parts => format!("{} {how}", listed(parts)),
                    },
                })
                .collect()
        })
        .collect()
}

/// "Drums", "Drums and bass", "Drums, bass and singing".
fn listed(parts: &[&str]) -> String {
    let mut words: Vec<String> = parts.iter().map(|part| part.to_lowercase()).collect();
    if let Some(first) = parts.first() {
        words[0] = (*first).to_string();
    }
    let last = words.pop().unwrap_or_default();
    if words.is_empty() {
        last
    } else {
        format!("{} and {last}", words.join(", "))
    }
}

/// What is drawn; kept while it fades out.
#[derive(Clone)]
pub struct MixView {
    pub heard: Arc<Heard>,
    /// The second that is heard now.
    pub at: f64,
    pub playing: bool,
}

pub fn mixes(
    decision: &DecisionPayload,
    view: &MixView,
    theme: &CecilTheme,
    (w, h): (f32, f32),
    on_event: &StageEventHandler,
) -> Div {
    let ink = cinema::ink(theme);
    let narrow = w < 640.0;
    let left = if narrow { 84.0 } else { NAME_W };
    let wave_w = (w - 2.0 * FILM_SIDE - left - BUTTON_W - 3.0 * GAP).max(40.0);
    let wave_x = FILM_SIDE + GAP + left;
    let film_h = if h < LOW { 38.0 } else { 46.0 };
    let count = decision.options.len().max(1) as f32;
    let row_h = ((h - film_h - GAP * count) / count).clamp(48.0, 110.0);
    let share = (view.at / view.heard.seconds.max(0.1)).clamp(0.0, 1.0) as f32;

    let head = div()
        .h(px(film_h))
        .flex()
        .items_center()
        .child(crate::stage::play_button(
            "mix-play",
            view.playing,
            theme,
            Some(on_event),
        ));
    let film = film(view, theme, (wave_w, film_h), on_event)
        .absolute()
        .left(px(wave_x - FILM_SIDE))
        .top_0();
    let mut rows = div().relative().flex().flex_col().gap(px(GAP));
    rows = rows.child(head.child(film));
    for (index, option) in decision.options.iter().enumerate() {
        let on = index == decision.watched_index;
        let (watch, pick) = (on_event.clone(), on_event.clone());
        let none = Vec::new();
        let wave = view.heard.waves.get(index).unwrap_or(&none);
        let marks = decision.mixes.get(index).unwrap_or(const { &Vec::new() });
        let seconds = view.heard.seconds.max(0.1);
        let button = cinema::button(
            SharedString::from(format!("decision-pick-{index}")),
            option.pick_label.clone(),
            theme,
        )
        .size(ButtonSize::Medium)
        .wide()
        .lit(if on { 0.7 } else { 0.0 })
        .on_click(move |_, _, _| pick(StageEvent::PickDecisionOption(index)));
        let row = div()
            .id(SharedString::from(format!("decision-watch-{index}")))
            .debug_selector(|| format!("decision-watch-{index}"))
            .control(
                gpui::Role::RadioButton,
                format!("Play {}", option.title),
                theme,
            )
            .aria_selected(on)
            .cursor_pointer()
            .on_click(move |_, _, _| watch(StageEvent::WatchDecisionOption(index)))
            .relative()
            .h(px(row_h))
            .rounded(px(8.0))
            .bg(ink.opacity(0.05))
            .flex()
            .items_center()
            .gap(px(GAP))
            .px(px(GAP))
            .child(
                div()
                    .w(px(left - GAP))
                    .flex_shrink_0()
                    .text_size(px(16.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(option.title.clone()),
            )
            .child(
                div()
                    .relative()
                    .w(px(wave_w))
                    .h_full()
                    .flex_shrink_0()
                    .children(bars(wave, (wave_w, row_h), on.then_some(share), ink))
                    .children(words(marks, seconds, wave_w)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(button),
            )
            .child(crate::motion::tween_on(
                ("mix-watched", index),
                on,
                move |on| {
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(ink.opacity(0.6 * on))
                },
            ));
        rows = rows.child(row);
    }
    let line = div()
        .absolute()
        .top_0()
        .bottom_0()
        .left(px(wave_x - FILM_SIDE + share * wave_w - 1.0))
        .w(px(2.0))
        .bg(ink);
    rows.child(line)
}

/// The film from left to right; a press on it goes to that moment.
fn film(
    view: &MixView,
    theme: &CecilTheme,
    (w, h): (f32, f32),
    on_event: &StageEventHandler,
) -> gpui::Stateful<Div> {
    let on_event = on_event.clone();
    let place = std::rc::Rc::new(std::cell::Cell::new(0.0_f32));
    let measured = place.clone();
    let pictures = view
        .heard
        .film
        .iter()
        .map(|picture| cover_picture(picture.clone(), 3.0).flex_1().h_full());
    div()
        .id("mix-film")
        .control(gpui::Role::Slider, "Go to another moment", theme)
        .cursor_pointer()
        .w(px(w))
        .h(px(h))
        .flex()
        .gap(px(2.0))
        .children(pictures)
        .child(
            gpui::canvas(
                move |bounds, _, _| measured.set(f32::from(bounds.origin.x)),
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .on_click(move |event, _, _| {
            let share = (f32::from(event.position().x) - place.get()) / w.max(1.0);
            on_event(StageEvent::HearFrom(share.clamp(0.0, 1.0)));
        })
}

/// The wave of one mix, played up to `share`; the one that is not heard is faint.
fn bars(
    wave: &[f32],
    (w, h): (f32, f32),
    share: Option<f32>,
    ink: gpui::Hsla,
) -> Vec<gpui::AnyElement> {
    const STEP: f32 = 4.0;
    let count = (w / STEP).floor().max(1.0) as usize;
    let mut sheet = Sheet::default();
    let room = h - LINE - 10.0;
    for index in 0..count {
        let level = crate::sound_waves::bar_level(wave, index, count);
        let bar = (level * room).max(2.0);
        let played = share.is_some_and(|share| (index as f32) < share * count as f32);
        sheet.add(
            1.0,
            Mark::Box {
                place: Place::new(
                    index as f32 * STEP,
                    LINE + 4.0 + (room - bar) * 0.5,
                    2.0,
                    bar,
                ),
                radius: 1.0,
                fill: ink.opacity(match (share, played) {
                    (Some(_), true) => 1.0,
                    (Some(_), false) => 0.5,
                    _ => 0.3,
                }),
                line: None,
            },
        );
    }
    // The end of a song counts: the sheet's fade stands past it.
    sheet.draw(w + EDGE_FADE, h)
}

/// What the mix changes, each over its moment. One without room is left out.
fn words(marks: &[MixMark], seconds: f64, w: f32) -> Vec<Div> {
    let mut free = 0.0;
    let mut shown = Vec::new();
    for mark in marks {
        let x = ((mark.at / seconds) as f32 * w).max(0.0);
        let wide = mark.words.chars().count() as f32 * 7.4 + 12.0;
        if x < free || x + wide > w {
            continue;
        }
        free = x + wide;
        shown.push(
            div()
                .absolute()
                .left(px(x))
                .top(px(4.0))
                .h(px(LINE))
                .text_size(px(14.0))
                .line_height(px(LINE))
                .whitespace_nowrap()
                .child(mark.words.clone()),
        );
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_remix_says_what_changes_and_when() {
        let mark =
            |part: &str, how: &str, from: f64| json!({ "part": part, "how": how, "from": from });
        let marks = [
            mark("vocals", "quieter", 14.0),
            mark("drums", "off", 12.0),
            mark("bass", "off", 12.0),
            mark("drums", "louder", 20.0),
            mark("other", "off", 20.0),
        ];
        let round = json!({ "kind": "sound", "from": 8.0,
            "options": [{ "name": "Original" }, { "name": "Remix", "marks": marks }] });
        let mark = |at: f64, words: &str| MixMark {
            at,
            words: words.into(),
        };
        let remix = vec![
            mark(4.0, "Drums and bass off"),
            mark(6.0, "Singing quieter"),
            mark(12.0, "The rest off"),
            mark(12.0, "Drums louder"),
        ];
        assert_eq!(marks_of(&round), [vec![], remix]);
        let marks = [
            json!({ "section": "build", "from": 8.0 }),
            json!({ "section": "drop", "from": 20.0 }),
        ];
        let round = json!({ "kind": "sound", "from": 8.0, "options": [{ "marks": marks }] });
        assert_eq!(
            marks_of(&round),
            [vec![mark(0.0, "Build-up"), mark(12.0, "Drop")]]
        );
        assert!(marks_of(&json!({ "kind": "sketch", "options": [{}] })).is_empty());
    }
}
