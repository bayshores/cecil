//! spill
//! param color color = #39f3ff
//! param glow 0..3 = 1
//! param width 1..20 = 5
//! param smoothness 0..40 = 12
//! param flicker 0..1 = 0.1
//! param body 0..1 = 0.42
// The distance to the outline, averaged over a disc: small teeth cancel out, the line stays whole.
fn round_edge(uv: vec2f, unit: f32) -> f32 {
  var sum = edge(uv); var all = 1.0;
  for (var i = 0; i < 28; i++) {
    let k = (f32(i) + 0.5) / 28.0; let turn = f32(i) * 2.39996;
    let w = 1.0 - k * 0.6;
    sum += edge(uv + vec2f(cos(turn), sin(turn)) * sqrt(k) * smoothness * unit / size) * w; all += w;
  }
  return sum / all;
}
fn paint(uv: vec2f) -> vec4f {
  // Sizes are for a picture 1080 high, so the line looks the same on every clip.
  let unit = min(size.x, size.y) / 1080.0;
  let s = round_edge(uv, unit) / unit;
  let d = abs(s);
  let beat = 1.0 - flicker * noise(vec2f(time * 14.0, 1.0));
  let core = smoothstep(width * 0.5 + 1.4, max(width * 0.5 - 1.4, 0.0), d);
  let past = max(d - width * 0.5, 0.0);
  let halo = clamp((exp(-past / 8.0) * 0.6 + exp(-past / 40.0) * 0.3) * glow * beat, 0.0, 0.92);
  let c = layer(uv);
  let light = mix(color.rgb, vec3f(1.0), core * 0.8);
  let a = max(core * beat, halo * mix(1.0, 0.45, smoothstep(0.0, 6.0, -s)));
  let me = vec4f(c.rgb * body, smoothstep(1.0, -2.0, s) * c.a);
  let out = a + me.a * (1.0 - a);
  return vec4f((light * a + me.rgb * me.a * (1.0 - a)) / max(out, 0.001), out);
}
