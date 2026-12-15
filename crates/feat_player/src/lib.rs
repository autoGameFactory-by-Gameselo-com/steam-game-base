//! Player movement, jump and firing projectiles, driven only by tick-stamped inputs.

use bevy::prelude::*;
use game_core::{Input, NextSimId, Player, Projectile, SimId, SimSet, Tick, TickInputs};
use physics::rapier3d::prelude::*;
use physics::{Body, Physics};

pub const MOVE_SPEED: f32 = 5.0;
pub const JUMP_IMPULSE: f32 = 6.0;
pub const PROJECTILE_LIFETIME_TICKS: u64 = 600;

pub struct PlayerPlugin;

impl Plugin for PlayerPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            FixedUpdate,
            (player_input, expire_projectiles)
                .chain()
                .in_set(SimSet::Gameplay),
        );
    }
}

fn player_input(
    mut commands: Commands,
    inputs: Res<TickInputs>,
    tick: Res<Tick>,
    player: Query<&Body, With<Player>>,
    mut phys: ResMut<Physics>,
    mut ids: ResMut<NextSimId>,
) {
    let Ok(body) = player.single() else { return };
    for input in &inputs.0 {
        match input {
            Input::Move { x, z } => {
                let rb = &mut phys.0.bodies[body.rb];
                let vy = rb.linvel().y;
                rb.set_linvel(Vector::new(x * MOVE_SPEED, vy, z * MOVE_SPEED), true);
            }
            Input::Jump => {
                let rb = &mut phys.0.bodies[body.rb];
                if rb.linvel().y.abs() < 0.05 {
                    rb.apply_impulse(Vector::new(0.0, JUMP_IMPULSE, 0.0), true);
                }
            }
            Input::Fire { dir, speed } => {
                let d = Vector::new(dir[0], dir[1], dir[2]).normalize_or_zero();
                if d == Vector::ZERO {
                    continue;
                }
                let origin =
                    phys.0.bodies[body.rb].translation() + d * 1.0 + Vector::new(0.0, 0.5, 0.0);
                let (rb, col) = phys.0.insert(
                    RigidBodyBuilder::dynamic()
                        .translation(origin)
                        .linvel(d * *speed)
                        .ccd_enabled(true),
                    ColliderBuilder::ball(0.3).density(20.0),
                );
                commands.spawn((
                    ids.alloc(),
                    Body { rb, col },
                    Projectile {
                        spawned_tick: tick.0,
                    },
                ));
            }
            Input::Edit { .. } => {}
        }
    }
}

fn expire_projectiles(
    mut commands: Commands,
    tick: Res<Tick>,
    q: Query<(Entity, &SimId, &Body, &Projectile)>,
    mut phys: ResMut<Physics>,
) {
    let mut old: Vec<(SimId, Entity, Body)> = q
        .iter()
        .filter(|(_, _, _, p)| tick.0 - p.spawned_tick >= PROJECTILE_LIFETIME_TICKS)
        .map(|(e, id, b, _)| (*id, e, *b))
        .collect();
    old.sort_by_key(|x| x.0);
    for (_, e, b) in old {
        phys.0.remove_body(b.rb);
        commands.entity(e).despawn();
    }
}
