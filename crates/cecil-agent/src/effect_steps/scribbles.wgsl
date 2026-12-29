//! input who
//! param ink color = #fff50a
//! param jump 0..36000 = 0.5
//! param peak 0..36000 = 1.1
//! param land 0..36000 = 2
//! param width 0.4..3 = 1
//! param dark 0..0.8 = 0.3
//! param redraws 6..24 = 12
const TAU = 6.28318;
fn unit() -> f32 { return min(size.x, size.y) / 1080.0; }
fn shake(p: vec2f, k: f32) -> vec2f {
  return p + (vec2f(noise(p / 46.0 + k * 7.3), noise(p / 46.0 + 31.0 + k * 5.1)) - 0.5) * 15.0;
}
// a soft marker line: d is the distance to its middle, w its half width
fn pen(d: f32, w: f32) -> f32 { return smoothstep(w * width + 2.2, max(w * width - 1.8, 0.0), d); }
// rows of loops written without lifting the pen
fn loops(p0: vec2f, k: f32) -> f32 {
  let p = p0 * rot(0.12) ;
  let high = 104.0; let pitch = 50.0; var d = 1e5;
  let r0 = floor(p.y / high);
  for (var j = -1; j <= 1; j++) {
    let row = r0 + f32(j); let h = hash(vec2f(row, k));
    let q = vec2f(p.x + h * 90.0, p.y - (row + 0.5) * high - (noise(vec2f(p.x / 170.0, row + k)) - 0.5) * 80.0);
    let turn0 = floor(q.x / pitch);
    for (var n = -2; n <= 2; n++) {
      let c = turn0 + f32(n) + 0.5; let a = hash2(vec2f(c, row + k * 3.0));
      let e = (q - vec2f(c * pitch + (a.x - 0.5) * 34.0, (a.y - 0.5) * 44.0)) * rot(0.35 + (a.x - 0.5) * 1.3);
      let rad = vec2f(20.0 + a.y * 22.0, 42.0 + a.x * 34.0);
      let l = length(e / rad);
      d = min(d, abs(l - 1.0) * l / max(length(e / (rad * rad)), 1e-4) );
    }
  }
  return d;
}
fn strokes(p: vec2f, k: f32) -> f32 {
  let q = (p + vec2f(0.0, sin(p.x / 210.0 + k) * 12.0)) * rot(0.95 + hash(vec2f(k, 4.0)) * 0.25);
  let row = floor(q.y / 46.0); let h = hash2(vec2f(row, k));
  let y = abs(q.y - (row + 0.5) * 46.0 - (h.x - 0.5) * 12.0);
  let gap = noise(vec2f(q.x / 260.0 + h.y * 50.0, row + k));
  return pen(y + 6.0 * noise(vec2f(q.x / 90.0, row)), 19.0) * smoothstep(0.2, 0.26, gap);
}
fn within(a: f32, b: f32) -> bool { return time >= a && time < b; }
fn paint(uv: vec2f) -> vec4f {
  let inked = draw(uv);
  let shade = dark * (1.0 - who(uv).a) * smoothstep(duration, duration - 0.5, time);
  let out = inked + shade * (1.0 - inked);
  return vec4f(ink.rgb * inked / max(out, 0.001), out);
}
fn draw(uv: vec2f) -> f32 {
  let u = unit(); let p0 = uv * size / u; let full = size / u;
  let k = floor(time * redraws); var a = 0.0;
  let me = who(uv).a;
  let d = who_edge(uv) / u;
  let far = d + (noise(p0 / 38.0 + k) - 0.5) * 34.0;
  let p = shake(p0, k);
  // where the person is: a coarse look over the picture
  var mid = vec2f(0.0); var low = vec2f(1e5); var high = vec2f(-1e5); var n = 0.0;
  for (var y = 0; y < 14; y++) { for (var x = 0; x < 22; x++) {
    let at = (vec2f(f32(x), f32(y)) + 0.5) / vec2f(22.0, 14.0);
    if (who(at).a > 0.5) { let s = at * full; mid += s; low = min(low, s); high = max(high, s); n += 1.0; }
  } }
  if (n < 0.5) { return 0.0; }
  mid /= n;
  let v = p0 - mid; let ang = atan2(v.y, v.x);
  if (time < 0.34) {
    // loops over everything but the person, running off into the corners
    let away = select(select(12.0, 210.0, time > 0.16), 620.0, time > 0.25);
    a = pen(loops(p, floor(k / 2.0)), 8.5) * smoothstep(away, away + 6.0, far + (noise(p0 / 130.0) - 0.5) * away * 0.7);
  } else if (within(jump - 0.17, jump + 0.08)) {
    // a ring climbs the body: its back half goes behind
    let f = (floor((time - jump + 0.17) * redraws) + 0.5) / 3.0;
    let c = vec2f(mid.x, mix(high.y - 30.0, low.y + 60.0, f)); let rad = vec2f(max((high.x - low.x) * 0.8, 150.0), 48.0);
    let e = (p - c) * rot(0.16 * (f - 0.5)); let l = length(e / rad);
    let ringd = abs(l - 1.0) * l / max(length(e / (rad * rad)), 1e-4);
    let front = smoothstep(-4.0, 4.0, e.y);
    a = pen(ringd, 6.0 + 8.0 * front) * max(1.0 - me, front) * smoothstep(0.05, 0.12, abs(fract(atan2(e.y, e.x) / TAU + 0.1 * k) - 0.5) );
  } else if (within(jump + 0.08, jump + 0.17)) {
    a = max(a, pen(loops(p * 1.5, k), 9.0) * smoothstep(6.0, 10.0, far) * smoothstep(96.0, 86.0, far));
  } else if (within(jump + 0.17, jump + 0.34)) {
    // spikes round the body
    let s = ang * 26.0 / TAU + noise(vec2f(ang * 3.0, k)) * 2.0; let tri = abs(fract(s) * 2.0 - 1.0);
    let grow = select(1.0, 1.6, time > jump + 0.25);
    let r = (34.0 + 62.0 * tri * (0.5 + noise(vec2f(ang * 5.0, k + 9.0)))) * grow;
    let slope = 26.0 * 124.0 / TAU / max(length(v), 60.0) * grow;
    a = pen(abs(d - r) / sqrt(1.0 + slope * slope), 7.5) * smoothstep(0.28, 0.34, noise(vec2f(ang * 4.0, k + 3.0)));
  } else if (within(jump + 0.34, peak - 0.17)) {
    // rays that leave
    let f = clamp((time - jump - 0.34) / max(peak - 0.17 - jump - 0.34, 0.05), 0.0, 1.0);
    let i = floor(ang / TAU * 15.0); let h = hash2(vec2f(i, k));
    let across = (ang - (i + 0.5 + (h.x - 0.5) * 0.5) * TAU / 15.0) * length(v);
    let from = 30.0 + 240.0 * f + h.y * 40.0; let long = 90.0 + 150.0 * h.x;
    let along = (d - from) / long;
    a = pen(abs(across + (noise(vec2f(d / 40.0, i + k)) - 0.5) * 10.0), (6.0 + 10.0 * h.y) * sin(clamp(along, 0.0, 1.0) * 3.14159)) * step(0.0, along) * step(along, 1.0);
  } else if (within(peak - 0.17, peak)) {
    a = strokes(p, floor(k / 2.0)) * smoothstep(8.0, 16.0, far);
  } else if (within(peak, peak + 0.25)) {
    // the outline draws itself
    let f = clamp((floor((time - peak) * redraws) + 1.0) / 2.0, 0.0, 1.0);
    let line = abs(d - 7.0 - (noise(p0 / 22.0 + k) - 0.5) * 5.0);
    let part = smoothstep(f - 0.02, f + 0.02, abs(fract(ang / TAU + 0.35) - 0.5) * 2.0);
    a = max(pen(line, 6.0), 0.5 * exp(-max(line - 4.0, 0.0) / 9.0)) * (1.0 - part * step(f, 0.99));
  } else if (within(peak + 0.25, land - 0.08)) {
    // little crosses fly out and grow
    let f = clamp((time - peak - 0.25) / max(land - 0.33 - peak, 0.05), 0.0, 1.0);
    let cell = 118.0; let g = floor(p0 / cell);
    for (var y = -1; y <= 1; y++) { for (var x = -1; x <= 1; x++) {
      let c = g + vec2f(f32(x), f32(y)); let h = hash2(c + k * 0.37);
      let at = (c + 0.5 + (hash2(c + 5.0) - 0.5) * 0.7) * cell; let out = who_edge(at * u / size) / u;
      let big = (16.0 + 46.0 * smoothstep(20.0, 420.0, out)) * (0.6 + 0.8 * h.x);
      let on = step(18.0 + 380.0 * f * f, out) * step(out, 60.0 + 900.0 * f);
      let q = (p0 - at) * rot(h.y * 1.5);
      let l1 = abs(q.x + q.y * 0.15); let l2 = abs(q.y - q.x * 0.1);
      let cross = max(pen(l1, 4.2 * (1.0 - 0.7 * abs(q.y) / big)) * step(abs(q.y), big), pen(l2, 4.2 * (1.0 - 0.7 * abs(q.x) / big)) * step(abs(q.x), big * 0.85));
      a = max(a, cross * on);
    } }
  } else if (within(land - 0.08, land + 0.34)) {
    // the landing: a ring on the ground and dashes thrown up
    let f = clamp((time - land + 0.08) / 0.42, 0.0, 1.0);
    let c = vec2f(mid.x, high.y + 6.0); let rad = vec2f(120.0 + 260.0 * f, 26.0 + 58.0 * f);
    let e = p - c; let l = length(e / rad);
    let ringd = abs(l - 1.0) * l / max(length(e / (rad * rad)), 1e-4);
    a = pen(ringd, 12.0 * (1.0 - f) + 4.0) * smoothstep(0.25, 0.4, noise(vec2f(atan2(e.y, e.x) * 2.0, k)));
    let w = p0 - c; let th = atan2(w.y, w.x); let i = floor(th / TAU * 26.0); let h = hash2(vec2f(i, k));
    if (w.y < 0.0) {
      let along = (length(w) - 130.0 - 190.0 * f - 40.0 * h.x) / (50.0 + 70.0 * h.y);
      let across = (th - (i + 0.5) * TAU / 26.0) * length(w);
      a = max(a, pen(abs(across), 9.0 * sin(clamp(along, 0.0, 1.0) * 3.14159)) * step(0.0, along) * step(along, 1.0) * step(0.3, h.x));
    }
    a *= max(1.0 - me, smoothstep(high.y - 30.0, high.y - 10.0, p0.y));
    return a;
  }
  if (!within(jump - 0.17, jump + 0.08)) { a *= 1.0 - me; }
  return clamp(a, 0.0, 1.0);
}
