# Testing

How cecil is tested in the pure-Rust workspace. Every feature and its evidence is recorded in
[COMPATIBILITY.md](../COMPATIBILITY.md).

## Running the tests

```sh
cargo test --locked -p <crate>                                           # tests for a crate you touched
cargo test --locked --workspace                                          # full Rust workspace test suite
cargo fmt --all -- --check                                               # formatting check
cargo clippy --locked --no-deps --workspace --all-targets -- -D warnings # zero-warning clippy gate
```

All tests run with zero Node.js dependency and use isolated temporary data directories (never your
real workspace or running app). In CI (`.github/workflows/ci.yml`), tests split across six jobs:

- **`fmt-and-guards` (Linux):** zero em-dash (U+2014) scan, repo-rules guard (zero legacy JS
  directories, strict Cargo layer checks, valid markdown links), code health, unused dependencies
  (`cargo machete`), and `cargo fmt --all -- --check`.
- **`core-engine` (Linux):** pure-Rust Layer 1 and Layer 2 crates (`cecil-schema`, `cecil-geom`,
  `cecil-text`, `cecil-program`, `cecil-anim`, `cecil-audio-plan`, `cecil-ops`, `cecil-blocks`, `cecil-quality`,
  `cecil-store`, `cecil-parity`).
- **`clippy` (macOS):** full workspace clippy with `-D warnings`.
- **`render-audio-ml` (macOS):** Metal GPU compositor, audio DSP, local ML, and macOS platform
  bridges (`cecil-render-gpu`, `cecil-audio`, `cecil-ml`, `cecil-platform`), plus the two
  `cecil-parity` tests that need Metal: golden pictures and the cost of real tool calls.
- **`agent-server-mcp-cli` (macOS):** agent service, HTTP/SSE/WS server, MCP surface + 5,800-token
  budget check, and CLI (`cecil-agent`, `cecil-server`, `cecil-mcp`, `cecil-cli`).
- **`gpui-ui-snapshots` (macOS):** native GPUI desktop UI, unified binary dispatch, and offscreen
  Metal PNG snapshots (`cecil-ui`, `cecil-app`).

## Code health

```sh
python3 scripts/code-health.py              # check; each problem says what to do
python3 scripts/code-health.py --update     # after removing old problems: lower the record
python3 scripts/code-health.py --self-test  # prove that each check still catches its problem
```

It fails on new files over 1,000 lines, functions over 200 lines, copied functions, public code
that nothing uses, and a few banned patterns. Tests do not count, except for copies.
`scripts/code-health.json` records the problems that were there first: they may shrink, not grow.
When you fix or move one, the check fails until you run `--update` and commit the record, so that
it cannot come back. `--update` never raises a number. To raise one, edit it by hand and add the reason under `why`,
with its section and key: `"files crates/cecil-agent/src/look.rs": "The reason."`

## Frozen parity and golden frames

`crates/cecil-parity` holds canonical fixtures captured from the archived JavaScript reference
(`archive/js-reference`), including 80+ golden PNG frames (`crates/cecil-parity/fixtures/golden-frames/`),
38 golden schema scenes (`crates/cecil-schema/tests/fixtures/golden-scenes.json`), a real legacy
Node workspace (`crates/cecil-store/tests/fixtures/legacy-store/`), and expected outputs for
geometry, text, animation, audio plans, ops, blocks, 63 moves, and quality rules:

```sh
cargo test --locked -p cecil-parity
cargo test --locked -p cecil-store --test legacy_roundtrip
```

`golden_gpu_parity` (macOS) draws every golden picture and fails when one differs more from its
reference than `crates/cecil-parity/fixtures/golden-frame-limits.json` allows. After a change you
meant to make, copy the new numbers from its message into that file.

## Performance and token budgets

- **Store and call efficiency (`O(1)` budget):** `crates/cecil-parity/tests/call_budget.rs` (macOS)
  makes real tool calls with 1 and 20 projects and holds them to
  `crates/cecil-store/tests/fixtures/perf-budget.json`. `crates/cecil-store/tests/perf_budget.rs`
  counts the store operations below them.
- **MCP tool-list token budget:** verifies the exact 10-tool catalog stays within the 5,800-token
  budget and matches its SHA-256 hash:

```sh
cargo test --locked -p cecil-mcp default_ten_tools_match_exact_catalog_and_token_budget -- --nocapture
```

- **Skill op-sheet sync:** verifies `skills/cecil/references/fields.md` covers every agent op:

```sh
cargo test --locked -p cecil-cli skill_fields_reference_lists_all_agent_operations
```

## Headless Metal UI snapshots

The native GPUI desktop app renders Retina PNG frames offscreen through Metal without opening a
window or stealing focus:

```sh
cargo test --locked -p cecil-ui --test headless_render
cargo run --release -p cecil-app -- --snapshot /tmp/cecil-snap.png
```

Pass `--drive <script>` to exercise clicks, drags, shortcuts, and motion strips offscreen, or set
`CECIL_KEEP_SNAPSHOT_DIR=/tmp/cecil-snaps` during `headless_render` to inspect every rendered screen.

Use `--drive -` with `--data-dir <folder>` to use the app step by step while an agent works in the
same folder: write a step, read `ok` or `no <why>`, look at the `shot`, write the next. It is silent
and shows no window. `files <path>` answers the next file chooser; `film <name>` to `cut` saves a
60 frames a second video of the window with the pointer in it (`glide x y ms` moves it like a hand).
The steps are listed at the top of `crates/cecil-ui/src/drive.rs`.

```sh
mkfifo /tmp/steps
tail -n +1 -f /tmp/steps | cecil --snapshot /tmp/shots --drive - --data-dir /tmp/cecil-data &
echo "shot home" > /tmp/steps
```

`ui_rules` (a `cecil-ui` unit test) reads the UI source for layout that shifts on hover or pick.
A line that must break a rule says why: `// steady-layout: allow <reason>`.

## Packaging verification

Build and verify the macOS app bundle without touching `/Applications/cecil.app`:

```sh
./scripts/package-macos-app.sh --out /tmp/cecil-verify.app
codesign --verify --deep --strict --verbose=2 /tmp/cecil-verify.app
/tmp/cecil-verify.app/Contents/MacOS/cecil doctor
/tmp/cecil-verify.app/Contents/MacOS/cecil --snapshot /tmp/cecil-snap.png
rm -rf /tmp/cecil-verify.app /tmp/cecil-snap.png
```

## Isolated media and ML tests

Tests never download models or play audio (`CECIL_VOICE_DOWNLOAD=0`, `CECIL_MUSIC_DOWNLOAD=0`,
`CECIL_LOOK_DOWNLOAD=0`, `CECIL_PAINT_DOWNLOAD=0`, `CECIL_DEPTH_DOWNLOAD=0`, `CECIL_DRAWN_DOWNLOAD=0`,
`CECIL_FOLLOW_DOWNLOAD=0`, no `cpal` playback during automated tests). Voice denoising (`nnnoiseless` RNNoise), audio mixing (`cecil-audio`), speech/song-band/burned-text/clip-damage checks
(`cecil-quality`, `cecil-agent`), soundtrack search (`soundtrack_finder.rs` with local HTTP and
`yt-dlp` stubs), and VP9 `.webm` cutout alpha decoding (`move_op.rs`) all run locally on generated
synthetic fixtures.
