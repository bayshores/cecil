//! input who
// The shot without the person, only where the person was: the rest stays the shot itself, so two
// people of one shot can each have their own.
fn paint(uv: vec2f) -> vec4f {
  let far = who_edge(uv) / (min(size.x, size.y) / 1080.0);
  let c = layer(uv);
  return vec4f(c.rgb, c.a * smoothstep(48.0, 28.0, far));
}
