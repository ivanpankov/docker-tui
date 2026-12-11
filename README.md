# Docker TUI

A terminal UI for supervising a Docker engine: containers, images, networks, and volumes in one
keyboard-driven screen. Built with [Ratatui](https://ratatui.rs) and
[Bollard](https://github.com/fussybeaver/bollard), talking to the engine's HTTP API directly — no
`docker` CLI subprocess involved.

```
 1 Dashboard ·  2 Containers  · 3 Images · 4 Networks · 5 Volumes

  NAME              IMAGE             STACK      STATE      STATUS
  web               nginx:latest      app        running    Up 3 minutes
  db                postgres:16       app        exited     Exited (0)

 1-5: tab · Tab: cycle · ↑↓ j/k · PgUp/Dn · Enter: details · r: refresh · q: quit
 s: start · t: stop · p: pause · u: unpause · K: kill (confirm) · d: remove (confirm)
```

## What it shows

Five tabs, each with a full-screen detail view behind `Enter`:

- **Dashboard** — resource counts, host facts (OS, kernel, CPUs, memory), and engine details
  (version, root directory, storage/logging drivers, volume and network plugins).
- **Containers** — name, image, state, status, grouped under one foldable header per stack
  (with its container count and how many are running); standalone containers follow the
  stacks. Folds persist across refreshes. Detail splits into four sections: *Details*
  (status, published ports, mounts, connected networks), *Logs* (recent stdout+stderr), *Inspect*
  (pretty-printed `docker inspect` JSON), and *Stats* (one-shot CPU and memory).
- **Images** — ID, tag, size, age. Detail shows image metadata, the Dockerfile directives
  (`CMD`, `ENTRYPOINT`, `ENV`, `WORKDIR`, `USER`, `EXPOSE`, `VOLUME`, `SHELL`, `ONBUILD`), and the
  layer list.
- **Networks** — driver, stack, IPv4/IPv6 subnet and gateway. Detail adds scope, attachable and
  internal flags, and the containers attached to the network with their endpoint addresses.
- **Volumes** — driver, mount point, stack, created. Detail lists which containers mount the
  volume, where, and whether read-only.

Stacks are read from `com.docker.stack.namespace`, falling back to
`com.docker.compose.project`, so Swarm services and Compose projects both group correctly.

Lists refresh every 5 seconds in the background, and `r` forces a refresh immediately. Failures
surface as a dismissible popup rather than tearing down the UI.

## Requirements

- Rust 1.85 or newer (the crate is on edition 2024)
- A reachable Docker engine

## Install

```sh
git clone https://github.com/ivanpankov/docker-tui
cd docker-tui
cargo install --path .
```

Or build and run in place:

```sh
cargo run --release
```

## Connecting to an engine

The endpoint is resolved the same way the `docker` CLI resolves it: `DOCKER_HOST` when it is set,
otherwise `unix:///var/run/docker.sock` (`npipe:////./pipe/docker_engine` on Windows). The
resolved endpoint is shown on the Dashboard.

```sh
DOCKER_HOST=tcp://10.0.0.5:2375 docker-tui
```

The engine is pinged once at startup, so an unreachable or misconfigured endpoint fails with a
single clear error instead of a stream of failed background polls.

## Keys

### Any list screen

| Key | Action |
| --- | --- |
| `1`–`5` | Jump to Dashboard / Containers / Images / Networks / Volumes |
| `Tab` | Cycle to the next tab |
| `↑` `k` / `↓` `j` | Move the selection (scroll the text on Dashboard) |
| `PgUp` / `PgDn` | Page by one screenful |
| `Home` / `End` | First / last row |
| `Enter` | Open the detail view for the selected row |
| `r` | Refresh now |
| `q` / `Esc` | Quit |

### Containers list

| Key | Action |
| --- | --- |
| `s` | Start |
| `t` | Stop |
| `p` | Pause |
| `u` | Unpause |
| `K` | Kill — asks for confirmation |
| `d` | Remove — asks for confirmation |
| `Enter` / `Space` | On a stack header: fold or unfold the stack |
| `←` `h` / `→` `l` | Fold / unfold the stack (from a member, `←` folds its stack and jumps to the header) |

Lifecycle keys act on one container and do nothing on a stack header. `K` is deliberately Shift-K: plain `k` is vim-style *up* and must never be destructive.

### Any detail screen

| Key | Action |
| --- | --- |
| `Esc` / `q` | Back to the list |
| `↑` `k` / `↓` `j`, `PgUp` / `PgDn`, `Home` / `End` | Scroll the panel or table |
| `r` | Refresh (also re-fetches the open logs, inspect, or stats section) |
| `1`–`4` | Containers only: Details / Logs / Inspect / Stats |
| `d` | Images: remove the image (asks for confirmation). Volumes: remove the volume |

### Dialogs

| Key | Action |
| --- | --- |
| `Enter` / `y` | Confirm the pending action |
| `Esc` / `n` / `q` | Cancel |
| `Esc` / `Enter` / `Space` / `q` | Dismiss an error popup |

## Guardrails

Destructive operations are hard to fire by accident:

- `K` (SIGKILL) and `d` (force-remove) on the containers list open a confirmation dialog naming
  the exact container, captured when the key was pressed — a background refresh that reorders the
  list cannot change what the dialog acts on.
- Deleting an image requires its inspect data to have loaded, then a confirmation.
- Deleting a volume is only offered once the mount list has loaded and shows no container using
  it. If the engine still refuses, the rejection is rewritten into advice you can act on.
- While a command is in flight the shortcut is blocked, so a second keypress cannot queue a
  duplicate.
- A panic hook restores the terminal before the backtrace prints, so a crash never leaves you in
  raw mode on the alternate screen.

## Project layout

```
src/
  app/       event loop, terminal setup, key handling, UI state
  docker/    Bollard wrapper; maps API responses into UI row types
  events/    event and command types shared by the loop and the worker
  runtime/   background Docker worker and the blocking terminal reader
  ui/        rendering, one module per tab plus shared chrome and widgets
tests/
  render_snapshot.rs   golden-file render test over every screen
  smoke_live.rs        exercises every client call against a real daemon
```

The UI thread never performs I/O: it sends `WorkerCommand`s to the Docker worker and consumes
`AppEvent`s from it, so a slow engine call cannot stall a redraw.

## Development

```sh
cargo fmt --all
cargo clippy --all-targets
cargo test --all-targets
```

Clippy is denied rather than warned (see `[lints.clippy]` in `Cargo.toml`), and CI runs with
`RUSTFLAGS=-D warnings` — the tree is expected to stay clean.

`tests/render_snapshot.rs` renders every screen, detail panel, sub-tab, and modal into a fixed
140x45 buffer and diffs it against `tests/snapshots/screens.txt`. After an intentional visual
change, regenerate the golden file:

```sh
UPDATE_SNAPSHOTS=1 cargo test --test render_snapshot
```

`tests/smoke_live.rs` is ignored by default because it needs a real Docker socket. Run it after a
`bollard` bump to confirm the wire types still deserialize:

```sh
cargo test --test smoke_live -- --ignored --nocapture
```

## License

MIT — see [LICENSE](LICENSE).
