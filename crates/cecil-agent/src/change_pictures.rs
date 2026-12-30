//! What a change looks like: one moment of the video before it and after it, for the chat.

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

/// The moments that look different now, at the middle of each layer that changed. Nothing is
/// drawn for it. A scene that was empty or not there has no "before" to show.
pub fn changed_moments(before: &Document, after: &Document) -> Vec<(usize, ChangedMoment)> {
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
    // A big change has many moments: these are spread over all of them.
    let step = found.len().div_ceil(TRIES).max(1);
    found.into_iter().step_by(step).collect()
}

/// Draws the moment that changed the most. `None` when nothing in the picture changed.
pub(crate) fn draw_change(
    library: &MediaLibrary,
    before: &Document,
    after: &Document,
    compositor: &mut Option<GpuCompositor>,
) -> Option<ChangePictures> {
    let moments = changed_moments(before, after);
    if moments.is_empty() {
        return None;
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
    let (changed, moment, before, after) = (moments.iter().zip(old).zip(new))
        .filter_map(|(((_, moment), old), new)| {
            let (old, new) = (old?, new?);
            Some((changed_pixels(&old, &new), *moment, old, new))
        })
        .max_by_key(|(changed, ..)| *changed)?;
    let all = f64::from(after.width) * f64::from(after.height);
    (changed as f64 >= all * LEAST_SHARE).then_some(ChangePictures {
        moment,
        before,
        after,
    })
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
        let drawn = draw_change(&library, &before, &after, &mut None).expect("it can be seen");
        assert_eq!(drawn.before.width, EDGE);
        assert!(changed_pixels(&drawn.before, &drawn.after) > 0);
        let _ = std::fs::remove_dir_all(root);
    }
}
