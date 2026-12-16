# steam-game-base

by autoGameFactory · gamesELO

A small Rust game base with physics that replays exactly the same every run, built so several coding agents can work on one game at the same time. For developers and agents who want to test gameplay headless before they ship to Steam.

[![ci](https://github.com/autoGameFactory-by-Gameselo-com/steam-game-base/actions/workflows/ci.yml/badge.svg)](https://github.com/autoGameFactory-by-Gameselo-com/steam-game-base/actions/workflows/ci.yml) [![licence: MIT](assets/badge-licence-mit.svg)](LICENSE)

## Quickstart

Needs [rustup](https://rustup.rs). The pinned Rust version (1.97.1) installs itself on first build.

```sh
cargo build --release --workspace
```

```sh
cargo run --release -p sim -- verify tests/replays/arena_180s.replay
```

```sh
cargo run --release -p sim -- record --seed 42 --seconds 180 --out my_run.replay
```

1. Build everything.
2. Run the headless replay check: replays the 3-minute golden run 3 times and compares a state hash every second (every 60 ticks).
3. Run the level headless with scripted play and record it.

Open the physics level in a window:

```sh
cargo run -p app
```

WASD or arrow keys move the player. Space jumps. F fires.

## How it fits

```mermaid
flowchart LR
  A["Agents"] --> D["agentd<br/>stdio, one token each"]
  D --> W["Own git worktree<br/>per agent"]
  D --> S["Headless sim<br/>on a pipe, no port"]
  W --> P["Pull request<br/>+ replay hashes"]
  S --> P
```

## What works today, and what's planned

| Area | Works today | Planned |
|---|---|---|
| Level | One arena from a JSON file with stable ids: 6 static colliders, a player, 24 crates, 2 destructible walls (27 rigid bodies) | More levels, level diff tool |
| Destruction | A wall hit above its impulse threshold breaks into 12 chunks; chunks sleep or are removed within 10 s | Pre-authored fracture shapes |
| Determinism | Fixed 60 Hz step, seeded RNG, explicit system order, hashes in stable-id order. The 180 s golden replay (two wall breaks) matches at all 180 checkpoints across 3 runs on Linux x86_64. CI also runs that replay under 4 shuffle seeds, in a test build with `bevy/debug` on | Windows hashes are measured in CI, not required |
| Agent API | `agentd` over stdio: per-agent tokens, read / sim-write / shared-write / build tiers, path jail, hash-chained audit log, offline build/test/verify jobs with no network on Linux, optional shared session with versioned changesets | Leases, `replay.bisect`, `render.screenshot`, async task polling, local HTTP transport |
| Features | `feat_level`, `feat_player`, `feat_destruction` run in the sim. `feat_pickup` and `feat_door` were added by two agents in parallel and pass their own tests | Wire pickup and door into the level |
| Game app | `cargo run -p app` opens the arena in a window. WASD or arrows move the player, Space jumps, F fires. Checked on Linux with software OpenGL, and the window stayed open on macOS with Metal | Windows run, Steam Deck check |
| Steam | Nothing Steam-related is in the repo | A `steam` crate behind a feature flag and a gated upload to a beta branch |

## Replays

A replay file holds the seed, the git commit it was recorded at, the Rust, Rapier and Bevy versions, the target, every input stamped with its tick, and the expected hash at every 60th tick. `verify` re-runs it from scratch and stops at the first tick that differs. Results are only guaranteed on the same target with the same binary.

```
platform: linux-x86_64 | sim built with rustc 1.97.1 | target x86_64-unknown-linux-gnu
  run 1/3: PASS | 180 checkpoints compared | breaks [(329, 25, 12), (926, 26, 12)] | final ab5dcc41ceec91fc
```

An intentional physics change bumps `SIM_VERSION` in `crates/core` and re-records the golden replay in the same pull request.

## The agent API

`agentd serve --config agentd.json` speaks JSON-RPC (MCP-style `initialize`, `tools/list`, `tools/call`) on stdin and stdout. The agent's token comes from the `AGENTD_TOKEN` environment variable, never from a tool argument, and the config stores only its SHA-256 (`agentd hash-token`). The config must be mode 0600.

```json
{
  "agents": [
    { "agent_id": "agent_a", "token_sha256": "<sha256 of the token>",
      "tiers": ["read", "sim-write", "build"], "sandbox": "<absolute path to the agent's worktree>" }
  ],
  "audit_log": "<absolute path outside every sandbox>",
  "state_dir": "<absolute path outside every sandbox>",
  "sim_bin": "<path to target/release/sim>",
  "toolchain_bin": "<path to ~/.cargo/bin>", "cargo_home": "<~/.cargo>", "rustup_home": "<~/.rustup>"
}
```

- Tools take relative paths inside the agent's own sandbox. `..`, absolute paths, symlinks and `.git` are refused, and files are opened without following symlinks.
- `fs.write` is compare-and-swap on the file's SHA-256.
- `build`, `test` and `replay.verify` each run one fixed cargo command under bubblewrap (`/usr/bin/bwrap`, Linux only), with a scrubbed environment and no network. The job sees only system directories and the toolchain read-only, plus its own worktree, job home and target directory; your home folder, Steam config, keyrings, the audit log and other sandboxes are not mounted.
- No tool runs a shell string, takes a URL, or can reach release credentials.
- Every call, rejected ones included, is appended to a hash-chained audit log. If its entry cannot be written, the call fails. `agentd audit-verify <log>` detects an edited or deleted entry.
- The shared session (`agentd session`) is off unless you start it. It owns one sim as a child process on a pipe and is reached over a private Unix socket. A changeset carries a `base_version`; it applies only at a tick boundary, and the version is re-checked there, so of two writes with the same base exactly one applies and the other gets `version_conflict`. Applied edits go into the session's replay, which verifies afterwards.

`python3 tools/agentd_e2e.py` checks all of this end to end (44 checks).

## Adding a feature

1. Make `crates/feat_<name>` with one Bevy plugin. It may depend only on `game_core` and `physics`, never on another feature (`tools/boundary_check.py` enforces this).
2. Run game logic only in the `FixedUpdate` sets from `game_core::SimSet`. Use `SimRng` for randomness and sort by `SimId`; `HashMap`, `thread_rng` and wall-clock time fail `tools/determinism_lint.sh`.
3. A new shared type or event in `game_core` is its own small pull request.
4. Prove it: `cargo test --workspace` and the replay check.

## Repo layout

```
crates/core/          shared types, tick, seeded RNG, schedule sets, hashing
crates/physics/       Rapier world on the fixed step
crates/feat_*/        one gameplay feature per crate
bins/sim/             headless sim: record, verify, serve (stdio)
bins/agentd/          agent API over stdio
tests/replays/        golden replays
tools/                boundary check, determinism lint, bevy_remote check, agentd end-to-end
```

## Pull requests from agents

Welcome, with tests or a replay-hash proof, and a named human owner. One change per pull request. Commits carry a named author and no AI co-author trailers.

## Links

- Sister repo: [masterful-game-studio](https://github.com/autoGameFactory-by-Gameselo-com/masterful-game-studio)
- [Security policy](SECURITY.md) · [Third-party licences](THIRD_PARTY.md) · [Licence (MIT)](LICENSE)
