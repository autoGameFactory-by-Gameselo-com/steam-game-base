#!/usr/bin/env bash
# Rule D3: sim crates use only the seeded SimRng, no hash-ordered maps, no wall clock.
set -euo pipefail
pattern='thread_rng|rand::random|HashMap|HashSet|Instant::now|SystemTime|std::time::Instant'
if grep -rn -E "$pattern" crates bins/sim --include=*.rs; then
  echo "FAIL: non-deterministic API in a sim crate (see lines above)."
  exit 1
fi
echo "OK: no thread_rng, HashMap/HashSet or wall clock in sim crates."
