# Pictures you draw

A picture from words, made by the Codex app the person is signed in to, for something no file, clip
or shape can give: a character, a place, the drawings of a movement. `project draw` puts it in the
project's media; an image layer puts it in the video.

```json
{"tool":"project","action":"draw","name":"rider","options":{"words":"A man on a low orange motorcycle, seen from the front, leaning into a turn. Flat cel paint, few lines, a dark empty hall behind him."}}
{"tool":"project","action":"draw","name":"rider","options":{"from":"rider try 1","words":"The helmet is perfectly round. His brows are lower."}}
{"tool":"edit","ops":[{"op":"add_layer","layerType":"image","name":"rider","properties":{"src":"<src of the answer>","x":0,"y":0,"width":1920,"height":1080}}]}
```

- `name` says what it is. Each call with the same name is the next try: `rider try 1`, `rider try 2`.
- `from` is the try to change: say only what changes, and the rest stays. Do that rather than starting
  over when the person likes most of it.
- `like` holds up to 4 pictures of this project to go by (its drawing style, a face, a place). Say in
  `words` what to take from each. Another video's pictures cannot be used.
- The picture gets the shape of the video. One takes about 30 to 60 seconds; up to 4 are drawn at
  once. "Still drawing" with `next:` means the same call again gives the finished one.
- The person allows it once for each video, since words and pictures leave their Mac. Without Codex
  the answer says so: use what they have, and do not go around it.

## A movement, and drawings you make yourself

The person sees every try as it is done.

```json
{"tool":"project","action":"draw","name":"he leans","options":{"from":"rider try 2","step":3,"words":"He leans further to the left. The hall tilts with him."}}
{"tool":"notes","action":"making","text":"the map","fields":{"folder":"/Users/me/film/map-drawings","plays":12}}
```

- `step` numbers the drawings of one movement (1 to 60). The newest try of each step is the one used.
- The person sees every try in a row with the first sentence of its `words` under it, so say there what
  changes ("A visor over his eyes."). They click a spot and write: the note starts with
  `[About the drawing "rider try 2", at the spot 25% from its left and 10% from its top]`. Draw the next
  try from that one.
- `making` is for pictures you make with tools of your own: name their folder once, before the first
  one. `plays` is drawings a second and makes them one movement, in the order of their file names.
  Only picture files right in that folder are read. Without `fields` cecil stops looking there.

## Before you show one

- Look at it large: hands, eyes, wheels, letters that are none, and whether it is like a known
  character. Change the design when it is.
- Draw one still and get the person's yes before any movement. Then draw each pose `from` the still.
- An animated film's frame is simple. Measured on real ones: about half of the frame has no line in
  it, a subject has one flat color and one darker shade for each part, one thing is strong in color,
  and only a lamp glows. Pictures that looked cheap or overdone had shine, soft shading, glowing edges
  and small detail everywhere, so name those as things to leave out.
- Give one of the project's own finished pictures in `like`, so that every shot is from the same film.
- Never a real person, a known character or a maker's style by name.
