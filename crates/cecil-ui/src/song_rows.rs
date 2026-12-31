//! The music row opened into the song's four parts: what is heard of each, and why the agent
//! changed it. A press on a part's name plays that part alone, a drag along a row points at a
//! stretch of it for a message. What the shell does with a press is in `shell_song.rs`.

use std::collections::BTreeMap;

use cecil_audio_plan::remix_song::{Cut, cuts_of};
use cecil_schema::{Layer, Scene, SongPart};
use gpui::{AnyElement, App, MouseButton, SharedString, Window, canvas, div, prelude::*, px};
use serde::{Deserialize, Serialize};

use super::{
    Rows, SIDE, Shades, TimelineEvent, TimelineFrame, Track, block_marks, dragged_range, outline,
    plain, sound::wave_marks,
};
use crate::cinema;
use crate::reach::Reach;
use crate::sound_waves::PeaksCache;
use crate::state::AppState;
use crate::timeline_paint::{Place, Sheet};

/// The room the names of the parts take at the left.
const NAME_W: f32 = 78.0;
const ACTIONS_H: f32 = 40.0;

/// The timeline's row sizes with lower last steps: four parts and the shots fit a small window.
pub(super) fn density() -> [(f32, f32, f32, f32, f32); 5] {
    let mut steps = super::layout::DENSITY;
    steps[3] = (42.0, 20.0, 22.0, 4.0, 2.0);
    steps[4] = (36.0, 20.0, 19.0, 3.0, 2.0);
    steps
}

/// The timeline's height with room for the shots, all four parts and the agents at work.
pub fn room_needed(agents: usize) -> f32 {
    let (film, lane, part, group, between) = density()[4];
    let agents = match agents {
        0 => 0.0,
        n => n as f32 * (lane + between) - between + group,
    };
    super::RULER_H + agents + film + group + 4.0 * part + 3.0 * between + super::FOOT_H
}

/// What the open video's song shows in the timeline.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SongView {
    /// The person opened or closed the parts. `None`: they are open once a part was changed.
    pub open: Option<bool>,
    pub marks: Vec<SongMark>,
    /// The part the pointed range is about.
    pub pointed: Option<SongPart>,
    /// Only this part is heard.
    pub alone: Option<SongPart>,
    /// The song plays as recorded until this second.
    pub original_until: Option<f64>,
    /// Until then it plays this file instead: the remix as it was before the last message.
    pub before: Option<String>,
    /// What the pointed range is about, when it was pointed at on the big picture.
    #[serde(default)]
    pub about: Option<SongAbout>,
    /// The song while the agent cuts it up, or the person looks at how it was cut.
    #[serde(default)]
    pub stage: Option<crate::state::song_stage::SongStage>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum SongAbout {
    /// These pieces of the remix.
    Pieces {
        ids: Vec<String>,
        parts: Vec<SongPart>,
    },
    /// The range is in seconds of the recording, not of the video.
    Original,
}

impl SongView {
    /// The part, or the song, a message on the pointed range is about.
    pub fn about_name(&self) -> Option<&'static str> {
        match (&self.about, self.pointed) {
            (Some(SongAbout::Original), _) => Some("Original"),
            (Some(SongAbout::Pieces { parts, .. }), _) => Some(match parts[..] {
                [part] => part_name(part),
                _ => "Song",
            }),
            (None, part) => part.map(part_name),
        }
    }

    fn points_at(&self, part: SongPart) -> bool {
        match &self.about {
            Some(SongAbout::Pieces { parts, .. }) => parts.contains(&part),
            Some(SongAbout::Original) => false,
            None => self.pointed == Some(part),
        }
    }
}

/// A stretch where the agent changed one part, and its reason.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SongMark {
    pub part: SongPart,
    pub start: f64,
    pub end: f64,
    pub why: String,
    /// Nothing of the part is heard.
    pub off: bool,
    /// The cut is from a remix: the seconds of the whole piece it belongs to.
    #[serde(default)]
    pub piece: Option<(f64, f64)>,
}

pub fn part_name(part: SongPart) -> &'static str {
    match part {
        SongPart::Drums => "Drums",
        SongPart::Bass => "Bass",
        SongPart::Vocals => "Singing",
        SongPart::Other => "Other",
    }
}

/// The song has parts to show: a video with music, not a storyboard.
pub fn can_open(state: &AppState) -> bool {
    state.board.is_none() && !state.lanes.music_ids.is_empty() && state.timeline_ready()
}

pub fn shown(state: &AppState) -> bool {
    can_open(state) && state.song.open.unwrap_or(!state.song.marks.is_empty())
}

/// The name a part's peaks are kept under.
pub fn part_source(src: &str, part: SongPart) -> String {
    format!("{src}#{}", part.name())
}

fn wave_key(layer: &str, part: SongPart) -> String {
    format!("{layer}#{}", part.name())
}

/// Each music layer's wave per part, for the parts whose peaks are kept.
pub fn waves_for(
    scene: &Scene,
    music_ids: &[String],
    cache: &PeaksCache,
) -> BTreeMap<String, Vec<f32>> {
    let songs = (scene.layers.iter()).filter(|layer| music_ids.contains(&layer.id));
    songs
        .flat_map(|layer| SongPart::ALL.map(|part| (layer, part)))
        .filter_map(|(layer, part)| {
            let peaks = cache.peaks(&part_source(&layer.src, part))?;
            let wave = crate::sound_waves::part_wave(layer, part, scene.duration, peaks);
            Some((wave_key(&layer.id, part), wave))
        })
        .collect()
}

/// The cuts of the remix `layer` plays, in the scene's seconds. Cuts of one piece that go on in one
/// another are one.
fn cuts_for(layer: &Layer, scene_duration: f64) -> Vec<SongMark> {
    let range = cecil_anim::media_playback_range(layer, scene_duration);
    let (Some(remix), Some(range)) = (&layer.remix, range.filter(|range| !range.remapped)) else {
        return Vec::new();
    };
    // Only what the layer plays of a span of the remix.
    let shown = |from: f64, to: f64| {
        let at = |time: f64| (range.start + time - range.offset).clamp(range.start, range.end);
        (at(from), at(to))
    };
    let mut marks: Vec<SongMark> = Vec::new();
    for part in SongPart::ALL {
        let mut last: Option<Cut> = None;
        for cut in cuts_of(remix, part).into_iter().filter(|cut| !cut.tops) {
            let (start, end) = shown(cut.at, cut.end());
            let goes_on = last.is_some_and(|last| last.piece == cut.piece && last.joins(&cut));
            last = Some(cut);
            if end - start < 1e-3 {
                continue;
            }
            match marks.last_mut() {
                Some(mark) if goes_on && mark.part == part => mark.end = end,
                _ => {
                    let piece = &remix.pieces[cut.piece];
                    marks.push(SongMark {
                        part,
                        start,
                        end,
                        why: piece.why.clone(),
                        off: false,
                        piece: Some(shown(piece.at, piece.at + piece.seconds)),
                    });
                }
            }
        }
    }
    marks
}

/// What the agent changed in the scene's song.
pub fn marks_for(scene: &Scene, music_ids: &[String]) -> Vec<SongMark> {
    let mixed = |layer: &&Layer| music_ids.contains(&layer.id);
    let mut marks: Vec<SongMark> = (scene.layers.iter().filter(mixed))
        .flat_map(|layer| cuts_for(layer, scene.duration))
        .collect();
    let mixes = (scene.layers.iter().filter(mixed))
        .map(cecil_audio_plan::mix_song::song_mixes)
        .find(|mixes| !mixes.is_empty())
        .unwrap_or_default();
    marks.extend((mixes.into_iter()).map(|mix| {
        SongMark {
            part: mix.part,
            start: mix.from(),
            end: mix.to(),
            off: mix.points[1..mix.points.len() - 1]
                .iter()
                .all(|p| p.1 == 0.0),
            why: mix.why,
            piece: None,
        }
    }));
    marks
}

/// A press on a row that is still held.
#[derive(Clone, Copy)]
struct PartPress {
    part: SongPart,
    x: f32,
    secs: f64,
    dragged: bool,
}

thread_local! {
    static PRESS: std::cell::Cell<Option<PartPress>> = const { std::cell::Cell::new(None) };
}

/// Draws the four rows from `y` on, each `height` high, and gives where they end.
pub(super) fn draw<F>(
    rows: &mut Rows,
    (mut y, height, gap): (f32, f32, f32),
    track: Track,
    playhead_x: f32,
    frame: TimelineFrame<'_>,
    on_event: F,
) -> f32
where
    F: Fn(TimelineEvent, &mut Window, &mut App) + Clone + 'static,
{
    let (state, theme) = (frame.state, frame.theme);
    let shades = Shades::of(theme);
    let left = SIDE + NAME_W + 8.0;
    let mut names: Vec<AnyElement> = Vec::new();
    let mut actions = None;
    for part in SongPart::ALL {
        let heard = state.song.alone.is_none_or(|alone| alone == part);
        let mut own = Sheet::default();
        let marks: Vec<&SongMark> = state.song.marks.iter().filter(|m| m.part == part).collect();
        for layer in (state.layers.iter()).filter(|l| state.lanes.music_ids.contains(&l.id)) {
            let (Some(wave), Some((x, w))) = (
                state.lanes.waves.get(&wave_key(&layer.id, part)),
                track.span(layer.start_secs, layer.end_secs),
            ) else {
                continue;
            };
            let place = Place::new(x, y, (w - 2.0).max(3.0), height);
            // The wave leaves room for the names of the parts and for the reasons.
            let covered = |x: f32| {
                let secs = track.start + f64::from(x / track.px_per_sec());
                x < left
                    || (marks.iter())
                        .filter(|m| m.piece.is_none())
                        .any(|m| secs >= m.start && secs < m.end && x < words_end(m, track, left))
            };
            wave_marks(
                &mut own, wave, place, track, playhead_x, shades.ink, covered,
            );
        }
        rows.sheet.join(own, if heard { 1.0 } else { 0.3 });
        rows.hits.push(catcher(
            part,
            Place::new(0.0, y, track.width, height),
            track,
            on_event.clone(),
        ));

        for (index, mark) in marks.iter().enumerate() {
            let Some((x, w)) = track.span(mark.start, mark.end) else {
                continue;
            };
            let start = x.max(left);
            let place = Place::new(start, y, x + w - start - 2.0, height);
            if place.w < 3.0 {
                continue;
            }
            rows.sheet.add(1.0, plain(place, 6.0, shades.rest));
            // A cut of a remix shows its wave; a press on it tells the reason.
            let shown = if mark.piece.is_some() { "" } else { &mark.why };
            let words = Place::new(start, y, words_end(mark, track, left) - start, height);
            let clear = gpui::transparent_black();
            let words_only = Shades {
                rest: clear,
                here: clear,
                ..shades
            };
            block_marks(&mut rows.sheet, words, shown, 0.0, words_only);
            let range = mark.piece.unwrap_or((mark.start, mark.end));
            let on_press = on_event.clone();
            let on_key = on_event.clone();
            let point = move |on: &F, window: &mut Window, cx: &mut App| {
                let (start, end) = range;
                on(TimelineEvent::PointPart { part, start, end }, window, cx);
                on(TimelineEvent::WriteAboutRange, window, cx);
            };
            let point_by_key = point;
            let why: SharedString = mark.why.clone().into();
            rows.hits.push(
                super::over(place)
                    .id(SharedString::from(format!("song-{}-{index}", part.name())))
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label(format!("{}: {why}", part_name(part)))
                    .also_by_key(move |window, cx| point_by_key(&on_key, window, cx))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        point(&on_press, window, cx);
                        cx.stop_propagation();
                    })
                    .into_any_element(),
            );
        }

        if let (true, Some((from, to))) = (state.song.points_at(part), state.pointed_range)
            && let Some((x, w)) = track.span(from, to)
        {
            let start = x.max(left);
            let place = Place::new(start, y, (x + w - start - 2.0).max(3.0), height);
            rows.sheet.add(1.0, plain(place, 6.0, shades.rest));
            rows.sheet.add(1.0, outline(place, 6.0, 1.0, shades.ink));
            let mut here = marks.iter().filter(|m| m.start < to && m.end > from);
            let mixed = here.clone().find(|m| m.piece.is_none());
            // A stretch the person drew over several pieces has no one reason.
            let piece = here.find(|m| m.piece == Some((from, to)));
            // The big picture tells the reason of what was picked there.
            if state.song.about.is_none() {
                actions = (mixed.or(piece)).map(|mark| (x + w * 0.5, y, *mark));
            }
        }

        let on_name = on_event.clone();
        let alone = state.song.alone == Some(part);
        let spoken = if alone {
            "Hear the whole song"
        } else {
            "Hear only this part"
        };
        names.push(
            div()
                .id(part.name())
                .absolute()
                .left(px(SIDE))
                .top(px(y))
                .w(px(NAME_W))
                .h(px(height))
                .rounded(px(height * 0.5))
                .bg(if alone { shades.here } else { shades.rest })
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(px(13.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(shades.ink)
                .control(
                    gpui::Role::Button,
                    format!("{}: {spoken}", part_name(part)),
                    theme,
                )
                .child(crate::components::control_wash(height * 0.5, alone, theme))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    on_name(TimelineEvent::HearAlone(part), window, cx);
                })
                .child(part_name(part))
                .into_any_element(),
        );
        y += height + gap;
    }
    rows.hits.extend(names);
    rows.over = actions.map(|(middle, y, mark)| match mark.piece {
        Some(_) => piece_reason(middle, y, &mark.why, frame),
        None => change_actions(middle, y, frame, on_event),
    });
    y
}

/// Where the reason of a change ends in its box: a part that is still heard shows its wave after it.
fn words_end(mark: &SongMark, track: Track, left: f32) -> f32 {
    const LETTER: f32 = 7.0;
    let (start, end) = (track.x(mark.start).max(left), track.x(mark.end));
    if mark.off {
        return end;
    }
    let words = mark.why.chars().count() as f32 * LETTER + 20.0;
    end.min(start + words.min((end - start) * 0.6))
}

/// Over a picked change: hear the song without it, or take it out.
fn change_actions<F>(middle: f32, y: f32, frame: TimelineFrame<'_>, on_event: F) -> AnyElement
where
    F: Fn(TimelineEvent, &mut Window, &mut App) + Clone + 'static,
{
    const WIDTH: f32 = 250.0;
    let action = |id: &'static str, words: &'static str, event: TimelineEvent| {
        let on_event = on_event.clone();
        cinema::button(id, words, frame.theme)
            .size(cinema::ButtonSize::Small)
            .on_click(move |_, window, cx| on_event(event.clone(), window, cx))
    };
    let left = (middle - WIDTH * 0.5).clamp(SIDE, (frame.width - WIDTH - SIDE).max(SIDE));
    super::liquid_chip(frame.theme)
        .id("song-change")
        .absolute()
        .left(px(left))
        .top(px(super::RULER_H + (y - ACTIONS_H - 2.0).max(0.0)))
        .h(px(ACTIONS_H))
        .px(px(5.0))
        .flex()
        .items_center()
        .gap(px(4.0))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(action(
            "song-hear",
            "Hear original",
            TimelineEvent::HearOriginal,
        ))
        .child(action(
            "song-put-back",
            "Put original back",
            TimelineEvent::PutOriginalBack,
        ))
        .into_any_element()
}

/// Over a picked piece of a remix: why it is there.
fn piece_reason(middle: f32, y: f32, why: &str, frame: TimelineFrame<'_>) -> AnyElement {
    const LETTER: f32 = 7.2;
    let most = (frame.width - 2.0 * SIDE).max(0.0);
    let width = (why.chars().count() as f32 * LETTER + 28.0).min(most);
    let left = (middle - width * 0.5).clamp(SIDE, (frame.width - width - SIDE).max(SIDE));
    super::liquid_chip(frame.theme)
        .id("song-piece")
        .absolute()
        .left(px(left))
        .top(px(super::RULER_H + (y - ACTIONS_H - 2.0).max(0.0)))
        .w(px(width))
        .h(px(ACTIONS_H))
        .px(px(14.0))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(13.0))
        .text_color(Shades::of(frame.theme).ink)
        .child(div().truncate().child(SharedString::from(why.to_string())))
        .into_any_element()
}

/// A row: a click moves the playhead there, a drag points at a stretch of the part.
fn catcher<F>(part: SongPart, place: Place, track: Track, on_event: F) -> AnyElement
where
    F: Fn(TimelineEvent, &mut Window, &mut App) + Clone + 'static,
{
    let slot: super::PlaceSlot = std::rc::Rc::default();
    let at = slot.clone();
    let on_press = on_event.clone();
    let follow = canvas(
        move |bounds, _, _| slot.set(bounds),
        move |bounds, (), window, _| {
            let held = move || {
                PRESS
                    .with(|press| press.get())
                    .filter(|press| press.part == part)
            };
            if held().is_none() {
                return;
            }
            let on_drag = on_event.clone();
            window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, phase, window, cx| {
                let (Some(press), true) = (held(), phase.bubble()) else {
                    return;
                };
                let secs = track.time_at(ev.position.x, bounds);
                if let Some((start, end)) =
                    dragged_range((press.x, press.secs), f32::from(ev.position.x), secs)
                {
                    PRESS.with(|slot| {
                        slot.set(Some(PartPress {
                            dragged: true,
                            ..press
                        }))
                    });
                    on_drag(TimelineEvent::PointPart { part, start, end }, window, cx);
                }
            });
            let on_up = on_event.clone();
            window.on_mouse_event(move |_: &gpui::MouseUpEvent, phase, window, cx| {
                let (Some(press), true) = (held(), phase.bubble()) else {
                    return;
                };
                PRESS.with(|slot| slot.set(None));
                on_up(
                    if press.dragged {
                        TimelineEvent::WriteAboutRange
                    } else {
                        TimelineEvent::SeekTo(press.secs)
                    },
                    window,
                    cx,
                );
                window.refresh();
            });
        },
    )
    .absolute()
    .inset_0();
    super::over(place)
        .id(SharedString::from(format!("song-row-{}", part.name())))
        // reach: allow (the ruler moves the playhead by key; a change is a button of its own)
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
            let (x, secs) = (
                f32::from(ev.position.x),
                track.time_at(ev.position.x, at.get()),
            );
            PRESS.with(|slot| {
                slot.set(Some(PartPress {
                    part,
                    x,
                    secs,
                    dragged: false,
                }))
            });
            on_press(TimelineEvent::ClearRange, window, cx);
            window.refresh();
            cx.stop_propagation();
        })
        .child(follow)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cecil_audio_plan::mix_song::apply_mix_song;
    use cecil_schema::LayerType;

    #[test]
    fn a_change_of_the_song_shows_its_part_its_seconds_and_why() {
        let mut layer = cecil_schema::create_layer_with_id(LayerType::Audio, "song");
        layer.src = "/api/media/song.mp3".into();
        layer.media_duration = 20.0;
        let mut document = cecil_schema::create_document();
        document.scenes[0].layers = vec![layer];
        document.scenes[0].duration = 20.0;
        let op = serde_json::json!({ "sceneId": document.scenes[0].id, "from": 4, "to": 8,
            "lanes": { "vocals": 0, "drums": 0.4 }, "why": "Off while they talk" });
        apply_mix_song(&mut document, &serde_json::from_value(op).unwrap()).unwrap();
        let scene = &document.scenes[0];
        let marks = marks_for(scene, &["song".to_string()]);
        let told: Vec<_> = marks
            .iter()
            .map(|m| (m.part, m.off, m.why.as_str()))
            .collect();
        let why = "Off while they talk";
        assert_eq!(
            told,
            [(SongPart::Drums, false, why), (SongPart::Vocals, true, why)]
        );
        assert!((marks[1].start - 3.97).abs() < 0.001 && marks[1].end == 8.0);

        // The drawn wave is what is heard: flat where the part is off, lower where it is quieter.
        let mut cache = PeaksCache::default();
        let peaks = cecil_audio::AudioPeaksSidecar {
            version: cecil_audio::AUDIO_PEAK_VERSION,
            available: true,
            reason: None,
            duration: 20.0,
            seconds_per_peak: 0.01,
            peaks: vec![1.0; 2000],
            largest: None,
        };
        for part in SongPart::ALL {
            let source = part_source("/api/media/song.mp3", part);
            cache.put(
                source,
                Some(std::sync::Arc::new(peaks.clone())),
                Vec::new(),
                1,
            );
        }
        let waves = waves_for(scene, &["song".to_string()], &cache);
        let at = |part: SongPart, secs: f64| waves[&wave_key("song", part)][(secs / 0.05) as usize];
        assert_eq!(
            [2.0, 6.0, 10.0].map(|t| at(SongPart::Vocals, t)),
            [1.0, 0.0, 1.0]
        );
        assert!((at(SongPart::Drums, 6.0) - 0.4).abs() < 1e-3);
        assert_eq!(at(SongPart::Bass, 6.0), 1.0);
    }

    #[test]
    fn every_cut_of_a_remix_is_a_box_with_the_reason_of_its_piece() {
        use cecil_audio_plan::remix_song::{SaidPiece, lay};
        let mut remix = cecil_schema::SongRemix {
            song_seconds: 80.0,
            beat: 0.5,
            ..Default::default()
        };
        let said: Vec<SaidPiece> = serde_json::from_value(serde_json::json!([
            { "from": 5, "bars": 4, "why": "The hook first" },
            { "from": 5, "at": 2, "bars": 1, "parts": "drums", "hits": [[1, 1, 2], [9, 1, 2]],
              "why": "A stumble" }
        ]))
        .unwrap();
        lay(&mut remix, &said).unwrap();
        let mut layer = cecil_schema::create_layer_with_id(LayerType::Audio, "song");
        layer.src = "/api/media/remix.flac".into();
        // The video starts the song at 1 s and is over before its last bar.
        (layer.media_start, layer.media_duration) = (1.0, 6.0);
        layer.media_source_duration = 8.0;
        layer.remix = Some(Box::new(remix));
        let mut scene = cecil_schema::create_document().scenes.remove(0);
        (scene.layers, scene.duration) = (vec![layer], 7.0);
        let marks = marks_for(&scene, &["song".to_string()]);
        let told = |part| -> Vec<_> {
            let of = marks.iter().filter(move |m| m.part == part);
            of.map(|m| (m.start, m.end, m.why.as_str())).collect()
        };
        assert_eq!(told(SongPart::Bass), [(1.0, 7.0, "The hook first")]);
        let (hook, stumble) = ("The hook first", "A stumble");
        assert_eq!(
            told(SongPart::Drums),
            [
                (1.0, 3.0, hook),
                (3.0, 3.25, stumble),
                (4.0, 4.25, stumble),
                (5.0, 7.0, hook)
            ]
        );
        assert_eq!(marks[1].piece, Some((3.0, 5.0)));
    }
}
