//! Loads the level from a diff-friendly JSON file with stable ids (rule API15) and spawns it.

use bevy::prelude::*;
use game_core::{Destructible, NextSimId, Player};
use physics::rapier3d::prelude::*;
use physics::{Body, Physics};
use serde::Deserialize;

pub const ARENA: &str = include_str!("../levels/arena.json");

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Level {
    pub version: u32,
    pub statics: Vec<BoxDef>,
    pub player: PlayerDef,
    pub crates: Vec<BoxDef>,
    pub walls: Vec<WallDef>,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct BoxDef {
    pub id: String,
    pub pos: [f32; 3],
    pub half: [f32; 3],
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct PlayerDef {
    pub pos: [f32; 3],
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct WallDef {
    pub id: String,
    pub pos: [f32; 3],
    pub half: [f32; 3],
    pub pieces: [u32; 3],
    pub threshold: f32,
}

pub fn parse(src: &str) -> Level {
    serde_json::from_str(src).expect("level json")
}

fn v(a: [f32; 3]) -> Vector {
    Vector::new(a[0], a[1], a[2])
}

pub struct LevelPlugin;

impl Plugin for LevelPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn_level);
    }
}

/// Spawn order is fixed (statics, player, crates, walls) so Rapier handles are identical every run.
fn spawn_level(mut commands: Commands, mut phys: ResMut<Physics>, mut ids: ResMut<NextSimId>) {
    let level = parse(ARENA);
    for s in &level.statics {
        phys.0.insert_collider(
            ColliderBuilder::cuboid(s.half[0], s.half[1], s.half[2]).translation(v(s.pos)),
            None,
        );
    }
    let (rb, col) = phys.0.insert(
        RigidBodyBuilder::dynamic()
            .translation(v(level.player.pos))
            .lock_rotations()
            .can_sleep(false),
        ColliderBuilder::capsule_y(0.5, 0.4).friction(0.0),
    );
    commands.spawn((ids.alloc(), Body { rb, col }, Player));
    for c in &level.crates {
        let (rb, col) = phys.0.insert(
            RigidBodyBuilder::dynamic().translation(v(c.pos)),
            ColliderBuilder::cuboid(c.half[0], c.half[1], c.half[2]),
        );
        commands.spawn((ids.alloc(), Body { rb, col }));
    }
    for w in &level.walls {
        let (rb, col) = phys.0.insert(
            RigidBodyBuilder::fixed().translation(v(w.pos)),
            ColliderBuilder::cuboid(w.half[0], w.half[1], w.half[2]),
        );
        commands.spawn((
            ids.alloc(),
            Body { rb, col },
            Destructible {
                threshold: w.threshold,
                half: w.half,
                pieces: w.pieces,
            },
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arena_meets_slice_minimums() {
        let l = parse(ARENA);
        assert!(!l.statics.is_empty());
        assert!(
            l.crates.len() + l.walls.len() + 1 >= 20,
            "at least 20 rigid bodies"
        );
        for w in &l.walls {
            assert!(
                w.pieces.iter().product::<u32>() >= 8,
                "walls break into at least 8 pieces"
            );
        }
        let mut ids: Vec<&str> = l
            .statics
            .iter()
            .chain(&l.crates)
            .map(|b| b.id.as_str())
            .collect();
        ids.extend(l.walls.iter().map(|w| w.id.as_str()));
        let n = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), n, "level ids are unique");
    }
}
