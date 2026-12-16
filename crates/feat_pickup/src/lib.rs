//! Pickups: collected when the player comes within their radius.

use bevy::prelude::*;
use game_core::{Player, SimId, SimSet, Tick};
use physics::{Body, Physics};

#[derive(Component, Debug, Clone)]
pub struct Pickup {
    pub pos: [f32; 3],
    pub radius: f32,
}

/// (tick, pickup SimId) for every pickup collected, in order.
#[derive(Resource, Default, Debug)]
pub struct Collected(pub Vec<(u64, u32)>);

pub struct PickupPlugin;

impl Plugin for PickupPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Collected>()
            .add_systems(FixedUpdate, collect.in_set(SimSet::PostPhysics));
    }
}

fn collect(
    mut commands: Commands,
    tick: Res<Tick>,
    phys: Res<Physics>,
    player: Query<&Body, With<Player>>,
    q: Query<(Entity, &SimId, &Pickup)>,
    mut got: ResMut<Collected>,
) {
    let Ok(b) = player.single() else { return };
    let p = phys.0.bodies[b.rb].translation();
    let mut hits: Vec<(SimId, Entity)> = q
        .iter()
        .filter(|(_, _, k)| {
            let d = [p.x - k.pos[0], p.y - k.pos[1], p.z - k.pos[2]];
            d[0] * d[0] + d[1] * d[1] + d[2] * d[2] <= k.radius * k.radius
        })
        .map(|(e, id, _)| (*id, e))
        .collect();
    hits.sort_by_key(|h| h.0);
    for (id, e) in hits {
        got.0.push((tick.0, id.0));
        commands.entity(e).despawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use game_core::{CorePlugin, NextSimId};
    use physics::PhysicsPlugin;
    use physics::rapier3d::prelude::*;

    #[test]
    fn near_pickup_is_collected_far_one_is_not() {
        let mut app = App::new();
        app.add_plugins((CorePlugin { seed: 1 }, PhysicsPlugin, PickupPlugin));
        let w = app.world_mut();
        let (rb, col) = w.resource_mut::<Physics>().0.insert(
            RigidBodyBuilder::fixed().translation(Vector::new(0.0, 0.0, 0.0)),
            ColliderBuilder::ball(0.5),
        );
        let ids: Vec<SimId> = (0..3)
            .map(|_| w.resource_mut::<NextSimId>().alloc())
            .collect();
        w.spawn((ids[0], Body { rb, col }, Player));
        w.spawn((
            ids[1],
            Pickup {
                pos: [1.0, 0.0, 0.0],
                radius: 2.0,
            },
        ));
        w.spawn((
            ids[2],
            Pickup {
                pos: [10.0, 0.0, 0.0],
                radius: 2.0,
            },
        ));
        w.resource_mut::<Tick>().0 = 1;
        w.run_schedule(FixedUpdate);
        assert_eq!(w.resource::<Collected>().0, vec![(1, ids[1].0)]);
    }
}
