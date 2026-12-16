//! Doors: a fixed collider that opens (collider disabled) while the player is near.

use bevy::prelude::*;
use game_core::{Player, SimId, SimSet};
use physics::{Body, Physics};

#[derive(Component, Debug, Clone)]
pub struct Door {
    pub radius: f32,
    pub open: bool,
}

pub struct DoorPlugin;

impl Plugin for DoorPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(FixedUpdate, operate_doors.in_set(SimSet::PostPhysics));
    }
}

fn operate_doors(
    mut phys: ResMut<Physics>,
    player: Query<&Body, With<Player>>,
    mut doors: Query<(&SimId, &Body, &mut Door), Without<Player>>,
) {
    let Ok(pb) = player.single() else { return };
    let p = phys.0.bodies[pb.rb].translation();
    let mut list: Vec<(SimId, Body, Mut<Door>)> =
        doors.iter_mut().map(|(i, b, d)| (*i, *b, d)).collect();
    list.sort_by_key(|x| x.0);
    for (_, b, mut door) in list {
        let t = phys.0.bodies[b.rb].translation();
        let want_open = (t - p).length() <= door.radius;
        if want_open != door.open {
            door.open = want_open;
            phys.0.colliders[b.col].set_enabled(!want_open);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use game_core::{CorePlugin, NextSimId, Tick};
    use physics::PhysicsPlugin;
    use physics::rapier3d::prelude::*;

    #[test]
    fn door_opens_near_player_and_closes_when_away() {
        let mut app = App::new();
        app.add_plugins((CorePlugin { seed: 1 }, PhysicsPlugin, DoorPlugin));
        let w = app.world_mut();
        let (prb, pcol) = w.resource_mut::<Physics>().0.insert(
            RigidBodyBuilder::kinematic_position_based().translation(Vector::new(0.0, 0.0, 0.0)),
            ColliderBuilder::ball(0.5),
        );
        let (drb, dcol) = w.resource_mut::<Physics>().0.insert(
            RigidBodyBuilder::fixed().translation(Vector::new(1.0, 0.0, 0.0)),
            ColliderBuilder::cuboid(0.1, 1.0, 1.0),
        );
        let a = w.resource_mut::<NextSimId>().alloc();
        let d = w.resource_mut::<NextSimId>().alloc();
        w.spawn((a, Body { rb: prb, col: pcol }, Player));
        w.spawn((
            d,
            Body { rb: drb, col: dcol },
            Door {
                radius: 2.0,
                open: false,
            },
        ));
        w.resource_mut::<Tick>().0 = 1;
        w.run_schedule(FixedUpdate);
        assert!(!w.resource::<Physics>().0.colliders[dcol].is_enabled());
        w.resource_mut::<Physics>().0.bodies[prb]
            .set_translation(Vector::new(20.0, 0.0, 0.0), true);
        w.run_schedule(FixedUpdate);
        assert!(w.resource::<Physics>().0.colliders[dcol].is_enabled());
    }
}
