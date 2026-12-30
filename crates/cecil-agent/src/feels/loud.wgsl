// The word is cut in rows that jump apart, under three times a second.
fn paint(uv: vec2f) -> vec4f {
  let beat = time * 2.4;
  let row = floor(uv.y * 9.0);
  let r = fract(sin(row * 91.7 + floor(beat) * 47.3) * 43758.5);
  let hit = exp(-fract(beat) * 5.0);
  let p = vec2f((uv.x - 0.5) / (1.0 + (r - 0.5) * 1.7 * hit) + 0.5 + (r - 0.5) * 0.22 * hit, uv.y);
  let ink = layer(p).a;
  let bar = step(0.62, r) * step(0.25, hit);
  let color = mix(vec3f(0.96, 0.95, 0.92), vec3f(0.03), ink);
  return vec4f(mix(vec3f(0.03), color, bar), max(ink, bar));
}
