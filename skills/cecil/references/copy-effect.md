# Copy an effect from a video

One sentence is enough ("this effect on my clip"). Copy how it is done, never their footage, words or logo.

1. `library {topic:"inspire", name:"save <link or full path>", take:"color: <the effect>"}`, and import
   the person's own clip. Links: YouTube, TikTok, Instagram. When Instagram asks to sign in,
   yt-dlp is usually old: offer to update it, else ask them to save the reel and give you the file.
2. Find it: `look {mode:"reference", ref}`. Then see it large: `look {mode:"reference", ref, from:3.2, to:3.6}`
   shows every frame, a longer stretch 12 of them, `crop:[x, y, w, h]` (%) a part of the picture.
3. Say where, what and when in one line each ([any-effect](any-effect.md)), with numbers: how wide the line
   is in % of the height, how many copies, how many frames it takes. When a saved effect is the same thing
   with other settings, use that one ([effects](effects.md)).
4. Build it on their clip. Put its peak on the peak of *their* motion, not at the reference's second.
   A plain layer that only carries a program gets `fill:"transparent"`: it shows its fill before the program starts
   and after it ends. Drawings on a bright shot need a thicker line, or the shot a little darker behind the person.
5. `look {mode:"versus", from, to, ref:"<name>@3.2"}`, two seconds or less: both large, one over the other.
   Name the biggest difference, fix it, look once more. Then save it as an effect.
