//! Shared simulation types: ids, tick, seeded RNG, inputs, schedule sets, hashing.
//! No gameplay systems live here (rule B2).

use bevy::ecs::schedule::{LogLevel, ScheduleBuildSettings};
use bevy::prelude::*;
use bevy::time::Fixed;
use serde::{Deserialize, Serialize};

/// Simulation rate. Bevy's fixed default is 64 Hz, so it is set explicitly.
pub const SIM_HZ: f64 = 60.0;
/// A state hash is taken every this many ticks.
pub const CHECKPOINT_TICKS: u64 = 60;
/// Bump when an intentional change alters simulation results.
pub const SIM_VERSION: u32 = 1;
/// Version of the replay file layout.
pub const REPLAY_FORMAT_VERSION: u32 = 1;

/// Stable id used for hashing, ordering and tool results. Never use raw Entity ids for that.
#[derive(
    Component, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct SimId(pub u32);

#[derive(Resource, Default)]
pub struct NextSimId(pub u32);

impl NextSimId {
    pub fn alloc(&mut self) -> SimId {
        let id = SimId(self.0);
        self.0 += 1;
        id
    }
}

/// Current simulation tick (60 per simulated second).
#[derive(Resource, Default, Clone, Copy, Debug)]
pub struct Tick(pub u64);

/// The only randomness source for sim crates (splitmix64).
#[derive(Resource, Clone, Debug)]
pub struct SimRng {
    state: u64,
}

impl SimRng {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in [0, 1).
    pub fn next_f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
    pub fn state(&self) -> u64 {
        self.state
    }
}

/// A live edit operation. Edits arrive as part of the tick input stream, so replays include them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum EditOp {
    SetLinvel { sim_id: u32, v: [f32; 3] },
    Impulse { sim_id: u32, v: [f32; 3] },
}

/// One input for one tick.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Input {
    Move {
        x: f32,
        z: f32,
    },
    Jump,
    Fire {
        dir: [f32; 3],
        speed: f32,
    },
    Edit {
        changeset_id: u64,
        agent_id: String,
        ops: Vec<EditOp>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TickInput {
    pub tick: u64,
    #[serde(flatten)]
    pub input: Input,
}

/// Inputs for the tick being simulated. Filled by the driver before the fixed schedule runs.
#[derive(Resource, Default, Debug)]
pub struct TickInputs(pub Vec<Input>);

/// Version of the shared world, bumped once per applied changeset.
#[derive(Resource, Default, Clone, Copy, Debug)]
pub struct WorldVersion(pub u64);

/// Record of each wall fracture: (tick, wall sim id, piece count).
#[derive(Resource, Default, Debug, Clone)]
pub struct BreakLog(pub Vec<(u64, u32, u32)>);

/// Fixed-step system order. Game logic runs only in these sets (rule B3).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum SimSet {
    Input,
    Edits,
    Gameplay,
    Physics,
    PostPhysics,
}

#[derive(Component, Debug)]
pub struct Player;

#[derive(Component, Debug)]
pub struct Projectile {
    pub spawned_tick: u64,
}

/// A prop that fractures into a grid of chunks when hit harder than threshold.
#[derive(Component, Debug, Clone)]
pub struct Destructible {
    /// Total contact impulse (N*s) in one tick that breaks it.
    pub threshold: f32,
    pub half: [f32; 3],
    pub pieces: [u32; 3],
}

#[derive(Component, Debug)]
pub struct Chunk {
    pub spawned_tick: u64,
}

/// Seconds a chunk may stay awake before it is removed (AC-GB3: sleep or despawn within 10 s).
pub const CHUNK_LIFETIME_TICKS: u64 = 600;

/// FNV-1a 64-bit, used for state hashes.
#[derive(Clone, Copy, Debug)]
pub struct Fnv64(pub u64);

impl Default for Fnv64 {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Fnv64 {
    pub fn bytes(&mut self, b: &[u8]) {
        for x in b {
            self.0 ^= *x as u64;
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01B3);
        }
    }
    pub fn u32(&mut self, v: u32) {
        self.bytes(&v.to_le_bytes());
    }
    pub fn u64(&mut self, v: u64) {
        self.bytes(&v.to_le_bytes());
    }
    pub fn f32(&mut self, v: f32) {
        self.u32(v.to_bits());
    }
}

pub struct CorePlugin {
    pub seed: u64,
}

impl Plugin for CorePlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(Tick(0))
            .insert_resource(SimRng::new(self.seed))
            .insert_resource(NextSimId::default())
            .insert_resource(TickInputs::default())
            .insert_resource(WorldVersion::default())
            .insert_resource(BreakLog::default())
            .insert_resource(Time::<Fixed>::from_hz(SIM_HZ))
            .configure_sets(
                FixedUpdate,
                (
                    SimSet::Input,
                    SimSet::Edits,
                    SimSet::Gameplay,
                    SimSet::Physics,
                    SimSet::PostPhysics,
                )
                    .chain(),
            )
            .edit_schedule(FixedUpdate, |s| {
                s.set_build_settings(ScheduleBuildSettings {
                    ambiguity_detection: LogLevel::Error,
                    ..default()
                });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rng_is_seeded() {
        let mut a = SimRng::new(7);
        let mut b = SimRng::new(7);
        for _ in 0..100 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
        assert!((0.0..1.0).contains(&SimRng::new(1).next_f32()));
    }

    #[test]
    fn fixed_step_is_60hz() {
        let mut app = App::new();
        app.add_plugins(CorePlugin { seed: 1 });
        let t = app.world().resource::<Time<Fixed>>();
        assert_eq!(t.timestep(), std::time::Duration::from_secs_f64(1.0 / 60.0));
    }

    #[test]
    fn tick_input_json_shape() {
        let t = TickInput {
            tick: 5,
            input: Input::Jump,
        };
        let s = serde_json::to_string(&t).unwrap();
        assert_eq!(s, r#"{"tick":5,"kind":"jump"}"#);
        let back: TickInput = serde_json::from_str(&s).unwrap();
        assert_eq!(back, t);
    }
}
