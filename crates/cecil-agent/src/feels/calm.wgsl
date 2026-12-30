// Light passes slowly over letters that sway a little.
fn paint(uv: vec2f) -> vec4f {
  let sway = vec2f(sin(uv.y * 7.0 + time * 0.9) * 0.006, cos(uv.x * 5.0 + time * 0.7) * 0.012);
  let e = edge(uv + sway);
  let inside = smoothstep(1.5, -1.5, e);
  let band = exp(-pow((uv.x + uv.y * 0.25 - 0.15 - time * 0.22) * 5.0, 2.0));
  let rim = exp(-abs(e) * 0.09) * (0.12 + band * 0.7);
  let base = mix(vec3f(0.20, 0.27, 0.36), vec3f(0.95, 0.98, 1.0), band * 0.8 + 0.12);
  return vec4f(base * inside + vec3f(0.75, 0.84, 0.95) * rim, clamp(inside + rim, 0.0, 1.0));
}
