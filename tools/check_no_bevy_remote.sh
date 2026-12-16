#!/usr/bin/env bash
# API16 / AC-API18: no build of this workspace links bevy_remote (the BRP HTTP server).
# Cargo.lock lists every crate any build could link, so absence there is enough.
set -euo pipefail
if grep -q '^name = "bevy_remote"' Cargo.lock; then
  echo "FAIL: bevy_remote is in Cargo.lock. The sim must not open a BRP port."
  exit 1
fi
if grep -rn --include=Cargo.toml -E 'bevy_remote|"remote"' crates bins Cargo.toml; then
  echo "FAIL: a Cargo.toml asks for bevy_remote."
  exit 1
fi
echo "OK: bevy_remote is not linked by any crate."
