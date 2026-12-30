//! Explosions that burn at the same time: the renderer keeps the gas of only so many.

use std::collections::BTreeSet;

use crate::check_view::CheckView;
use crate::pixels::{CachedFrameProvider, check_program_slow};
use crate::types::{CheckContext, Finding, FixSpec, Severity, ViewEffect};

/// Explosions whose gas is kept from frame to frame, about 70 MB each: one with the longest echo
/// there is needs this many. The ones over it are worked out from their start for every frame.
pub const MOST_BURSTS: usize = 9;

/// What makes a frame slow: a program, or more explosions than are kept.
pub(crate) fn check_slow(
    view: &CheckView,
    ctx: &CheckContext<'_>,
    provider: &CachedFrameProvider<'_>,
) -> Vec<Finding> {
    let mut found = check_program_slow(view, ctx, provider);
    found.extend(too_many(&view.effects));
    found
}

/// The moment the most explosions burn, when that is more than are kept. Those with the same seed,
/// start and length are one.
fn too_many(effects: &[ViewEffect]) -> Option<Finding> {
    let blasts: Vec<_> = (effects.iter().filter(|e| e.effect == "explosion")).collect();
    let burning = |at: f64| {
        let now = blasts.iter().filter(|e| e.start <= at && at < e.end);
        let shapes = now.map(|e| {
            let seed = e.to.get("seed").and_then(|seed| seed.as_f64());
            [e.start, e.end, seed.unwrap_or(1.0)].map(f64::to_bits)
        });
        shapes.collect::<BTreeSet<_>>().len()
    };
    let (count, last) = (blasts.iter().map(|e| (burning(e.start), *e)))
        .reduce(|most, next| if next.0 > most.0 { next } else { most })
        .filter(|(count, _)| *count > MOST_BURSTS)?;
    let mut finding = Finding::new(
        "program_slow",
        Severity::Warn,
        format!(
            "{count} explosions burn at once at {:.2} s. cecil keeps the gas of {MOST_BURSTS}; it works out the others from their start again for every frame, so these frames take much longer.",
            last.start
        ),
    )
    .with_item(&last.item_id)
    .with_measured(format!("{count} at once"), format!("{MOST_BURSTS} or fewer"))
    .with_fix(FixSpec::hint(
        "Give some of them the same seed, start and duration (they then share one gas), or start some after others end. It does not block a render.",
    ));
    if let Some(animation) = &last.animation_id {
        finding = finding.with_tween(animation);
    }
    Some(finding)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check_view::{CheckViewOptions, create_check_view};
    use cecil_anim::create_effect_animation;
    use cecil_schema::{
        Animation, LayerType, create_document, create_layer_with_id, create_scene_with_id,
    };
    use serde_json::json;

    #[test]
    fn more_explosions_at_once_than_are_kept_are_told() {
        let told = |start: fn(usize) -> f64, seed: fn(usize) -> usize| {
            let mut scene = create_scene_with_id("s");
            scene.duration = 30.0;
            for n in 0..10 {
                let mut place = create_layer_with_id(LayerType::Rectangle, format!("place{n}"));
                let given = [("seed".to_string(), json!(seed(n)))].into();
                let mut blast =
                    create_effect_animation("explosion", &place, 0.0, 30.0, "boom", &given)
                        .expect("an explosion");
                (blast.start, blast.duration) = (start(n), 2.0);
                place.animations.push(Animation::Effect(blast));
                scene.layers.push(place);
            }
            let mut doc = create_document();
            doc.scenes = vec![scene];
            let view = create_check_view(&doc, "s", &CheckViewOptions::default()).expect("a view");
            too_many(&view.effects).map(|finding| finding.message)
        };
        let message = told(|_| 1.0, |n| n).expect("ten shapes at once");
        assert!(
            message.starts_with("10 explosions burn at once at 1.00 s"),
            "{message}"
        );
        assert_eq!(told(|_| 1.0, |_| 7), None, "one gas for all");
        assert_eq!(told(|n| n as f64 * 2.5, |n| n), None, "one after another");
    }
}
