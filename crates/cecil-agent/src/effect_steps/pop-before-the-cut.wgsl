//! spill
//! param rise -1..1 = 0.16
//! param slide -1..1 = 0
//! param takes 0.02..2 = 0.14
// Slides in and stops, blurred by how far it moves while a shutter is open.
fn left_to_go(t: f32) -> f32 { let f = 1.0 - clamp(t / takes, 0.0, 1.0); return f * f; }
fn paint(uv: vec2f) -> vec4f {
  let a = left_to_go(time); let b = left_to_go(time + 0.03); var sum = vec4f(0.0);
  for (var i = 0; i < 20; i++) {
    let c = layer(uv - vec2f(slide, rise) * mix(a, b, (f32(i) + 0.5) / 20.0));
    sum += vec4f(c.rgb * c.a, c.a);
  }
  return vec4f(sum.rgb / max(sum.a, 0.001), sum.a / 20.0);
}
