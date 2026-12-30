# Any effect: an area, a look, a time

Read this when someone asks for an effect cecil has no name for, or sends one to copy
([copy-effect](copy-effect.md)). Do not look for a ready one that is nearly it: take the effect apart,
then build each part. Three questions:

1. **Where** does it happen? One area, picked once, serves every look.
2. **What** does that area look like? A program with settings ([programs](programs.md)).
3. **When**: what is shown is now, frozen, or from another moment?

## Where

| The area | How |
|---|---|
| One person or thing | `cut_out {layer, points:[{point:[x, y], at}], name:"who"}`; `part:true` in the spot for a piece of it |
| Each person's head | `track {layer, people:true}` and `pin {above:true}` for a name tag ([cutout](cutout.md)) |
| Everyone | `cut_out {layer, engine:"person"}`, before any cut-out of one person: after it, it replaces that one |
| Everything nearer than a place | `depth {layer}`, then `depth(uv)` in a program ([inside-a-shot](inside-a-shot.md)) |
| The ground, a wall, a sign, a screen | `track {surface \| corners}` and `pin` ([cutout](cutout.md)) |
| A word or a shape | a `visible:false` layer as an input: `word(uv).a` |
| The shot without the person | `cut_out {layer, points, output:"background"}` under the cut-out |

Put the look on after all cut-outs are made: a cut-out made later copies the program that is on the shot.

Edges: a cut-out has the clean edge, depth is soft and moves a little from frame to frame. So let
depth say who is in front and the cut-out say where they end. Never cut a title with depth alone. When one
cut-out misses a hand or a foot, pick that person again alone and take the `max` of both.

## When

- Freeze: two clips with a still between them, or `freeze-shutter`. Another moment: `before(seconds, uv)`.
- Give each phase its setting and move it: `from:{gone:0}`, `params:{gone:1}`, `start`, `duration`, `hold:true`.
- Land the change on the peak of the motion or on a beat; keep the shot plain before and after it.

## The same words, taken apart

| Asked for | Where | What | When |
|---|---|---|---|
| Video inside big letters that split open | word | black card with the word cut out, two halves | halves slide off on the beat |
| Freeze frame with a name | person | white `grow` silhouette, blurred shot, brush stroke | still for 1 to 1.6 s |
| Text behind people | everyone near | the word, hidden where they are | always |
| Colored copies | person | flat colors | `before`, opening and closing |
| Neon outline | person | line and halo on `edge(uv)` | always, or drawn on |
| Turns to dust | person, and the shot without them | bits pushed by wind | `gone` 0 to 1 |

## Settings make it tunable

Declare every choice someone may want to change as `//! param`, with a range and a good default. Then
"less rough", "thicker" or "pink" is one small edit and the code stays:

```json
{"op":"update_animation","layer":"who","animation":"program","properties":{"params":{"rounding":24,"width":8,"color":"#ff3d9a"}}}
```

Offer the settings by name when you show the result. A look worth using again is saved with its
settings and goes on any clip: [effects](effects.md). The three below are ready there.

## Neon along a body

On the cut-out `who`, over a dark rectangle. `rounding` smooths the line, `reach` is how far the light goes.

```wgsl
//! spill
//! param color color = #39f3ff
//! param rounding 0..40 = 12
//! param width 1..20 = 5
//! param glow 0..3 = 1
//! param reach 4..120 = 40
//! param flicker 0..1 = 0.1
//! param body 0..1 = 0.42
// the distance to the outline, averaged over a disc: small teeth cancel out, the line stays whole
fn round_edge(uv: vec2f) -> f32 {
  var sum = edge(uv); var all = 1.0;
  for (var i = 0; i < 28; i++) {
    let k = (f32(i) + 0.5) / 28.0; let turn = f32(i) * 2.39996;
    let w = 1.0 - k * 0.6;
    sum += edge(uv + vec2f(cos(turn), sin(turn)) * sqrt(k) * rounding / size) * w; all += w;
  }
  return sum / all;
}
fn paint(uv: vec2f) -> vec4f {
  let s = round_edge(uv);
  let d = abs(s);
  let beat = 1.0 - flicker * noise(vec2f(time * 14.0, 1.0));
  let core = smoothstep(width * 0.5 + 1.4, max(width * 0.5 - 1.4, 0.0), d);
  let past = max(d - width * 0.5, 0.0);
  let halo = clamp((exp(-past / (reach * 0.2)) * 0.6 + exp(-past / reach) * 0.3) * glow * beat, 0.0, 0.92);
  let c = layer(uv);
  let light = mix(color.rgb, vec3f(1.0), core * 0.8);
  let a = max(core * beat, halo * mix(1.0, 0.45, smoothstep(0.0, 6.0, -s)));
  let inside = smoothstep(1.0, -2.0, s) * c.a;
  let me = vec4f(c.rgb * body, inside);
  let out = a + me.a * (1.0 - a);
  return vec4f((light * a + me.rgb * me.a * (1.0 - a)) / max(out, 0.001), out);
}
```

## Copies that open like a fan

On the cut-out. `open` goes 0 to 1 at the top of a jump and back: two programs one after the other, the first
without `hold`, or work it out from `time` in the code.

```wgsl
//! spill
//! history 8 every 0.0667 sharp
//! param open 0..1 = 1
//! param spread 0..0.2 = 0.072
//! param first color = #ffdb29
//! param middle color = #ff406b
//! param last color = #4733f2
fn paint(uv: vec2f) -> vec4f {
  var c = layer(uv);
  if (open < 0.004) { return c; }
  // Measured by the width, so the row has the same slope on a tall picture.
  let fall = 0.0028 * size.x / size.y;
  for (var n = 1; n < 7; n++) {
    let i = f32(n);
    let b = before(0.0667 * i * open, uv - vec2f(spread * i, fall * i * i) * open);
    let k = (i - 1.0) / 2.5;
    let hue = mix(mix(first.rgb, middle.rgb, min(k, 1.0)), last.rgb, max(k - 1.0, 0.0));
    let ink = hue * (0.72 + 0.5 * lum(b.rgb));
    // Behind what is there: where this copy is not, nothing is tinted.
    let back = smoothstep(0.35, 0.65, b.a) * (1.0 - c.a);
    c = vec4f((c.rgb * c.a + ink * back) / max(c.a + back, 0.001), c.a + back);
  }
  return c;
}
```

## Turned to dust

On the cut-out, above `output:"background"`. Move `gone` 0 to 1.

```wgsl
//! spill
//! param gone 0..1 = 0
//! param bits 2..12 = 4
//! param wind -0.5..0.5 = -0.2
//! param lift -0.5..0.5 = -0.08
fn paint(uv: vec2f) -> vec4f {
  let p = uv * size;
  let grain = noise(p / 5.0) * 0.5 + fbm(p / 70.0) * 0.5;
  let away = clamp(gone * 3.1 - uv.y * 1.6 - grain * 0.6, 0.0, 1.0);
  let push = vec2f(wind, lift) * away * away * (0.3 + hash(floor(p / bits)));
  let c = layer(uv - push);
  let bit = step(away * 1.15, hash(floor(p / bits) + 7.0));
  return vec4f(c.rgb, c.a * bit);
}
```

## Look at it moving

A still hides the common faults. `look {mode:"frames", from, to}` over ten frames in a row, at the fastest
part: does the edge crawl, does a line slip off the body, does a hand or a far person flicker? Mend the
area first (`points`, `keep`, `drop`), then the look.
