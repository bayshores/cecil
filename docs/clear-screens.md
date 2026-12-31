# Clear screens

Rules for every screen of the app, so that nobody has to work out what is going on. Each one is here
because a screen broke it. Looks, sizes and movement are in
[rust-gpui-ux-spec.md](rust-gpui-ux-spec.md).

Before drawing or building a screen, write one sentence for each of these. If one is hard to write,
the screen is not clear yet.

1. What is going on right now?
2. What does the person do next, if anything?
3. What happens after they do it?

## The rules

| Rule | Do | Not |
| --- | --- | --- |
| C1 One question at a time | One question on a screen, in its biggest words | A question in the panel and another in a card over it |
| C2 There is always a way out | "None of these", "You decide" and their own words, for every question | A list where nothing fits |
| C3 One place for the work | What the agent does, what comes next and Stop stand right over the message box, which is one line; the rare things are behind its "+" | Five pieces on top of each other, or six equal buttons in one box |
| C4 Say what comes next | "Next, I'll show you video ideas to pick from." | "Working", "Writing plan" |
| C5 A button says what it does | "Save video", "Send after this" | "OK", "Queue", "Steer" |
| C6 Show it | A picture from before and one from after | Only "I changed the title" |
| C7 Short first | The first lines, then "Read the rest"; a question at the end stays in sight | A wall of text |
| C8 The rare things one step away | One main button, the rest behind one more click | Eight formats of equal weight |
| C9 Other videos wait their turn | One line with "Answer now", never in the room of the message box | Their whole question over this video |
| C10 Only what works now | No Export while the video is empty | A button that does nothing yet |
| C11 No accidents | An answer, a stop or a delete needs a click, or a key with Cmd | A single letter that approves |
| C12 Plain words | "I made a rough version of your video." | Codes, file paths, "checkpoint", "rev 12" |
| C13 The smallest window | Stop, Send and every answer in view, or one scroll away | A message box below the edge |
| C14 Three levels | One very large number, word or picture leads; then the parts, each with its own picture or number; then plain rows | A list where every line has the same size and weight |
| C15 Only what is true | A number is what the button beside it really changes; a setting is read by the code it names | A size counted in another folder, a choice nobody reads |

Power stays: a rule may move something one click away, never take it out. The keyboard, VoiceOver and
the commands (`Cmd+K`) still reach it.

## How to check a screen

1. Take its picture with made-up content: `cecil --snapshot screen.png --fixture <name>`, dark and
   light, at 1280x800 and 640x520. Add a fixture when none shows it.
2. Show only the picture to a reader who knows nothing about cecil (a new agent with no notes and no
   tools). Ask the three questions above, and which button is the main one.
3. A wrong or unsure answer is a fault of the screen. Change the screen, not the question.
4. Try it with real content too: a request of 1,400 characters, an answer of 3,000, a long video
   name, three agents at once, two videos that ask.

`cargo test --locked -p cecil-ui` checks C1, C3, C7, C9 and C11, and that the message box stays in view
on every fixture (C13). The other rules need the reader.
