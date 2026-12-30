//! Fire, smoke and explosions on a layer, and what stands in front of them: a layer drawn alone,
//! whose shape holds the fire back.

use super::*;
use crate::effects_gpu::{EffectUniforms, burn};

/// Draws the fire `fx` over `over` into `to`. It lights `under`, the picture under its layer.
/// `solid` is any picture with depth.
pub(in crate::compositor) fn burn(
    p: &mut NodePassCtx<'_>,
    enc: &mut wgpu::CommandEncoder,
    fx: &EvaluatedEffect,
    uniforms: &mut EffectUniforms,
    [over, solid]: [&wgpu::TextureView; 2],
    under: &RenderTarget,
    to: &RenderTarget,
) -> Result<(), RenderError> {
    let front = draw_front(p, enc, fx)?;
    let (ctx, pool, space) = (p.ctx, p.pool, p.color_space);
    copy_rt(enc, under, &pool.alt);
    uniforms.p3[3] = f32::from(u8::from(front.is_some()));
    let front = front.as_ref().map_or(&ctx.dummy_2d.view, |f| &f.view);
    let pictures = [over, &pool.alt.view, solid, front];
    // Out of the store while they are used: sending needs the store too.
    let mut gases = std::mem::take(&mut store(p).gases);
    let mut sent = None;
    let mut send = |enc: &mut wgpu::CommandEncoder| send(p, enc, &mut sent);
    let drawn = burn::draw(
        ctx,
        enc,
        uniforms,
        (&mut gases, &mut send),
        pictures,
        (to, space),
    );
    store(p).gases = gases;
    drawn
}

/// The layer that stands in front of a fire, drawn alone.
fn draw_front(
    p: &mut NodePassCtx<'_>,
    enc: &mut wgpu::CommandEncoder,
    fx: &EvaluatedEffect,
) -> Result<Option<RenderTarget>, RenderError> {
    let Some(id) = fx.parameters.get("front").and_then(|v| v.as_str()) else {
        return Ok(None);
    };
    let Some(tree) = tree_now(p)? else {
        return Ok(None);
    };
    let Some(found) = find_here(&tree.nodes, id, &p.copies) else {
        return Ok(None);
    };
    draw_layer(p, enc, &tree, &found, None).map(Some)
}
