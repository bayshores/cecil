//! What a change looks like: moments of the video before it and after it. The chat shows the one
//! that changed the most, and a video somebody comes back to shows a few.

use cecil_render_gpu::GpuCompositor;
use cecil_render_gpu::ffmpeg_pipe::RgbaFrameBuffer;
use cecil_render_gpu::look::changed_pixels;
use cecil_schema::{Document, LayerType};
use cecil_store::MediaLibrary;

use crate::look::{draw_small, shot_picture_key};
use crate::stage_media::StageMedia;
use crate::timeline_edit::layer_time_span;

/// Longest side of each picture: sharp at the width the chat shows it.
const EDGE: u32 = 400;
/// Most moments drawn to find the one that changed the most.
const TRIES: usize = 3;
/// The same for the pictures of all that changed while the person was gone, and how many are kept.
const AWAY_TRIES: usize = 6;
pub const AWAY_SHOWN: usize = 3;
/// A smaller share of changed pixels cannot be seen in a small picture.
const LEAST_SHARE: f64 = 0.004;

/// One moment of a scene, in the newer version.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChangedMoment {
    /// Index into the newer `document.scenes`.
    pub scene_index: usize,
    /// Seconds from the start of that scene.
    pub time_secs: f64,
}

/// The moment that changed the most, before and after.
pub struct ChangePictures {
    pub moment: ChangedMoment,
    pub before: RgbaFrameBuffer,
    pub after: RgbaFrameBuffer,
}

/// How much of a change is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeShown {
    /// The one moment that changed the most.
    TheMost,
    /// A few moments, in the order of the video.
    AFew,
}

impl ChangeShown {
    /// None when nothing in the picture changed.
    pub(crate) fn draw(
        self,
        library: &MediaLibrary,
        versions: (&Document, &Document),
        compositor: &mut Option<GpuCompositor>,
    ) -> Vec<ChangePictures> {
        match self {
            Self::TheMost => (draw_change(library, versions, compositor))
                .into_iter()
                .collect(),
            Self::AFew => draw_away(library, versions, compositor),
        }
    }
}

/// The moments that look different now, at the middle of each layer that changed. Nothing is
/// drawn for it. A scene that was empty or not there has no "before" to show.
pub fn changed_moments(before: &Document, after: &Document) -> Vec<(usize, ChangedMoment)> {
    spread_moments(before, after, TRIES)
}

/// At most `most` of them, spread over all that changed.
fn spread_moments(before: &Document, after: &Document, most: usize) -> Vec<(usize, ChangedMoment)> {
    let mut found: Vec<(usize, ChangedMoment)> = Vec::new();
    for (scene_index, scene) in after.scenes.iter().enumerate() {
        let Some(was_index) = before.scenes.iter().position(|was| was.id == scene.id) else {
            continue;
        };
        let was = &before.scenes[was_index];
        if was.layers.is_empty() || was == scene {
            continue;
        }
        let new = (scene.layers.iter()).filter(|layer| !was.layers.contains(layer));
        let gone = (was.layers.iter())
            .filter(|layer| !scene.layers.iter().any(|kept| kept.id == layer.id));
        let mut times: Vec<f64> = new
            .chain(gone)
            .filter(|layer| layer.layer_type != LayerType::Audio)
            .map(|layer| {
                let (start, end) = layer_time_span(layer, scene.duration);
                ((start + end) / 2.0).clamp(0.0, (scene.duration - 0.05).max(0.0))
            })
            .collect();
        times.sort_by(f64::total_cmp);
        times.dedup_by(|a, b| (*a - *b).abs() < 0.2);
        found.extend(times.into_iter().map(|time_secs| {
            let moment = ChangedMoment {
                scene_index,
                time_secs,
            };
            (was_index, moment)
        }));
    }
    found.retain(|(was_index, now)| {
        let old = shot_picture_key(before, *was_index, now.time_secs);
        old.is_some() && old != shot_picture_key(after, now.scene_index, now.time_secs)
    });
    // A big change has many moments.
    let step = found.len().div_ceil(most).max(1);
    found.into_iter().step_by(step).collect()
}

/// Draws the moment that changed the most. `None` when nothing in the picture changed.
fn draw_change(
    library: &MediaLibrary,
    (before, after): (&Document, &Document),
    compositor: &mut Option<GpuCompositor>,
) -> Option<ChangePictures> {
    let moments = changed_moments(before, after);
    let drawn = draw_moments(library, (before, after), &moments, compositor);
    let (_, pictures) = drawn.into_iter().max_by_key(|(changed, _)| *changed)?;
    Some(pictures)
}

/// Draws the few moments that changed the most, in the order of the video.
fn draw_away(
    library: &MediaLibrary,
    (before, after): (&Document, &Document),
    compositor: &mut Option<GpuCompositor>,
) -> Vec<ChangePictures> {
    let moments = spread_moments(before, after, AWAY_TRIES);
    let mut drawn = draw_moments(library, (before, after), &moments, compositor);
    drawn.sort_by_key(|(changed, _)| std::cmp::Reverse(*changed));
    drawn.truncate(AWAY_SHOWN);
    let mut shown: Vec<_> = drawn.into_iter().map(|(_, pictures)| pictures).collect();
    shown.sort_by(|a, b| {
        let place = |pictures: &ChangePictures| pictures.moment;
        let (a, b) = (place(a), place(b));
        (a.scene_index.cmp(&b.scene_index)).then(a.time_secs.total_cmp(&b.time_secs))
    });
    shown
}

/// Both pictures of each moment that can be seen to have changed, and how many pixels did.
fn draw_moments(
    library: &MediaLibrary,
    (before, after): (&Document, &Document),
    moments: &[(usize, ChangedMoment)],
    compositor: &mut Option<GpuCompositor>,
) -> Vec<(usize, ChangePictures)> {
    if moments.is_empty() {
        return Vec::new();
    }
    let mut draw = |doc: &Document, places: Vec<(usize, f64)>| {
        let media = StageMedia::new(library);
        if let Some(kept) = compositor.as_mut() {
            media.prepare(kept, doc);
        }
        (places.into_iter())
            .map(|(scene, time)| draw_small(&media, compositor, doc, (scene, time), EDGE))
            .collect::<Vec<_>>()
    };
    let at = |index: fn(&(usize, ChangedMoment)) -> usize| {
        (moments.iter())
            .map(|m| (index(m), m.1.time_secs))
            .collect()
    };
    let old = draw(before, at(|(was, _)| *was));
    let new = draw(after, at(|(_, now)| now.scene_index));
    (moments.iter().zip(old).zip(new))
        .filter_map(|(((_, moment), old), new)| {
            let (before, after) = (old?, new?);
            let changed = changed_pixels(&before, &after);
            let all = f64::from(after.width) * f64::from(after.height);
            let pictures = ChangePictures {
                moment: *moment,
                before,
                after,
            };
            (changed as f64 >= all * LEAST_SHARE).then_some((changed, pictures))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_shows_the_moment_that_looks_different() {
        let mut before = cecil_schema::create_document();
        before.scenes[0].duration = 6.0;
        let empty = before.clone();
        let mut title = cecil_schema::create_layer(LayerType::Text);
        title.text = "One".to_string();
        before.scenes[0].layers.push(title);

        let mut after = before.clone();
        after.scenes[0].layers[0].font_size *= 2.0;
        let found = changed_moments(&before, &after);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].0, found[0].1.scene_index), (0, 0));

        // A new name and a new sound cannot be seen, and a first version has no "before".
        let mut same = before.clone();
        same.scenes[0].layers[0].name = "Headline".to_string();
        let sound = cecil_schema::create_layer(LayerType::Audio);
        same.scenes[0].layers.push(sound);
        assert!(changed_moments(&before, &same).is_empty());
        assert!(changed_moments(&empty, &before).is_empty());

        let root = std::env::temp_dir().join(format!("cecil-change-{}", uuid::Uuid::new_v4()));
        let library = MediaLibrary::open(root.join("media")).expect("library");
        let drawn = draw_change(&library, (&before, &after), &mut None).expect("it can be seen");
        assert_eq!(drawn.before.width, EDGE);
        assert!(changed_pixels(&drawn.before, &drawn.after) > 0);

        // Whoever was gone sees a few of the moments, in the order of the video.
        let titles = |size: f64| {
            let mut doc = after.clone();
            doc.scenes = (0..5)
                .map(|at| {
                    let mut scene = after.scenes[0].clone();
                    scene.id = format!("s{at}");
                    scene.layers[0].font_size = size * f64::from(at + 1);
                    scene
                })
                .collect();
            doc
        };
        let away = draw_away(&library, (&titles(20.0), &titles(40.0)), &mut None);
        assert_eq!(away.len(), AWAY_SHOWN);
        assert!(away.is_sorted_by_key(|pictures| pictures.moment.scene_index));
        assert!(draw_away(&library, (&after, &after), &mut None).is_empty());
        let _ = std::fs::remove_dir_all(root);
    }
}
