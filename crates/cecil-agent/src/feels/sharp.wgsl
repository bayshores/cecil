// Thin upright slats that turn until the word stands exact and still.
fn paint(uv: vec2f) -> vec4f {
  let slat = floor(uv.x * 40.0);
  let turn = smoothstep(0.0, 1.0, time * 1.3 - slat / 40.0 * 0.9);
  let inside = fract(uv.x * 40.0);
  let off = (1.0 - turn) * (fract(slat * 0.618) - 0.5) * 0.9;
  let ink = layer(vec2f(uv.x, uv.y + off)).a;
  return vec4f(0.05, 0.10, 0.55, ink * step(inside, 0.12 + 0.88 * turn));
}
