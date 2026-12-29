//! spill
//! history 8 every 0.0667 sharp
//! param first color = #ffdb29
//! param middle color = #ff406b
//! param last color = #4733f2
//! param spread -0.2..0.2 = 0.072
//! param opens 0..36000 = 0
//! param closes 0..36000 = 1
fn paint(uv: vec2f) -> vec4f {
  var c = layer(uv);
  let open = ease_out(clamp((time - opens) / 0.42, 0.0, 1.0))
    * (1.0 - ease_in(clamp((time - closes) / 0.26, 0.0, 1.0)));
  if (open < 0.004) { return c; }
  // Measured by the width, so the row has the same slope on a tall picture.
  let fall = 0.0028 * size.x / size.y;
  for (var n = 1; n < 7; n++) {
    let i = f32(n);
    let b = before(0.0667 * i * open, uv - vec2f(spread * i, fall * i * i) * open);
    let k = (i - 1.0) / 2.5;
    let hue = mix(mix(first.rgb, middle.rgb, min(k, 1.0)), last.rgb, max(k - 1.0, 0.0));
    // A little of the body's own light keeps folds and arms readable.
    let ink = hue * (0.72 + 0.5 * lum(b.rgb));
    // Behind what is there: where this copy is not, nothing is tinted.
    let back = smoothstep(0.35, 0.65, b.a) * (1.0 - c.a);
    c = vec4f((c.rgb * c.a + ink * back) / max(c.a + back, 0.001), c.a + back);
  }
  return c;
}
