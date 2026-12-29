//! input letter
//! param ink color = #0b1017
//! param tall 1..60 = 13
//! param to_x 0..100 = 30
//! param to_y 0..100 = 14
//! param from_x 0..100 = 50
//! param from_y 0..100 = 72
//! param starts 0..36000 = 0
//! param takes 0.1..5 = 0.5
fn near(p: vec2f, a: vec2f, b: vec2f) -> vec2f {
  let t = clamp(dot(p - a, b - a) / max(dot(b - a, b - a), 1e-4), 0.0, 1.0);
  return vec2f(length(p - mix(a, b, t)), t);
}
fn paint(uv: vec2f) -> vec4f {
  let em = tall / 100.0 * min(size.x, size.y);
  // The letter stands at the left edge, half way down, of its own hidden layer.
  let home = vec2f(to_x / 100.0, to_y / 100.0 - 0.5) * size;
  // Its foot: the lowest ink, and there the piece closest to the middle of it.
  let cell = em * vec2f(1.3, 1.5) / vec2f(26.0, 30.0);
  var foot = vec2f(0.0); var n = 0.0;
  for (var y = 29; y >= 0 && n < 0.5; y--) { for (var x = 0; x < 26; x++) {
    let at = vec2f((f32(x) + 0.5) * cell.x, size.y * 0.5 - em * 0.75 + (f32(y) + 0.5) * cell.y);
    if (letter(at / size).a > 0.5) { foot += at; n += 1.0; }
  } }
  if (n < 0.5) { return vec4f(0.0); }
  foot /= n; var best = 1e5; let middle = foot.x;
  for (var x = 0; x < 26; x++) {
    let at = (f32(x) + 0.5) * cell.x;
    if (letter(vec2f(at, foot.y) / size).a > 0.5 && abs(at - middle) < best) { best = abs(at - middle); foot.x = at; }
  }
  let p = uv * size; let s = vec2f(from_x, from_y) / 100.0 * size; let e = home + foot;
  // Up like a ball: low away from the ground (never under it), then straight up into the letter.
  var c1 = mix(s, e, 0.42) + vec2f(0.0, 0.19 * size.y); let c2 = vec2f(e.x, mix(e.y, s.y, 0.62));
  c1.y = min(c1.y, s.y - 0.4 * abs(c1.x - s.x));
  var closest = vec2f(1e5, 0.0); var last = s;
  for (var i = 1; i <= 24; i++) {
    let t = f32(i) / 24.0; let q = 1.0 - t;
    let at = q * q * q * s + 3.0 * q * q * t * c1 + 3.0 * q * t * t * c2 + t * t * t * e;
    let hit = near(p, last, at);
    if (hit.x < closest.x) { closest = vec2f(hit.x, t - (1.0 - hit.y) / 24.0); }
    last = at;
  }
  // One stroke: the line first, then the letter from its foot up.
  let f = clamp((time - starts) / takes, 0.0, 1.0); let drawn = 1.25 * (1.0 - pow(1.0 - f, 3.0));
  let wide = em * mix(0.095, 0.062, closest.y) * 0.5; let soft = 0.9 * min(size.x, size.y) / 1080.0;
  let line = smoothstep(wide + soft, max(wide - soft, 0.0), closest.x) * smoothstep(0.0, 0.5, closest.y + 0.04)
    * smoothstep(drawn + 0.004, drawn - 0.004, closest.y) * step(0.001, drawn);
  let here = p - home; let up = (foot.y + cell.y - here.y) / max(0.9 * em, 1.0);
  var shown = letter(here / size).a * step(0.0, here.x) * step(here.x, size.x - home.x) * smoothstep(up - 0.05, up + 0.02, (drawn - 1.0) * 4.0 * 1.1);
  if (drawn <= 1.0) { shown = 0.0; }
  return vec4f(ink.rgb, max(line, shown));
}
