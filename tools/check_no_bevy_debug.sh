#!/usr/bin/env bash
# AC-API16: bevy/debug (needed for schedule shuffling) is only ever turned on from the command line
# of the shuffle test. No default, release or workspace build may enable it.
set -euo pipefail
if cargo tree --locked --workspace -e features -i bevy_ecs | grep -q 'feature "debug"'; then
  echo "FAIL: bevy/debug is enabled in a default workspace build."
  exit 1
fi
echo "OK: bevy/debug is off in default and release builds."
