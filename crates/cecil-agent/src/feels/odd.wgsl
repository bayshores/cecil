// Letters of liquid metal that sag and drip.
fn wave(p: vec2f) -> f32 {
  return sin(p.x * 3.1 + time * 1.1) * sin(p.y * 4.3 - time * 0.8)
    + sin(p.x * 7.7 - p.y * 5.1 + time * 1.7) * 0.5;
}
fn paint(uv: vec2f) -> vec4f {
  let sag = smoothstep(0.35, 1.0, uv.y) * (0.10 + 0.10 * sin(uv.x * 26.0 + time));
  let q = vec2f(uv.x + wave(uv * 3.0) * 0.012, uv.y - sag + wave(uv * 2.0) * 0.02);
  let e = edge(q) - 8.0;
  let dx = vec2f(0.004, 0.0);
  let dy = vec2f(0.0, 0.012);
  let slope = vec2f(edge(q + dx) - edge(q - dx), edge(q + dy) - edge(q - dy));
  let bump = clamp(-e / 34.0, 0.0, 1.0);
  let n = normalize(vec3f(slope * 0.10 * (1.0 - bump), 0.35 + bump));
  let shine = 0.5 + 0.5 * sin(n.y * 7.0 + n.x * 4.0 + wave(uv * 4.0) * 1.6 + time * 0.6);
  let color = mix(vec3f(0.02, 0.10, 0.07), vec3f(0.80, 1.0, 0.86), smoothstep(0.35, 0.62, shine));
  return vec4f(color + pow(shine, 14.0) * 0.6, smoothstep(2.0, -2.0, e));
}
