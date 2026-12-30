// Ink printed by hand on paper: it shifts a little eight times a second.
fn grain(p: vec2f) -> f32 {
  return fract(sin(dot(floor(p), vec2f(12.99, 78.23))) * 43758.5);
}
fn paint(uv: vec2f) -> vec4f {
  let print = floor(time * 8.0);
  let shake = vec2f(grain(vec2f(print, 1.0)) - 0.5, grain(vec2f(print, 2.0)) - 0.5) * 0.005;
  let e = edge(uv + shake) + (grain(uv * size / 5.0 + print) - 0.5) * 7.0;
  let worn = grain(uv * size / 3.0 + print * 7.0);
  let ink = smoothstep(2.0, -2.0, e) * mix(1.0, 0.72, step(0.86, worn));
  let come = smoothstep(0.0, 1.0, time * 1.4 - uv.x);
  return vec4f(0.62, 0.17, 0.11, ink * come);
}
