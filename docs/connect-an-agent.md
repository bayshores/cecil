# Connecting an AI agent

How agents such as Claude Code, Codex and Antigravity drive cecil: the app's own prompt box, setup
for an agent's own app, the ten tools, the quality checker, and the `cecil` command line.

## In the cecil app

Nothing to install or set up: no plugin, no `cecil setup`, no terminal.

1. Open cecil. Home has a prompt box. Its agent menu lists the agent apps found on this computer:
   Claude Code (`claude`), Codex (`codex`), Antigravity (`agy`), with their models.
2. Pick one, type what you want, press Enter. You can drop or paste (`Cmd+V`) files and
   pictures in. cecil starts that program from your own install, one turn at a time (`claude -p`, `codex exec`, `agy acp`), with cecil's MCP server for that chat
   only. Your agent app's own settings files are not changed.
3. The dashboard follows the project the agent makes. Later messages, notes and Continue go on in
   the same chat; Stop ends a turn. A project with a video and no agent shows "Start agent".

- **Your subscription, your login.** The program signs itself in the way it always does. cecil has
  no login, never opens a credential file, and asks the app itself whether it is signed in
  (`claude auth status`, `codex login status`, an empty ACP session for Antigravity). When an agent
  is signed out, Home, the chat and Settings show its status and its sign-in command, with a button
  that opens Terminal, and cecil rechecks automatically when you switch
  back after signing in. Run `cecil doctor` (or `cargo run -p cecil-app -- doctor`) any time to check
  Rust/cecil, FFmpeg, ffprobe, Gifski, Swift helpers and agent sign-in from the command line.
- **What the agent may use.** cecil's ten tools only, unless "Read files and the web" is on in
  Settings, Agents. cecil never gives it a shell. Claude Code runs with
  `--strict-mcp-config` and no built-in tools; Codex runs in its read-only sandbox with its shell
  tool off.
- **Antigravity's limits.** `agy acp` has no switch for its own tools: cecil refuses every
  permission it asks for other than cecil's tools (and reads, with the setting on), but what you
  already allowed in Antigravity's own settings still runs without asking, and your own MCP
  servers stay available to it. cecil's server is named `cecil_app` there, so it cannot be mixed up
  with a `cecil` entry of your own.
- **Who watches and listens.** An agent that cannot, such as Claude, can ask a model that does
  (Gemini in Antigravity, or Codex with a model that hears) what happens in a stretch of the video,
  or what it sounds like. cecil sends only that stretch (60 s at most, as stills with its sound, or
  the sound alone) and the question, after you allow it for the video, and ends the turn when the
  model reaches for a tool. It counts toward your plan of that app. Pick the model, or Nobody, in
  the agent menu.
- **How often it asks.** Ask mode stops for you at the storyboard, the rough cut, color and sound,
  and before big steps. Auto mode goes on by itself where Settings, "Stop to check" says so; share
  links, deleting a video, overwriting an export, recording your screen and opening a Mac app to
  film it still ask. Switch beside the note box, or type `/auto` or `/ask`. An agent cannot switch
  it.
- **Commands.** `/` in the note box lists every command, the same list as `Cmd+K`.

The code: `crates/cecil-ui/src/stage.rs`, `crates/cecil-agent/src/chat.rs` (the chats),
`crates/cecil-agent/src/providers.rs` (each app's command line and output parser), and
`crates/cecil-agent/src/ready.rs` (found, version, signed in).

## Setup

For an agent you start yourself, in its own app.

**With the Mac app:** open Settings, Agents and click **Connect** beside the agent. That adds
cecil's MCP server to the agent and copies the cecil skill. After an app update cecil replaces the
skill copy by itself, unless you changed it: then the row says so, and **Update** keeps your copy
in `skill-backups` in cecil's data folder. **Install** beside Terminal command links `cecil` to the
app, so `cecil setup`, `cecil doctor` and the rest are always the app's version.

**From the terminal** using the installed app binary (or `cargo run -p cecil-app --`):

```sh
/Applications/cecil.app/Contents/MacOS/cecil setup --dry-run   # preview changes without writing
/Applications/cecil.app/Contents/MacOS/cecil setup             # connect Claude Code / Codex and copy the skill
```

`cecil setup` finds Claude Code (`claude`) and Codex (`codex`) on your PATH, lists every change,
and asks before making any. For each agent it registers cecil's MCP server with the agent's own
command (`claude mcp add --scope user cecil ...`, `codex mcp add cecil ...`) and copies the cecil
skill (`skills/cecil/`) to `~/.claude/skills/cecil` or `~/.agents/skills/cecil`. `--dry-run` only
prints the plan; `--yes` skips the question. It never opens an agent's settings or credential
files.

- **Claude Code plugin:** `.claude-plugin/` holds the plugin (the MCP server plus the skill) and a
  one-plugin marketplace: `/plugin marketplace add /path/to/cecil`, then `/plugin install cecil@cecil`.
- **Codex** finds the skill in this folder through `.agents/skills/cecil`, a link to `skills/cecil`.
  Codex may ask you to approve cecil's tool calls; in `codex exec`, which cannot ask, they fail. To
  let them run, add `default_tools_approval_mode = "approve"` under `[mcp_servers.cecil]` in your
  Codex config yourself (`cecil setup` does not change it).
- **Other MCP clients:** run `/Applications/cecil.app/Contents/MacOS/cecil mcp` (or `cecil mcp` once
  on `PATH`) as a stdio server. An agent without the skill reads the same guide with
  `library {topic:"guide"}`, and each reference with `library {topic:"guide", name:"edits"}` (the
  reference's file name).
- **Settings, Agents** has "Copy setup" for the exact MCP configuration. The
  agent keeps its own account; cecil never reads its login or tokens. An MCP client on a hosted
  instance can use `CECIL_SHARE_TOKEN` for a scoped file link or `CECIL_OWNER_TOKEN` for operator
  access.

**The skill.** [skills/cecil/SKILL.md](../skills/cecil/SKILL.md) holds the workflow,
the ten tools and the rules that matter most. The details are in
`skills/cecil/references/*.md`, read only when a task needs one; `fields.md` lists every op's
fields. `.github/workflows/ci.yml` checks skill links and `cargo test --locked -p cecil-cli
skill_fields_reference_lists_all_agent_operations` checks that `fields.md` matches the ops.

## The ten tools

| Tool | What it does |
|---|---|
| `status` | The project as an outline: one line per layer with a short code (`L3`), where the video stands (`direction:` and `next:`), the plan, check counts, notes from you (`inbox`) and your selection. Layers the agent already read and that did not change are counted, not repeated. |
| `edit` | A list of operations saved as one revision. Layers, scenes and animations can be named (`title`, `title.in`) or coded (`L3`, `A2`, `s1`). A misspelled name with one close match is fixed and reported; otherwise the answer says "did you mean". The answer is a receipt: new names and codes, what changed, animation times, check counts. A refused edit saves nothing, lists every failing operation and gives a code (`E2`); `edit {retry:"E2", fix:{"3":{...}}}` sends it again with only the fixes. |
| `check` | The quality checker: errors (gates) and warnings, each with what was measured, what is required, and a fix as edit operations. `check {fix:"auto"}` applies the fixes marked (auto) as one revision. |
| `look` | Images of the saved project: a `sheet` (12 frames, at least one per shot when the footage has cuts), one `frame`, a `zoom` on one layer, a `strip` across one animation, a `compare` with an older revision, only the frames that `changed`, a video layer's whole `source` frame with its crop and the subject boxes the agent marked (`mark_subject`), or the storyboard (`board`, 4 shots a page). Images are also saved under `<data>/agent/out/`. |
| `inspect` | Exact fields of up to 10 layers or animations, chosen by name, code or selector (`text[fontSize>40]`, `*[name~=title]`, `animation[kind=in]`). |
| `render` | A video file from the saved project: `start` (draft or final), `wait`, `status`, `cancel`. `out` picks the folder; it must be an absolute path (the `cecil` command turns a relative folder or `~` into one). |
| `library` | Operation fields and rules, easings, presets, fonts, imported media, effects, soundtrack search, footage search, inspire search, and the guide. |
| `history` | The agent's turns (edits grouped by time). `revert` undoes one turn and keeps later changes; `restore` brings back a saved revision, or one deleted scene. |
| `notes` | The plan and notes shared with you: `brief` (what you told the agent in the chat), `checkpoint` (a stop that waits for your answer), `answer` (your reply to a stop, recorded by the agent), `ask` (a question for you with 2 to 4 answers, shown in the app; the agent waits for your pick), `set_plan`, `add`, `reply`, `resolve`, `helper` (ask cecil to start a helper agent). Your notes reach the agent in every answer's `inbox`. |
| `project` | `list`, `create`, `open`, `duplicate`, `archive` (to Trash), and `import` of a local image, video, audio or font file (for a video, the answer lists the shots cecil found). |

Every tool runs through `crates/cecil-agent` (directly in-process or via `POST /api/agent/<verb>`
on `crates/cecil-server`), so the answers come from one place. The tool list is capped at 5,800
estimated tokens and verified by `cargo test --locked -p cecil-mcp
default_ten_tools_match_exact_catalog_and_token_budget`. An answer longer than about 8,000 tokens
is saved to `<data>/agent/out/<project>/`, and the agent gets its first three lines and the file
path.

## Quality checks

`check` runs all 170 rules in `crates/cecil-quality/` on each scene, with component copies drawn in
place. `library {topic:"rules", name:"quality"}` lists them for agents. Pixel rules (`contrast`,
`flashing`, and visual checks) render real frames via `crates/cecil-render-gpu`; the rest inspect
the timeline, saved transcripts, song-band sidecars, burned-in text, and clip damage directly.

- **Errors and warnings.** Errors are gates: a final render is refused while one stands.
  Warnings are shown only. A problem that lasts 2 samples or less is info: counted, not listed.
- **Fixes.** Each finding has `measured`, `required` and a fix: an edit operation when the
  checker can work one out, otherwise an instruction. Safe fixes are marked (auto).
- **Waivers.** `{op:"waive_check", code, target, reason}` accepts one finding on purpose.
- **Promises.** A scene's `assertions` (`visible_by`, `before`, `inside_frame`) are checked like
  rules.
- **Sound sync.** After a final render with sound, `av_offset` compares the audio and video start
  times in the file (45 ms early to 125 ms late, ITU-R BT.1359).

## The command line

The `cecil` command has the same verbs; `cecil --help` shows examples:

```sh
cecil status
cecil edit '[{"op":"update_layer","layer":"title","properties":{"fill":"#ff5500"}}]'
cecil look sheet                       # prints the path of the saved PNG
cecil check fix=auto                   # applies the fixes marked (auto)
cecil history revert T3
cecil notes add "Make the logo bigger" layer=logo --you
cecil render start quality=final out=~/Movies && cecil render wait
```

`--you` records the action as yours, so the agent sees it in its inbox. `--project <id>` acts on
that project instead of the open one, and `--json` prints the whole reply. These options go
before or after the verb. The client finds the server through `MOTION_API_URL` (with
`CECIL_OWNER_TOKEN` when needed), then the Mac app's own connection file (`runtime.json`), then
standalone local execution on the workspace data folder.

## Agents cecil starts

Besides the chat of the prompt box ("In the cecil app" above), cecil tracks connected and helper
agents in `crates/cecil-agent/src/crew.rs`, with per-part edit locks so parallel agents do not
overwrite each other's layers. You can pause or stop any of them in the app at any time. You write to one
agent, the one that leads: `/swarm` in front of your words asks it to share the work with helpers.
