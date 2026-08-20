# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Commands

```sh
cargo run                       # run against the local engine (DOCKER_HOST honoured)
cargo fmt --all -- --check      # CI gate
cargo clippy --all-targets      # CI gate; clippy::all is `deny` via [lints.clippy]
cargo test --all-targets        # unit + integration tests
cargo build --release
```

Single test / subset:

```sh
cargo test --lib scrolls                                 # substring filter; unit tests live beside the code
cargo test --test render_snapshot                        # one integration test file
cargo test --lib -- --exact app::state::tests::list_selection_pages_by_viewport_height
```

CI runs with `RUSTFLAGS=-D warnings`, so a warning is a build failure. The tree is currently clean
under both fmt and clippy — keep it that way rather than adding `#[allow]`.

### The two tests that need extra care

`tests/render_snapshot.rs` renders all ~20 screens (every list, every detail panel, the four
container sub-tabs, both modals, error banner, pending-action footer) into a fixed 140x45 buffer
and diffs against `tests/snapshots/screens.txt`. A single changed character fails it. This is the
safety net for refactors that are supposed to be visually neutral — run it *before* and after, and
only regenerate when a visual change is intended:

```sh
UPDATE_SNAPSHOTS=1 cargo test --test render_snapshot
```

`tests/smoke_live.rs` exercises every `DockerClient` call against a real daemon and is `#[ignore]`d
by default. It is the only thing that catches a `bollard` upgrade whose wire types no longer
deserialize, so run it after any dependency bump:

```sh
cargo test --test smoke_live -- --ignored --nocapture
```

## Architecture

Three concurrent parts, connected by two channels, with the constraint that **the UI thread never
performs I/O**:

```
input thread  ─┐                      ┌─→ WorkerCommand (mpsc, bounded 8) ─→ docker worker
(blocking      ├─→ AppEvent (mpsc, ───┤                                       (tokio task)
 crossterm)    │   unbounded)         └── AppEvent::Docker ←──────────────────────┘
docker worker ─┘        ↓
                  app::run loop  ──→  ui::draw(frame, &mut AppState)
```

- `app::run` (`src/app/mod.rs`) owns the loop: terminal setup, `AppState`, and dispatch. It blocks
  on one `AppEvent`, then **drains everything already queued before repainting** — a refresh pushes
  five events at once, and repainting per event meant five redraws per poll.
- `runtime::spawn_docker_worker` polls all five lists every 5s and services `WorkerCommand`s. Every
  call goes through the `forward()` helper, which sends one `DockerEvent` on success or an
  `OperationFailed { context, message }` on error. **`context` is load-bearing**: the UI matches on
  its exact string (`"inspect container"`, `"remove volume"`, `"list images after remove"`, …) to
  place inline error text and release in-flight guards. Changing a context string breaks that
  match silently.
- `runtime::spawn_input_forwarder` is a plain OS thread blocking on crossterm, exiting when either
  side dies (never spinning).
- `docker::DockerClient` is the only place that touches `bollard`. It maps API responses into the
  plain `String`-field row types in `docker/types.rs` — the UI never sees a bollard type, and
  missing values become `"—"` at this boundary, not in the renderer.
- `ui::draw` takes `&mut AppState` because **rendering is where real sizes are known**. It clamps
  every scroll offset and writes viewport row counts back into state (`table_viewport_rows`,
  `*_viewport_rows`) for the next PageUp/PageDown. `usize::MAX` is the "scroll to last page"
  sentinel that `Scroll::End` sets and the renderer resolves.

### State and its invariants (`src/app/state.rs`)

`AppState` is one flat struct per frame. Two patterns matter:

- **`*_ref` / `*_for_id` pairing.** Every async-loaded detail (`image_detail` + `image_detail_ref`,
  `container_logs` + `container_logs_for_id`, `volume_mount_users` + `volume_mount_users_volume`, …)
  carries the ID it belongs to. Arriving events are dropped unless the ID still matches the
  selection, and background list refreshes keep the stale value visible while re-fetching. Add both
  halves or the detail panel will show another row's data.
- **`clear_detail_state()` is the single teardown path.** Both `close_detail()` and
  `reset_tab_scroll()` funnel through it, so a new detail field cannot leak across screens by being
  cleared in one path and forgotten in the other. Add new detail fields there.

`scroll(Scroll)` resolves one keypress against whatever is actually focused (detail text panel,
detail table, dashboard text, or list selection) — don't re-derive that view/tab ladder at call
sites.

### Destructive-action flow

This is deliberately layered; preserve it when adding an action.

1. A key handler calls `request_container_lifecycle`, which for
   `ContainerLifecycleAction::needs_confirmation()` actions only stores a `PendingContainerAction`
   — the label is captured **at keypress time** so a background refresh reordering the list cannot
   change what the dialog claims to act on.
2. `classify_confirm_key` gives every dialog the same answer keys (`Enter`/`y` accept,
   `Esc`/`n`/`q` reject).
3. On accept, `dispatch_container_lifecycle` sends the command and arms an in-flight guard
   (`container_action_pending`) that blocks repeat keypresses. The guard is released **only** by
   `DockerEvent::ContainerLifecycleFinished`, which the worker emits on both success and failure
   paths — never clear it from `OperationFailed`, or an unrelated failing poll unlocks the shortcuts
   mid-command.
4. `k` is vim-up and must stay non-destructive; kill is `Shift-K`. Volume delete is additionally
   gated on a loaded, empty mount list (`volume_delete_enabled`), image delete on loaded inspect
   data.

### UI module layout (`src/ui/`)

`chrome` owns the frame (tab strip, footer, which view draws the body) and calls into view modules
qualified (`volumes::render_volume_detail`) so `draw` reads as a map of ownership. `text` holds
formatting/truncation helpers — use `truncate_to_display_width` for anything inside a bordered
panel so wide glyphs can't spill past the right border. `panel` holds the shared builders; every
confirmation uses `render_confirm_popup` so they look identical. One module per tab
(`dashboard`, `containers`, `images`, `networks`, `volumes`), each owning its list, detail, and
footer line.

## Conventions

- **Comments explain the why, and often what the previous version got wrong** ("The previous
  version swallowed both with `unwrap_or(false)` and kept looping, so a broken stdin turned into a
  busy spin"). Match that register — a comment restating the code is noise here.
- `unsafe_code` is `forbid`, `unused_must_use` is `deny`.
- Unit tests sit in `mod tests` inside the module they cover, named as sentences describing the
  guarantee (`lowercase_k_scrolls_up_and_never_kills`).
- Commit subjects are declarative sentences about the change ("Cut redundant Docker requests and
  redraws"); bodies explain the reasoning and, for refactors, how equivalence was verified.
- `DockerClient::connect` and `docker_endpoint_display` resolve the endpoint independently — the
  doc comments say to keep them in sync.
