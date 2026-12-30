# Effects: one look on any clip

An effect holds the steps of a look, not finished layers, so its cut-out is made again for each clip.
Most people know nothing about effects: put one on, show it, and say in plain words what they can change.

## Use one

```json
{"op":"use_piece","piece":"Neon outline","clip":"Shot","values":{"who":[54,42],"color":"#ff3d9a"}}
```

- `project {action:"manage", options:{resource:"pieces", action:"list"}}` lists them with their settings.
  With cecil: **Neon outline**, **Color copies**, **Turn to dust**, **Scribbles** (drawn round a jump),
  **Finish the word** (a line shoots up and becomes the last letter), **Pop before the cut** (`clip` is the
  *second* shot: its person pops up over the end of the first).
- `clip` is a video or picture that is already in the video. Left out: the scene's only one.
- `who` is a spot on the person, in % of the picture; `{point:[54,42], at:1.3}` is a spot at a second of
  the file. Left out: everyone found. Several people in the shot: ask which one, or pick the one the
  request is about. Take the spot at a second where that person stands clear of the others (`at`), or only a
  part of them, such as a shirt, may be found.
- `who` can be a list: a spot for each thing that belongs to the person (what they hold too), and
  `[x%,y%,w%,h%]` boxes for thin things such as a pole (kept where they stand out from what is behind):
  `"who":[[54,70],[68,53],[66,56,1,9]]`. Look at the cut-out close up (`look {mode:"zoom"}`).
- Finish the word: a ball seen from the side flies an arc. Put `place` well to the side the ball flies to,
  with room above the word: the line then goes over and down into the letter. Near above the start it
  goes straight up.
- A moment is a second of the clip, or a share of it (`"35%"`). Put it on the peak of the motion.
- An effect that follows something real (a ball, a jump) needs its real path: step through the frames
  around the moment (`look {mode:"frames", from, to, every:1}`), then set `from`, `place` and the moment by
  what you saw. After it is on, step through the same frames again.
- Pop before the cut: two shots that belong together. A person cut off by the bottom edge looks right with
  `rise` 0.6; one shown whole seems to float. A next shot with a look of its own (a grade, blur) needs the
  same look on the still, or its color jumps at the cut.
- A cut-out may still be being made: nothing of the effect is saved then. Send the same edit again.
- A second effect goes on top of the first. Two people in neon are two effects, the second with `dark:0`.
- One undo takes the whole effect away.

## Change one

The receipt gives its name and settings. Only what you send changes; `null` is the default again.

```json
{"op":"use_piece","change":"Neon outline","values":{"glow":2,"width":8}}
```

"Less rough" is `smoothness`, "softer" is `glow`. Tell the person two or three things they can change.

## Save your own

Make the look once with plain ops ([programs](programs.md)). When it is good, save its steps, with a
blank where the clip or a choice goes:

```json
{"action":"manage","options":{"resource":"pieces","action":"save","name":"Red sheet",
 "description":"a sheet of color over the shot",
 "settings":[{"name":"color","kind":"color","say":"Color","default":"#ff2200"}],
 "steps":[
  {"op":"add_layer","layerType":"rectangle","name":"sheet","start":"$clip.start","duration":"$clip.length",
   "properties":{"x":"$clip.x","y":"$clip.y","width":"$clip.width","height":"$clip.height","fill":"$color","opacity":0.5}},
  {"op":"reorder_layer","layer":"sheet","above":"$clip"}]}}
```

- The clip gives `$clip`, `$clip.x`, `.y`, `.width`, `.height`, `.rotation`, `.scale_x`, `.scale_y`, `.start`, `.length`, `.kind`, `.src`,
  `.offset` and `.short` (the shorter side).
- A setting's `kind` is `person`, `color`, `number` (with `min` and `max`), `words`, `moment` or
  `spot` (`[x%, y%]`). Three to
  five are enough, each with a default that already looks good. `say` is what a person reads.
- `$name.x` and `$name.y` are the numbers of a spot; `$name.start` and `$name.last` are a word without its
  last letter, and that letter.
- A text that starts with `= ` is a sum, worked out from left to right: `"= $clip.start - 0.4"`.
- `"$glow"` alone is the value; inside a text it is written in. A `person` nobody gave leaves its field out.
- Name each layer the steps make. cecil puts the effect's name before it, so two never mix.
- In a program use sizes of a picture 1080 high, times `min(size.x, size.y) / 1080.0`: it then looks the
  same on every clip.
- Try it on three very different clips before you call it done.
