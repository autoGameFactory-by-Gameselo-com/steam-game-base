# Third-party software

| Crate | Version | Licence | Used for |
|---|---|---|---|
| bevy | 0.20.1 | MIT OR Apache-2.0 | ECS, app and fixed-step schedule (no default features) |
| rapier3d | 0.36.1 | Apache-2.0 | 3D physics |
| parry3d, nalgebra | via rapier3d | Apache-2.0 | geometry and math |
| glamx | via rapier3d | MIT OR Apache-2.0 | vector math |
| serde, serde_json | 1.x | MIT OR Apache-2.0 | replay and level files |
| sha2 | 0.10 | MIT OR Apache-2.0 | audit log hash chain |
| rstar | 0.13.1, vendored in vendor/rstar | MIT OR Apache-2.0 | via parry3d; patched to heapless 0.9.4 for RUSTSEC-2026-0574 to 0582 |
| libc | 0.2 | MIT OR Apache-2.0 | no-follow file opens, file locks |

The full dependency tree is in `Cargo.lock`. No Steamworks SDK is included or committed.
