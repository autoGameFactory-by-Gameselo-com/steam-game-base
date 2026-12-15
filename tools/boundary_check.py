#!/usr/bin/env python3
"""Rule B1: a feat_* crate may depend only on game_core and physics among workspace crates."""
import json
import subprocess
import sys

ALLOWED = {"game_core", "physics"}
meta = json.loads(subprocess.check_output(["cargo", "metadata", "--format-version", "1", "--no-deps", "--offline"]))
members = {p["name"] for p in meta["packages"]}
bad = []
for p in meta["packages"]:
    if not p["name"].startswith("feat_"):
        continue
    for d in p["dependencies"]:
        if d["name"] in members and d["name"] not in ALLOWED:
            bad.append(f'{p["name"]} -> {d["name"]}')
        if d["name"] in ("bevy_remote", "steamworks"):
            bad.append(f'{p["name"]} -> {d["name"]}')
if bad:
    print("boundary check FAILED:\n  " + "\n  ".join(bad))
    sys.exit(1)
feats = sorted(n for n in members if n.startswith("feat_"))
print(f"boundary check OK: {len(feats)} feature crates ({', '.join(feats)}) depend only on game_core/physics")
