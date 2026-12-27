//! spill
//! param starts 0..36000 = 1
//! param takes 0.2..10 = 1.2
//! param wind -0.5..0.5 = -0.2
//! param bits 1..12 = 4
fn paint(uv: vec2f) -> vec4f {
  let gone = clamp((time - starts) / takes, 0.0, 1.0);
  if (gone <= 0.0) { return layer(uv); }
  // Sizes are for a picture 1080 high, so the dust looks the same on every clip.
  let p = uv * size / (min(size.x, size.y) / 1080.0);
  let cell = floor(p / bits);
  let grain = noise(p / 5.0) * 0.5 + fbm(p / 70.0) * 0.5;
  let away = clamp(gone * 3.1 - uv.y * 1.6 - grain * 0.6, 0.0, 1.0);
  let push = vec2f(wind, -0.08) * away * away * (0.3 + hash(cell));
  let c = layer(uv - push);
  return vec4f(c.rgb, c.a * step(away * 1.15, hash(cell + 7.0)));
}
