//! Headless simulation: no render, no Steam. Record, verify and a stdio control channel.

use std::collections::BTreeMap;
use std::io::{BufRead, Write};

use bevy::prelude::*;
use game_core::{
    BreakLog, CHECKPOINT_TICKS, Chunk, CorePlugin, Destructible, EditOp, Fnv64, Input, NextSimId,
    Player, Projectile, REPLAY_FORMAT_VERSION, SIM_VERSION, SimId, SimRng, Tick, TickInput,
    TickInputs, WorldVersion,
};
use physics::{Body, Physics, PhysicsPlugin};
use serde::{Deserialize, Serialize};

pub const RAPIER_VERSION: &str = "0.36.1";
pub const BEVY_VERSION: &str = "0.20.1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkpoint {
    pub tick: u64,
    pub hash: String,
    pub physics: String,
    pub entities: String,
    pub rng: String,
    pub scene: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Replay {
    pub format_version: u32,
    pub sim_version: u32,
    pub seed: u64,
    pub git_sha: String,
    pub rustc: String,
    pub target: String,
    pub rapier: String,
    pub bevy: String,
    pub ticks: u64,
    pub inputs: Vec<TickInput>,
    pub checkpoints: Vec<Checkpoint>,
    pub breaks: Vec<(u64, u32, u32)>,
}

fn hex(v: u64) -> String {
    format!("{v:016x}")
}

pub struct Sim {
    app: App,
    pub inputs: Vec<TickInput>,
    pub checkpoints: Vec<Checkpoint>,
}

impl Sim {
    pub fn new(seed: u64) -> Self {
        Self::build(seed, None)
    }

    /// Same sim with the FixedUpdate system order shuffled by `shuffle_seed`. Test builds only:
    /// it needs bevy's `debug` feature, which the `shuffle` feature turns on.
    #[cfg(feature = "shuffle")]
    pub fn new_shuffled(seed: u64, shuffle_seed: u64) -> Self {
        Self::build(seed, Some(shuffle_seed))
    }

    fn build(seed: u64, shuffle_seed: Option<u64>) -> Self {
        let mut app = App::new();
        app.add_plugins((
            CorePlugin { seed },
            PhysicsPlugin,
            feat_level::LevelPlugin,
            feat_player::PlayerPlugin,
            feat_destruction::DestructionPlugin,
        ));
        #[cfg(feature = "shuffle")]
        app.edit_schedule(FixedUpdate, |s| {
            let mut settings = s.get_build_settings();
            settings.shuffle_seed = shuffle_seed;
            s.set_build_settings(settings);
        });
        #[cfg(not(feature = "shuffle"))]
        let _ = shuffle_seed;
        app.finish();
        app.cleanup();
        app.world_mut().run_schedule(Startup);
        Self {
            app,
            inputs: Vec::new(),
            checkpoints: Vec::new(),
        }
    }

    /// The shuffle seed the FixedUpdate schedule was built with (debug test builds only).
    #[cfg(feature = "shuffle")]
    pub fn shuffle_seed(&self) -> Option<u64> {
        self.app
            .get_schedule(FixedUpdate)
            .and_then(|s| s.get_build_settings().shuffle_seed)
    }

    pub fn tick(&self) -> u64 {
        self.app.world().resource::<Tick>().0
    }

    /// Runs one fixed tick with the given inputs. Records inputs and a checkpoint every 60 ticks.
    pub fn step(&mut self, inputs: Vec<Input>) {
        let t = self.tick() + 1;
        for i in &inputs {
            self.inputs.push(TickInput {
                tick: t,
                input: i.clone(),
            });
        }
        let w = self.app.world_mut();
        w.resource_mut::<Tick>().0 = t;
        w.resource_mut::<TickInputs>().0 = inputs;
        w.run_schedule(FixedUpdate);
        if t.is_multiple_of(CHECKPOINT_TICKS) {
            let c = self.checkpoint();
            self.checkpoints.push(c);
        }
    }

    pub fn checkpoint(&mut self) -> Checkpoint {
        let w = self.app.world_mut();
        let mut q = w.query::<(
            &SimId,
            &Body,
            Has<Player>,
            Has<Projectile>,
            Has<Destructible>,
            Has<Chunk>,
        )>();
        let mut rows: Vec<(SimId, Body, u32)> = q
            .iter(w)
            .map(|(id, b, p, pr, d, c)| {
                let kind = if p {
                    1
                } else if pr {
                    2
                } else if d {
                    3
                } else if c {
                    4
                } else {
                    0
                };
                (*id, *b, kind)
            })
            .collect();
        rows.sort_by_key(|r| r.0);
        let mut eh = Fnv64::default();
        for (id, _, k) in &rows {
            eh.u32(id.0);
            eh.u32(*k);
        }
        let physics = physics::hash_bodies(
            w.resource::<Physics>(),
            rows.iter().map(|r| (r.0, r.1)).collect(),
        );
        let mut rh = Fnv64::default();
        rh.u64(w.resource::<SimRng>().state());
        let mut sh = Fnv64::default();
        sh.u64(w.resource::<Tick>().0);
        sh.u64(w.resource::<WorldVersion>().0);
        sh.u32(w.resource::<NextSimId>().0);
        let mut all = Fnv64::default();
        for v in [physics, eh.0, rh.0, sh.0] {
            all.u64(v);
        }
        Checkpoint {
            tick: w.resource::<Tick>().0,
            hash: hex(all.0),
            physics: hex(physics),
            entities: hex(eh.0),
            rng: hex(rh.0),
            scene: hex(sh.0),
        }
    }

    pub fn breaks(&self) -> Vec<(u64, u32, u32)> {
        self.app.world().resource::<BreakLog>().0.clone()
    }

    /// Chunks spawned at or before the given tick that are still awake.
    pub fn awake_chunks_from(&mut self, spawned_by: u64) -> usize {
        let w = self.app.world_mut();
        let mut q = w.query::<(&Body, &Chunk)>();
        let rows: Vec<Body> = q
            .iter(w)
            .filter(|(_, c)| c.spawned_tick <= spawned_by)
            .map(|(b, _)| *b)
            .collect();
        let p = w.resource::<Physics>();
        rows.iter()
            .filter(|b| p.0.bodies.get(b.rb).is_some_and(|rb| !rb.is_sleeping()))
            .count()
    }

    pub fn version(&self) -> u64 {
        self.app.world().resource::<WorldVersion>().0
    }

    fn bump_version(&mut self) {
        self.app.world_mut().resource_mut::<WorldVersion>().0 += 1;
    }

    pub fn player_pos(&mut self) -> [f32; 3] {
        let w = self.app.world_mut();
        let mut q = w.query_filtered::<&Body, With<Player>>();
        let b = *q.single(w).expect("one player");
        let t = w.resource::<Physics>().0.bodies[b.rb].translation();
        [t.x, t.y, t.z]
    }

    /// Positions of unbroken walls, in SimId order.
    pub fn wall_positions(&mut self) -> Vec<[f32; 3]> {
        let w = self.app.world_mut();
        let mut q = w.query_filtered::<(&SimId, &Body), With<Destructible>>();
        let mut v: Vec<(SimId, Body)> = q.iter(w).map(|(i, b)| (*i, *b)).collect();
        v.sort_by_key(|x| x.0);
        let p = w.resource::<Physics>();
        v.iter()
            .map(|(_, b)| {
                let t = p.0.bodies[b.rb].translation();
                [t.x, t.y, t.z]
            })
            .collect()
    }

    pub fn body_state(&mut self, sim_id: u32) -> Option<([f32; 3], [f32; 3])> {
        let w = self.app.world_mut();
        let mut q = w.query::<(&SimId, &Body)>();
        let b = q.iter(w).find(|(i, _)| i.0 == sim_id).map(|(_, b)| *b)?;
        let rb = w.resource::<Physics>().0.bodies.get(b.rb)?;
        let (t, v) = (rb.translation(), rb.linvel());
        Some(([t.x, t.y, t.z], [v.x, v.y, v.z]))
    }

    pub fn into_replay(self, seed: u64, git_sha: String) -> Replay {
        let breaks = self.breaks();
        let ticks = self.tick();
        Replay {
            format_version: REPLAY_FORMAT_VERSION,
            sim_version: SIM_VERSION,
            seed,
            git_sha,
            rustc: env!("SIM_RUSTC_VERSION").into(),
            target: env!("SIM_TARGET").into(),
            rapier: RAPIER_VERSION.into(),
            bevy: BEVY_VERSION.into(),
            ticks,
            inputs: self.inputs,
            checkpoints: self.checkpoints,
            breaks,
        }
    }
}

/// Scripted play for recording: wander, jump, and fire at the walls.
pub fn record(seed: u64, ticks: u64, git_sha: String) -> Replay {
    let mut sim = Sim::new(seed);
    let mut script = SimRng::new(seed ^ 0xA5A5_5A5A_DEAD_BEEF);
    for t in 1..=ticks {
        let mut inputs = Vec::new();
        if t % 90 == 1 {
            let p = sim.player_pos();
            let (mut x, mut z) = (script.next_f32() * 2.0 - 1.0, script.next_f32() * 2.0 - 1.0);
            if p[0].abs() > 12.0 || p[2].abs() > 12.0 {
                x = -p[0].signum();
                z = -p[2].signum();
            }
            inputs.push(Input::Move { x, z });
        }
        if t % 150 == 75 {
            inputs.push(Input::Jump);
        }
        if t % 600 == 300 {
            let p = sim.player_pos();
            let walls = sim.wall_positions();
            let target = if walls.is_empty() {
                [
                    script.next_f32() * 20.0 - 10.0,
                    0.5,
                    script.next_f32() * 20.0 - 10.0,
                ]
            } else {
                walls[(t / 600) as usize % walls.len()]
            };
            let dir = [target[0] - p[0], target[1] - (p[1] + 0.5), target[2] - p[2]];
            inputs.push(Input::Fire { dir, speed: 40.0 });
        }
        sim.step(inputs);
    }
    sim.into_replay(seed, git_sha)
}

#[derive(Debug, Serialize)]
pub struct RunReport {
    pub run: usize,
    pub checkpoints: usize,
    pub mismatches: Vec<u64>,
    pub breaks: Vec<(u64, u32, u32)>,
    pub final_hash: String,
}

/// Re-runs a replay headless and compares every checkpoint.
pub fn verify_once(r: &Replay, run: usize) -> RunReport {
    verify_with(r, run, Sim::new(r.seed))
}

/// Like [`verify_once`], with the system order shuffled by `shuffle_seed` (debug test builds only).
#[cfg(feature = "shuffle")]
pub fn verify_shuffled(r: &Replay, run: usize, shuffle_seed: u64) -> RunReport {
    verify_with(r, run, Sim::new_shuffled(r.seed, shuffle_seed))
}

fn verify_with(r: &Replay, run: usize, mut sim: Sim) -> RunReport {
    let mut by_tick: BTreeMap<u64, Vec<Input>> = BTreeMap::new();
    for i in &r.inputs {
        by_tick.entry(i.tick).or_default().push(i.input.clone());
    }
    for t in 1..=r.ticks {
        let inputs = by_tick.remove(&t).unwrap_or_default();
        // Applied edits bump the world version exactly as they did live.
        for i in &inputs {
            if matches!(i, Input::Edit { .. }) {
                sim.bump_version();
            }
        }
        sim.step(inputs);
    }
    let mut mismatches = Vec::new();
    for (i, want) in r.checkpoints.iter().enumerate() {
        if sim.checkpoints.get(i) != Some(want) {
            mismatches.push(want.tick);
        }
    }
    if sim.checkpoints.len() != r.checkpoints.len() && mismatches.is_empty() {
        mismatches.push(u64::MAX);
    }
    let breaks = sim.breaks();
    if breaks != r.breaks && mismatches.is_empty() {
        mismatches.push(u64::MAX - 1);
    }
    RunReport {
        run,
        checkpoints: sim.checkpoints.len(),
        mismatches,
        breaks,
        final_hash: sim
            .checkpoints
            .last()
            .map(|c| c.hash.clone())
            .unwrap_or_default(),
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Changeset {
    pub id: u64,
    pub agent_id: String,
    pub base_version: u64,
    #[serde(default)]
    pub dry_run: bool,
    pub ops: Vec<EditOp>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case", deny_unknown_fields)]
pub enum Cmd {
    Hash,
    Version,
    Get { sim_id: u32 },
    Submit { changeset: Changeset },
    Step { ticks: u64 },
    Save { path: String, git_sha: String },
    Quit,
}

fn op_ids(ops: &[EditOp]) -> Vec<u32> {
    ops.iter()
        .map(|o| match o {
            EditOp::SetLinvel { sim_id, .. } | EditOp::Impulse { sim_id, .. } => *sim_id,
        })
        .collect()
}

/// Line-delimited JSON control channel on stdin/stdout. Opens no port.
pub fn serve(seed: u64, input: impl BufRead, mut out: impl Write) -> std::io::Result<()> {
    let mut sim = Some(Sim::new(seed));
    let mut queue: Vec<Changeset> = Vec::new();
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let s = sim.as_mut().expect("sim alive");
        let resp = match serde_json::from_str::<Cmd>(&line) {
            Err(e) => {
                serde_json::json!({"ok": false, "error": "bad_request", "detail": e.to_string()})
            }
            Ok(Cmd::Hash) => {
                serde_json::json!({"ok": true, "tick": s.tick(), "checkpoint": s.checkpoint()})
            }
            Ok(Cmd::Version) => {
                serde_json::json!({"ok": true, "version": s.version(), "tick": s.tick()})
            }
            Ok(Cmd::Get { sim_id }) => match s.body_state(sim_id) {
                Some((pos, vel)) => {
                    serde_json::json!({"ok": true, "sim_id": sim_id, "pos": pos, "vel": vel, "version": s.version()})
                }
                None => serde_json::json!({"ok": false, "error": "unknown_sim_id"}),
            },
            Ok(Cmd::Submit { changeset }) => {
                let cur = s.version();
                if changeset.base_version != cur {
                    serde_json::json!({"ok": false, "error": "version_conflict", "changeset": changeset.id, "base_version": changeset.base_version, "current_version": cur})
                } else if let Some(bad) = op_ids(&changeset.ops)
                    .into_iter()
                    .find(|i| s.body_state(*i).is_none())
                {
                    serde_json::json!({"ok": false, "error": "unknown_sim_id", "sim_id": bad})
                } else if changeset.dry_run {
                    serde_json::json!({"ok": true, "dry_run": true, "changeset": changeset.id})
                } else {
                    let id = changeset.id;
                    queue.push(changeset);
                    serde_json::json!({"ok": true, "queued": true, "changeset": id, "applies_at_tick": s.tick() + 1})
                }
            }
            Ok(Cmd::Step { ticks }) => {
                // Tick boundary: walk the queue in order and recheck each base_version now (API6).
                let mut applied = Vec::new();
                let mut conflicts = Vec::new();
                let mut edits = Vec::new();
                for cs in queue.drain(..) {
                    let cur = s.version();
                    if cs.base_version == cur {
                        s.bump_version();
                        applied.push(serde_json::json!({"changeset": cs.id, "agent_id": cs.agent_id, "version": cur + 1}));
                        edits.push(Input::Edit {
                            changeset_id: cs.id,
                            agent_id: cs.agent_id,
                            ops: cs.ops,
                        });
                    } else {
                        conflicts.push(serde_json::json!({"changeset": cs.id, "agent_id": cs.agent_id, "error": "version_conflict", "base_version": cs.base_version, "current_version": cur}));
                    }
                }
                let tick_before = s.tick();
                for i in 0..ticks {
                    s.step(if i == 0 {
                        std::mem::take(&mut edits)
                    } else {
                        Vec::new()
                    });
                }
                serde_json::json!({"ok": true, "tick_before": tick_before, "tick": s.tick(), "version": s.version(), "applied": applied, "conflicts": conflicts})
            }
            Ok(Cmd::Save { path, git_sha }) => {
                let done = sim.take().expect("sim alive");
                let checkpoints = done.checkpoints.len();
                let r = done.into_replay(seed, git_sha);
                let res = std::fs::write(&path, serde_json::to_vec(&r).expect("json"));
                writeln!(
                    out,
                    "{}",
                    serde_json::json!({"ok": res.is_ok(), "ticks": r.ticks, "checkpoints": checkpoints})
                )?;
                out.flush()?;
                return Ok(());
            }
            Ok(Cmd::Quit) => return Ok(()),
        };
        writeln!(out, "{resp}")?;
        out.flush()?;
    }
    Ok(())
}
