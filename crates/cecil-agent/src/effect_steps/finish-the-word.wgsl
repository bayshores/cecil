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
  let p = uv * size; let s = vec2f(from_x, from_y) / 100.0 * size;
  // Its top: the highest ink, on the side the line comes from.
  let side = sign(s.x - home.x - middle); var top = vec2f(0.0); n = 0.0;
  for (var y = 0; y < 30 && n < 0.5; y++) { for (var i = 0; i < 26; i++) {
    let x = select(i, 25 - i, side > 0.0);
    let at = vec2f((f32(x) + 0.5) * cell.x, size.y * 0.5 - em * 0.75 + (f32(y) + 0.5) * cell.y);
    if (letter(at / size).a > 0.5 && (n < 0.5 || abs(at.x - top.x / n) < 0.15 * em)) { top += at; n += 1.0; }
  } }
  top /= max(n, 1.0);
  // A letter well to the side: over the top like a ball and down into it. Else straight up into its foot.
  let lift = s.y - home.y - top.y; let high = max(home.y + top.y - 0.4 * lift, 0.04 * size.y);
  let arc = abs(s.x - home.x - middle) > 0.7 * lift && high < min(home.y + top.y, s.y);
  let e = home + select(foot, top, arc);
  let rise = sqrt(max(s.y - high, 0.0)); let fall = sqrt(max(e.y - high, 0.0));
  // Low away from the ground (never under it), then straight up into the letter.
  var c1 = mix(s, e, 0.42) + vec2f(0.0, 0.19 * size.y); let c2 = vec2f(e.x, mix(e.y, s.y, 0.62));
  c1.y = min(c1.y, s.y - 0.4 * abs(c1.x - s.x));
  var closest = vec2f(1e5, 0.0); var last = s; var tip = s;
  let f = clamp((time - starts) / (takes * select(1.0, 1.8, arc)), 0.0, 1.0);
  // One stroke: the line first, then the letter from where the line meets it.
  let drawn = 1.25 * (1.0 - pow(1.0 - f, select(3.0, 1.4, arc)));
  for (var i = 1; i <= 40; i++) {
    let t = f32(i) / 40.0; let q = 1.0 - t;
    var at = q * q * q * s + 3.0 * q * q * t * c1 + 3.0 * q * t * t * c2 + t * t * t * e;
    if (arc) { let climb = t * (rise + fall); at = vec2f(mix(s.x, e.x, t), s.y - 2.0 * rise * climb + climb * climb); }
    let hit = near(p, last, at);
    if (hit.x < closest.x) { closest = vec2f(hit.x, t - (1.0 - hit.y) / 40.0); }
    tip = mix(tip, at, clamp((drawn - (t - 0.025)) * 40.0, 0.0, 1.0)); last = at;
  }
  let wide = em * mix(0.095, 0.062, closest.y) * 0.5 * mix(0.35, 1.0, smoothstep(0.0, 0.2, closest.y)); let soft = 0.9 * min(size.x, size.y) / 1080.0;
  var line = smoothstep(wide + soft, max(wide - soft, 0.0), closest.x) * smoothstep(-0.02, 0.04, closest.y)
    * smoothstep(drawn + 0.004, drawn - 0.004, closest.y) * step(0.001, drawn);
  // The ball, while it flies.
  let ball = 0.075 * em;
  if (arc && f > 0.0 && drawn < 1.0) { line = max(line, smoothstep(ball + soft, ball - soft, length(p - tip))); }
  let here = p - home; let up = select(foot.y + cell.y - here.y, here.y - top.y + cell.y, arc) / max(0.9 * em, 1.0);
  var shown = letter(here / size).a * step(0.0, here.x) * step(here.x, size.x - home.x) * smoothstep(up - 0.05, up + 0.02, (drawn - 1.0) * 4.0 * 1.1);
  if (drawn <= 1.0) { shown = 0.0; }
  return vec4f(ink.rgb, max(line, shown));
}
