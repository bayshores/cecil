//! input s0
//! input s1
//! input s2
//! input s3
//! input s4
//! input s5
//! data sheets
// cecil's light table. The app says where every sheet lies (two rows a sheet, after one for the
// camera); this only paints them. A sheet is paper, then the lines of its picture, then its paint,
// one color at a time. The picture is a finished one: this is how it is revealed.
const PICTURE = 0.8333333;
const PAPER = vec3f(0.80, 0.775, 0.72);
fn pic(i: i32, uv: vec2f) -> vec3f {
  let q = clamp(uv, vec2f(0.002), vec2f(0.998));
  if (i == 0) { return s0(q).rgb; } if (i == 1) { return s1(q).rgb; } if (i == 2) { return s2(q).rgb; }
  if (i == 3) { return s3(q).rgb; } if (i == 4) { return s4(q).rgb; } return s5(q).rgb;
}
fn ink(i: i32, uv: vec2f) -> f32 {
  let e = 1.92 * cell;
  let a = lum(pic(i, uv + vec2f(e.x, 0.0))) - lum(pic(i, uv - vec2f(e.x, 0.0)));
  let b = lum(pic(i, uv + vec2f(0.0, e.y))) - lum(pic(i, uv - vec2f(0.0, e.y)));
  return smoothstep(0.07, 0.34, length(vec2f(a, b)) / (0.055 + lum(pic(i, uv))));
}
fn drawing(i: i32, under: i32, uv: vec2f, k: f32) -> vec3f {
  if (i >= 0 && k >= 2.09) { return pic(i, uv); }
  var c = PAPER * (0.97 + 0.03 * fbm(uv * vec2f(90.0, 50.0)));
  // The drawing below shines through the paper.
  if (under >= 0) {
    c = mix(c, vec3f(0.86, 0.36, 0.30), ink(under, uv) * 0.42 * (1.0 - smoothstep(0.9, 1.4, k)));
  }
  if (i < 0) { return c; }
  let full = pic(i, uv);
  let away = length((uv - vec2f(0.30, 0.42)) * vec2f(1.5, 0.9));
  let order = clamp(away * 0.78 + 0.16 * (fbm(uv * 7.0) - 0.5), 0.0, 1.0);
  c = mix(c, vec3f(0.07, 0.10, 0.22), ink(i, uv) * smoothstep(order * 0.8, order * 0.8 + 0.12, k));
  let tone = floor(full * 5.0 + 0.5);
  let turn_of = hash(vec2f(tone.x * 3.1 + tone.y * 17.7, tone.z * 7.9 + 1.3));
  let start = 1.0 + turn_of * 0.62 + away * 0.16;
  let wet = smoothstep(start, start + 0.13, k);
  return mix(c, full * (1.0 + 0.35 * wet * (1.0 - smoothstep(start + 0.1, start + 0.32, k))), wet);
}
fn paint(uv: vec2f) -> vec4f {
  let camera = sheets(0);
  // One unit is a pixel of a 1080 canvas, whatever the video's shape.
  let unit = min(size.x, size.y) / 1080.0;
  let p = ((uv - 0.5) * size / camera.x - vec2f(0.0, camera.y * unit));
  // Color times cover, and how much is covered: sheets and their shadows, nothing beside them.
  var c = vec4f(0.0);
  let art = size * PICTURE * 0.5;
  let half = art + vec2f(38.0, 62.0) * unit;
  let lift = vec2f(0.0, -27.0) * unit;
  for (var row = 1; row + 1 < sheets_len(); row += 2) {
    let place_ = sheets(row);
    let look = sheets(row + 1);
    let q = rot(-place_.z) * (p - place_.xy * unit) / place_.w;
    let up = look.x;
    let shade = rot(-place_.z) * (p - place_.xy * unit - (vec2f(10.0, 18.0) + vec2f(60.0, 90.0) * up) * unit) / place_.w;
    let away = rect(shade, half, 5.0 * unit) * place_.w / unit;
    let dark = camera.w * (1.0 - smoothstep(-20.0, 26.0 + 120.0 * up, away));
    c = vec4f(c.rgb * (1.0 - dark), dark + c.a * (1.0 - dark));
    let soft_edge = 0.8 * unit / place_.w;
    let a = 1.0 - smoothstep(-soft_edge, soft_edge, rect(q, half, 5.0 * unit));
    if (a <= 0.0) { continue; }
    // The margin has the three holes that sit on an animator's pegs.
    var s = PAPER * (0.96 + 0.05 * fbm(q / unit * 0.05));
    let foot = half.y - 30.0 * unit;
    let slot = vec2f(24.0, 6.5) * unit;
    let hole = min(circle(q - vec2f(0.0, foot), 9.0 * unit),
      min(rect(q - vec2f(-210.0 * unit, foot), slot, 6.5 * unit), rect(q - vec2f(210.0 * unit, foot), slot, 6.5 * unit)));
    s = mix(vec3f(0.03, 0.035, 0.04), s, smoothstep(-soft_edge, soft_edge, hole));
    let inside = rect(q - lift, art, 0.0);
    if (inside < unit) {
      let spot = (q - lift) / (2.0 * art) + 0.5;
      s = mix(drawing(i32(look.z), i32(look.w), spot, look.y), s, smoothstep(-soft_edge, soft_edge, inside));
    }
    c = mix(c, vec4f(s + (hash(floor(uv * size)) - 0.5) * 0.012, 1.0), a);
  }
  // A sheet on its way comes out of the window softly; a picture that fills the frame has an edge.
  let rim = -rect((uv - 0.5) * size, size * 0.5, 0.0) / unit;
  let fade = mix(smoothstep(0.0, 22.0, rim), 1.0, camera.z);
  return vec4f(c.rgb / max(c.a, 0.001), c.a * fade);
}
