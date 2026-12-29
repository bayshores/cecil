# Mixing the song for the picture

A video cut to music gets two versions: the song as recorded, and your remix. The person hears both
over the same picture and picks. A calm or a talking video keeps its song clean (`duck_audio` is all
it needs). The song is placed first (`fit_music`, [sound](sound.md)); the remix answers the cut.

## Find the mix in the picture

1. Look at the cut (`look`), and write down the 2 to 4 moments where something in it really changes:
   a light goes out, someone is alone, a hand lets go, the same room is empty now.
2. For each, ask what the person should notice in the song. Listen to what it has there:
   `inspect {targets:["layer:<song>"]}` and its sections; a part that is not playing cannot stop.
3. Pick the part that says it, and what it does. The parts are instruments you play, not switches:
   - `drums` carry the walk. Without them time hangs; back alone, before the rest, they announce.
   - `bass` is weight. Taken out, the picture floats; it can come back later than the drums.
   - `vocals` are a person. Alone they come close; sinking (`[1,0.2]`) they leave room for a sound.
   - `other` is the place: chords, strings, guitars. Alone it is a memory of the song.
   - A list moves: `[0.2,0.5,1]` grows, `[1,0,1,0]` breaks up, `[0,0,1.4]` waits and then leans in.
4. Say why in one sentence about the picture. "For more energy" is no reason: leave that change out.

What the cut does not ask for stays as recorded. Two changes a person remembers beat eight.

```json
{"op":"mix_song","from":"bar 5","to":"bar 7","lanes":{"drums":0,"bass":[1,0]},"why":"The lamp goes out and only the window is left"}
{"op":"mix_song","from":"bar 7","to":"bar 8","lanes":{"vocals":[0.3,1],"drums":0},"why":"She turns around, before we see what she sees"}
```

## Let the person pick

```json
{"tool":"notes","action":"try","kind":"sound","detail":"The drums wait until the door opens.","ops":[{"op":"mix_song","from":12,"to":16,"lanes":{"drums":0},"why":"Nobody is in the room yet"}]}
```

- cecil makes the clean version and plays both equally loud. `ops` may hold other sound ops too:
  `duck_audio`, a `make_sound` that takes over where a part stops, volume or filter moves.
- `detail` is what the person reads: what they will hear, in one or two plain sentences.
- Without `from` and `to` they hear 4 s before the first change to 4 s after the last (40 s at most).
- The picked version is then in the video. "Original" means it: no remix later without a new ask.

## Not the same remix again

`notes {action:"try", kind:"sound"}` without `ops` lists what your last videos did with their songs.
If your plan reads like one of them, look at the picture again: the same stop before the same hit is
what makes remixes boring. `song_move` (gap, stutter, reverse, muffle, tape stop, echo out) is for a
person who asks for exactly that.
