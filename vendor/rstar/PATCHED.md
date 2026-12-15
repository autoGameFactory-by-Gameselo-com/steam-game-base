# Vendored rstar 0.13.1

Source: crates.io rstar 0.13.1 (MIT OR Apache-2.0, https://github.com/georust/rstar).

One change: `heapless` is raised from 0.8 to 0.9.4 in `Cargo.toml`, because heapless 0.8.0 has
memory-safety advisories RUSTSEC-2026-0574 to 0582. rstar uses only `heapless::binary_heap`.
No source file is changed.
