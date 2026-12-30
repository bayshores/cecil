//! Which of some colors words can be read in, on what is behind them.

use crate::check_view::{CheckView, ViewItem, box_at};
use crate::pixels::{
    CachedFrameProvider, contrast_over, halo_of, moments_of, pixels_behind, required_of, with_halo,
};
use crate::types::CheckContext;

/// How words read in some colors: the layer, the ratio they need, and the lowest ratio each color
/// has with what is behind them while they show.
#[derive(Debug, Clone, PartialEq)]
pub struct WordsInColors {
    pub layer: String,
    pub required: f64,
    pub ratios: Vec<f64>,
}

/// Measures `colors` on what is behind each asked text (`CheckContext::storyboard_words`).
pub fn words_in_colors(
    view: &CheckView,
    ctx: &CheckContext<'_>,
    provider: &CachedFrameProvider<'_>,
    colors: &[&str],
) -> Vec<WordsInColors> {
    let Some(moments) = moments_of(view, ctx, provider) else {
        return Vec::new();
    };
    let read = |item: &&ViewItem| {
        let halo = halo_of(item, view.drawn_size(item));
        let picks = moments.wanted[item.id.as_str()].iter();
        let behind: Vec<(f64, Vec<[u8; 3]>)> = picks
            .filter_map(|&idx| {
                let place = box_at(item, idx);
                let mut behind = pixels_behind(moments.frames.get(&idx)?, place, view.width);
                with_halo(&mut behind, halo);
                (!behind.is_empty()).then(|| (f64::from(item.samples.opacity[idx]), behind))
            })
            .collect();
        let lowest = |color: &&str| {
            (behind.iter())
                .filter_map(|(opacity, behind)| contrast_over(color, *opacity, behind))
                .reduce(f64::min)
        };
        Some(WordsInColors {
            layer: item.id.clone(),
            required: required_of(view, item),
            ratios: colors.iter().map(lowest).collect::<Option<_>>()?,
        })
    };
    moments.asked.iter().filter_map(read).collect()
}
