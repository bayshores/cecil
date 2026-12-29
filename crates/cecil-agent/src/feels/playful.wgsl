//! dots letters
// Every letter jumps by itself and lands soft.
fn scatter(d: Dot) -> Dot {
  var o = d;
  let t = fract(time * 0.9 - d.index / max(d.total, 1.0) * 0.45);
  let up = max(0.0, 1.0 - pow(t * 2.6 - 1.0, 2.0));
  o.pos.y -= up * size.y * 0.16;
  o.turn.z += sin(t * 6.283) * 0.12 * (1.0 - t);
  let land = exp(-pow((t - 0.80) * 14.0, 2.0));
  o.stretch *= vec2f(1.0 + land * 0.12, 1.0 - land * 0.16);
  return o;
}
