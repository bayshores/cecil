//! What each mod made: the pictures of the Mods panel. Every one is a real result of its mod
//! (`assets/mods/CREDITS.md`), so a person sees what they get before they install it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use gpui::{
    App, Corners, Div, FontWeight, Hsla, Pixels, RenderImage, SharedString, Window, canvas, div,
    prelude::*, px,
};

use crate::settings_faces::drawing;
use crate::theme::{hex, hexa};
use crate::tool_browser::{decoded, paint_cover};

/// The ground of what is not a picture. It is dark in both themes, as the pictures are.
const WELL: u32 = 0x070a0e;
const WAVE: u32 = 0xdbe7f4;
const WORDS: u32 = 0xffffff;
/// The size every measure below was drawn for.
const DRAWN: (f32, f32) = (804.0, 402.0);
/// Room for the Done button at the upper right.
const DONE_W: f32 = 128.0;

/// A picture that ships with the app.
pub(crate) struct Shot {
    name: &'static str,
    file: &'static [u8],
}

impl Shot {
    pub(crate) const fn new(name: &'static str, file: &'static [u8]) -> Self {
        Self { name, file }
    }
}

/// Two calm pictures for things that stand on one: hills over the clouds, and a dark forest.
pub(crate) fn grounds() -> [Option<&'static Shot>; 2] {
    let made = |key| example(key).map(|one| &one.made);
    let hills = match made("painter") {
        Some(Made::Change(_, after)) => Some(after),
        _ => None,
    };
    let forest = match made("search") {
        Some(Made::Found(_, found)) => Some(&found[2].1),
        _ => None,
    };
    [hills, forest]
}

macro_rules! shot {
    ($name:literal) => {
        Shot {
            name: $name,
            file: include_bytes!(concat!("../assets/mods/", $name, ".jpg")),
        }
    };
}

/// What a mod made.
enum Made {
    /// The same moment before and after.
    Change(Shot, Shot),
    One(Shot),
    /// The words that were looked for, and what was found with its time in the video.
    Found(&'static str, [(&'static str, Shot); 4]),
    /// Sounds with the names it gave them.
    Named([(&'static str, &'static str); 4]),
    /// The parts of a song: name, sound, how loud it is set, and the words for that.
    Parts([(&'static str, &'static str, f32, &'static str); 4]),
}

struct Example {
    key: &'static str,
    made: Made,
    /// The small picture in the list, where `made` has no small form of its own.
    small: Option<Shot>,
}

static EXAMPLES: [Example; 7] = [
    Example {
        key: "drawn",
        made: Made::Change(shot!("drawn-before"), shot!("drawn-after")),
        small: Some(shot!("thumb-drawn")),
    },
    Example {
        key: "point",
        made: Made::One(shot!("point")),
        small: Some(shot!("thumb-point")),
    },
    Example {
        key: "painter",
        made: Made::Change(shot!("painter-before"), shot!("painter-after")),
        small: Some(shot!("thumb-painter")),
    },
    Example {
        key: "depth",
        made: Made::One(shot!("depth")),
        small: Some(shot!("thumb-depth")),
    },
    Example {
        key: "search",
        made: Made::Found(
            "a small dog",
            [
                ("0:12", shot!("search-1")),
                ("0:19", shot!("search-2")),
                ("4:42", shot!("search-3")),
                ("0:05", shot!("search-4")),
            ],
        ),
        small: Some(shot!("thumb-search")),
    },
    Example {
        key: "sounds",
        made: Made::Named([
            ("Explosion", "explosion"),
            ("Laser zap", "laser"),
            ("8-bit power up", "power-up"),
            ("UI click", "click"),
        ]),
        small: None,
    },
    Example {
        key: "song-parts",
        made: Made::Parts([
            ("Drums", "drums", 1.0, "Louder"),
            ("Bass", "bass", 0.6, "Same"),
            ("Voice", "voice", 0.0, "Off"),
            ("The rest", "rest", 0.45, "Quieter"),
        ]),
        small: None,
    },
];

fn example(key: &str) -> Option<&'static Example> {
    EXAMPLES.iter().find(|one| one.key == key)
}

/// How loud each sound is along the way, from 0 to 1.
static WAVES: LazyLock<HashMap<String, Vec<f32>>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../assets/mods/waves.json")).unwrap_or_default()
});

/// Pictures kept in memory: the five small ones, and the large ones of the mod on screen and of
/// the one it takes over from (25 MB at most).
const KEPT: usize = 12;

thread_local! {
    /// By name, the one painted last at the end.
    static PICTURES: RefCell<Vec<(&'static str, Arc<RenderImage>)>> = const { RefCell::new(Vec::new()) };
}

fn picture(shot: &Shot, window: &mut Window, cx: &mut App) -> Option<Arc<RenderImage>> {
    let kept = PICTURES.with_borrow_mut(|kept| {
        let at = kept.iter().position(|(name, _)| *name == shot.name)?;
        let one = kept.remove(at);
        kept.push(one.clone());
        Some(one.1)
    });
    if kept.is_some() {
        return kept;
    }
    let picture = decoded(shot.file)?;
    let old = PICTURES.with_borrow_mut(|kept| {
        kept.push((shot.name, picture.clone()));
        (kept.len() > KEPT).then(|| kept.remove(0).1)
    });
    if let Some(old) = old {
        cx.drop_image(old, Some(window));
    }
    Some(picture)
}

/// The picture filling its `relative` parent and cut to it.
pub(crate) fn cover(shot: &'static Shot, corners: Corners<Pixels>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            if let Some(picture) = picture(shot, window, cx) {
                paint_cover(bounds, corners, picture, 0, window);
            }
        },
    )
    .absolute()
    .inset_0()
}

/// A sound as bars, `loud` times its height. A sound that is off keeps its shape, dimmed.
fn wave(sound: &'static str, loud: f32, h: f32, fewer: usize) -> impl IntoElement {
    let off = loud <= 0.0;
    let fill: Hsla = hex(WAVE).opacity(if off { 0.22 } else { 1.0 });
    let tall = if off { 0.7 } else { loud };
    drawing(h, move |pen| {
        let Some(levels) = WAVES.get(sound) else {
            return;
        };
        let bars: Vec<f32> = (levels.chunks(fewer))
            .map(|part| part.iter().copied().fold(0.0, f32::max))
            .collect();
        let step = pen.w / bars.len().max(1) as f32;
        for (i, level) in bars.into_iter().enumerate() {
            let bar = (level * tall * h).max(1.5);
            let place = (
                i as f32 * step,
                (h - bar) / 2.0,
                (step * 0.56).max(1.0),
                bar,
            );
            pen.block(place, 0.0, fill);
        }
    })
}

fn at(x: f32, y: f32, w: f32, h: f32) -> Div {
    div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h))
}

fn words(text: &'static str, size: f32) -> Div {
    div()
        .text_size(px(size))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(hex(WORDS))
        .whitespace_nowrap()
        .child(crate::reach::says(text))
}

/// A word on a picture, on its own dark ground at the lower left.
fn tag(text: &'static str, inset: f32) -> Div {
    div()
        .absolute()
        .left(px(inset))
        .bottom(px(inset))
        .h(px(30.0))
        .px(px(11.0))
        .flex()
        .items_center()
        .rounded(px(10.0))
        .bg(hexa(0x070a0ed9))
        .child(words(text, 15.0))
}

/// What the mod made, `w` by `h`, with its upper right corner as round as the panel's.
pub(crate) fn large(key: &str, (w, h): (f32, f32), corner: f32) -> Div {
    let ground = div()
        .absolute()
        .inset_0()
        .rounded_tr(px(corner))
        .bg(hex(WELL));
    let Some(one) = example(key) else {
        return ground;
    };
    let square = Corners::all(px(0.0));
    let round = Corners {
        top_right: px(corner),
        ..square
    };
    // Words and gaps shrink with the picture.
    let s = (w / DRAWN.0).min(h / DRAWN.1).clamp(0.5, 1.0);
    match &one.made {
        Made::One(shot) => ground.child(cover(shot, round)),
        Made::Change(before, after) => {
            let half = (w - 2.0) / 2.0;
            ground
                .child(
                    at(0.0, 0.0, half, h)
                        .child(cover(before, square))
                        .child(tag("Before", 20.0 * s)),
                )
                .child(
                    at(half + 2.0, 0.0, half, h)
                        .child(cover(after, round))
                        .child(tag("After", 20.0 * s)),
                )
        }
        Made::Found(asked, found) => {
            const GAP: f32 = 12.0;
            let (side, top) = (36.0 * s, 30.0 * s);
            let box_h = (52.0 * s).max(36.0);
            let card_w = (w - 2.0 * side - GAP) / 2.0;
            let first = top + box_h + 18.0 * s;
            let card_h = (h - first - top - GAP) / 2.0;
            let field = at(side, top, card_w.min(w - side - DONE_W), box_h)
                .px(px(20.0 * s))
                .flex()
                .items_center()
                .rounded(px(16.0 * s))
                .bg(hexa(0xffffff1f))
                .child(words(asked, (22.0 * s).max(15.0)));
            ground
                .child(field)
                .children(found.iter().enumerate().map(|(i, (time, shot))| {
                    let x = side + (i % 2) as f32 * (card_w + GAP);
                    let y = first + (i / 2) as f32 * (card_h + GAP);
                    at(x, y, card_w, card_h)
                        .child(cover(shot, Corners::all(px(12.0))))
                        .child(tag(time, 10.0 * s))
                }))
        }
        Made::Named(sounds) => {
            let x = 0.314 * w;
            lanes(
                ground,
                h,
                s,
                sounds.iter().map(|(name, sound)| {
                    (
                        *name,
                        wave(sound, 1.0, 76.0 * s, 1).into_any_element(),
                        (x, w - DONE_W - x),
                        None,
                    )
                }),
            )
        }
        Made::Parts(parts) => {
            let x = 0.2 * w;
            // The words for how loud it is stand between the sound and Done.
            let level_x = w - DONE_W - 70.0;
            lanes(
                ground,
                h,
                s,
                parts.iter().map(|(name, sound, loud, level)| {
                    (
                        *name,
                        wave(sound, *loud, 76.0 * s, 1).into_any_element(),
                        (x, level_x - 26.0 * s - x),
                        Some((level_x, *level)),
                    )
                }),
            )
        }
    }
}

type Lane = (
    &'static str,
    gpui::AnyElement,
    (f32, f32),
    Option<(f32, &'static str)>,
);

/// Four sounds under each other: a name, the sound at its place and width, and a word after it.
fn lanes(ground: Div, h: f32, s: f32, all: impl Iterator<Item = Lane>) -> Div {
    let lane_h = (h - 2.0 * 29.0 * s) / 4.0;
    ground.children(
        all.enumerate()
            .map(|(i, (name, sound, (x, sound_w), after))| {
                let middle = |x: f32| {
                    div()
                        .absolute()
                        .left(px(x))
                        .top_0()
                        .h_full()
                        .flex()
                        .items_center()
                };
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(29.0 * s + i as f32 * lane_h))
                    .h(px(lane_h))
                    .child(middle(36.0 * s).child(words(name, (25.0 * s).max(14.0))))
                    .child(middle(x).w(px(sound_w)).child(sound))
                    .children(
                        after.map(|(x, word)| middle(x).child(words(word, (20.0 * s).max(14.0)))),
                    )
            }),
    )
}

/// The same in the list.
pub(crate) fn small(key: &str, (w, h): (f32, f32)) -> Div {
    const RADIUS: f32 = 9.0;
    let ground = div()
        .relative()
        .flex_shrink_0()
        .w(px(w))
        .h(px(h))
        .rounded(px(RADIUS))
        .bg(hex(WELL));
    let Some(one) = example(key) else {
        return ground;
    };
    if let Some(shot) = &one.small {
        return ground.child(cover(shot, Corners::all(px(RADIUS))));
    }
    let bars = |sound, y: f32, tall: f32, fewer| {
        at(0.1 * w, y * h, 0.8 * w, tall * h).child(wave(sound, 1.0, tall * h, fewer))
    };
    match &one.made {
        Made::Named(sounds) => ground.child(bars(sounds[0].1, 0.15, 0.7, 3)),
        Made::Parts(parts) => ground
            .child(bars(parts[0].1, 0.1, 0.38, 5))
            .child(bars(parts[3].1, 0.54, 0.35, 5)),
        _ => ground,
    }
}

/// What a screen reader says for the large picture.
pub(crate) fn spoken(key: &str) -> SharedString {
    match example(key).map(|one| &one.made) {
        Some(Made::Change(..)) => "A shot before and after".into(),
        Some(Made::Found(asked, _)) => format!("Four moments found for: {asked}").into(),
        Some(Made::Named(_)) => "Four sounds with their names".into(),
        Some(Made::Parts(_)) => "A song in four parts, each with its own volume".into(),
        Some(Made::One(_)) | None => "A picture made with this mod".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mod_shows_what_it_made() {
        let nothing = std::env::temp_dir().join("cecil-without-mods");
        let config = cecil_agent::types::ServiceConfig::new(nothing);
        for one in cecil_agent::mods::list(&config) {
            let shown = example(one.key).unwrap_or_else(|| panic!("{} has no picture", one.key));
            let shots: Vec<&Shot> = match &shown.made {
                Made::Change(a, b) => vec![a, b],
                Made::One(a) => vec![a],
                Made::Found(_, found) => found.iter().map(|(_, shot)| shot).collect(),
                Made::Named(all) => {
                    assert!(all.iter().all(|(_, sound)| WAVES.contains_key(*sound)));
                    Vec::new()
                }
                Made::Parts(all) => {
                    assert!(all.iter().all(|(_, sound, ..)| WAVES.contains_key(*sound)));
                    Vec::new()
                }
            };
            for shot in shots.into_iter().chain(&shown.small) {
                assert!(decoded(shot.file).is_some(), "{}", shot.name);
            }
        }
    }
}
