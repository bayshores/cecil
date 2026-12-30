# Mixing the song for the picture

A video cut to music gets two versions: the song as recorded, and your remix. The person hears both
over the same picture and picks. A calm or a talking video keeps its song clean (`duck_audio` is all
it needs). The song is placed first (`fit_music`, [sound](sound.md)); the remix answers the cut.

## Find the mix in the picture

1. Look at the cut (`look`), and write down the 2 to 4 moments where something in it really changes:
   a light goes out, someone is alone, a hand lets go, the same room is empty now.
2. For each, ask what the person should notice in the song. `notes {action:"try", kind:"sound"}`
   without `ops` says when each part plays; a part that is not playing cannot stop.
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

## Cut the song up: `remix_song`

For a remix the person asks for: pieces of the song, its four parts apart, in a new order on its own
bars. Its tempo and key stay, so it is still that song.

```json
{"op":"remix_song"}
{"op":"remix_song","pieces":[{"from":17,"bars":8,"why":"The hook comes first"},{"from":25,"bars":8,"parts":"drums bass other","why":"The beat alone"},{"from":41,"at":9,"bars":4,"parts":"vocals","why":"The verse over the hook's beat"}]}
{"op":"remix_song","pieces":[{"from":17,"at":"8:9","steps":8,"parts":"drums bass","hits":[[1,1,2],[4,1,1],[5,9,1,0.6],[7,1,2]],"why":"A stumble before the verse"}]}
{"op":"remix_song","drop":["p3"]}
```

1. Without `pieces` it answers the map: bars, sections, the bars where each part plays, the words.
   A part that is silent there has nothing to give.
2. Lay whole stretches first: 4 or 8 bars, from start to end. That is the ground and no remix yet: a row of
   whole stretches is a shorter version of the song. Then play on top of it, bar by bar (below).
3. `from` is a bar of the song, `at` a bar of the remix; `"9:13"` is step 13 of the 16 in bar 9. A
   later piece takes the place of what its `parts` played there; `off:true` makes them silent.
4. `hits` chop a piece: `[step it plays at, step it takes, steps long, gain?]`. Bass notes ring until
   the next hit and hats go on under drum hits, so a chop leaves no hole.
5. Pieces that follow each other in the song join untouched. `gain` `[1,0]` falls, `echo` rings out
   in the song's tempo, `speed` 0.5 to 2 bends the pitch too, `reverse` pulls into the next bar,
   `clean:true` takes out the drums that leaked into a voice that will stand alone. `filter`
   `{"above":[30,1200]}` sweeps the low end away, `{"below":[400,16000]}` opens a dull sound up.

6. The person watches the pieces land on the big picture: lay two to four per call, in the order they
   play, each `why` in words a listener understands. When the song has no steady beat, ask what to do.

7. The answer names what sounds wrong: `fix at 45.6 s (bar 24.75, 0.46 s): nearly silent`. Fix each
   before you show it: a hole the song does not have, a sung word cut off, a place louder than the song
   ever gets. The person sees a red frame there, and `check` holds the final (`remix_fault`; waive it
   only for a stop the person wants). It cannot hear if the remix is good, and misses some cut words.
8. It also counts the singing and the lines heard twice. That is taste: a special voice is best rare.

A message that starts with `[Piece p3 of the remix]` is about that piece: change it by its id.
`[The original song, 20.0 to 40.0 s]` points at the recording, in its own seconds and not the video's.

What people heard as mistakes: two drum fills over each other; one voice used in too many places; a
short spoken line that was moved, cut or turned up (leave it as it is); a hole where the song has none.
`fit_music` does not cut a remix: lay the pieces so it ends with the video. After it, `detect_beats`.

Parts from two places of the song go together when their chords do: the map says where its phrases
start, and the answer names a clash with the bar that fits.

How people liked it best: the ground is long stretches from places that are far apart, the singing of one place
over the drums of another. On it about every second bar has a small cut inside: the bass plays a line of its
own for a bar, made of short notes of one bass bar (`hits`), then the drums answer in half a bar, and the next
time both do something else. The bars between are left whole, so the groove goes on. The part everyone knows
comes early, and what comes back at the end is changed. A special voice is heard once.

## A build-up, a drop, an ending

You cannot hear the remix, so the answer gives it in numbers: how loud each bar is, whether anything
rises into a jump, how it ends. Read them against what you wanted. They are facts and no faults.

- **A build-up** goes somewhere: each bar is a step on from the one before. The low end leaves and stays
  away until the drop, a sound opens up, cuts get twice as short, a voice is left alone, a riser of your
  own climbs (`make_sound`). One or two of these, over the bars that are left, another choice each time.
  A sweep that takes the low end away also makes it quieter, so something else has to grow by more. The map
  names the steps where kick, snare and bass notes begin: a roll is made of the snare's step, not of a kick without its low end.
- **A drop** is as big as what was missing just before it. It brings back all of that at once, on bar 1 of
  a phrase. A later one needs something the earlier one did not have, or the first one gives less.
- **An ending** is chosen. The recording's own last bars are often a fade-out: after its quiet part they
  close the song, after a loud part they sound like it broke. A last hit that rings (`echo`), or parts
  that leave one by one, end a loud remix.

- **What comes back** has changed: the hook over other drums, its second half first, one line left out, a
  new answer from another part. The song has more bars than you have used, so look there before you play a
  stretch again. The answer names every stretch that is heard twice unchanged.
- **From one stretch into the next** something leads: a voice that finishes its line over the new drums, chords
  that enter two bars early, an echo, a bass that stays. The answer names the bars where every part changes at
  once. One such cut is an effect, one at every section makes the remix sound like a row of blocks.

People called these weak: four flat bars before a drop, three drops of the same size, a loud part that
fell into the recording's fade-out, and a last drop put together from parts they had just heard.

## Let the person pick

A song that is cut up is in the video already: `notes {action:"try", kind:"sound", detail:"..."}` without
`ops` plays the recording and the remix over the same picture. For a smaller change send its `ops`:

```json
{"tool":"notes","action":"try","kind":"sound","detail":"The drums wait until the door opens.","ops":[{"op":"mix_song","from":12,"to":16,"lanes":{"drums":0},"why":"Nobody is in the room yet"}]}
```

- cecil makes the clean version and plays both equally loud. `ops` may hold other sound ops too:
  `duck_audio`, a `make_sound` that takes over where a part stops, volume or filter moves.
- A remix is heard whole (120 s at most), with the names of the song's parts over its wave.
- `detail` is what the person reads: what they will hear, in one or two plain sentences.
- Of a smaller change they hear 4 s before the first to 4 s after the last (40 s at most, or `from`, `to`).
- The picked version is then in the video. "Original" means it: no remix later without a new ask.

## Not the same remix again

`notes {action:"try", kind:"sound"}` without `ops` also lists what your last videos did with their songs.
If your plan reads like one of them, look at the picture again: the same stop before the same hit is
what makes remixes boring. `song_move` (gap, stutter, reverse, muffle, tape stop, echo out) is for a
person who asks for exactly that.
