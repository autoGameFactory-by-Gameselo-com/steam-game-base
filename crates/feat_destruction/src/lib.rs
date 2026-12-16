//! Destructible props: above an impulse threshold a prop swaps to pre-fractured chunks
//! (AC-GB3). Chunks that are still awake after 10 s are removed.

use bevy::prelude::*;
use game_core::{
    BreakLog, CHUNK_LIFETIME_TICKS, Chunk, Destructible, NextSimId, SimId, SimRng, SimSet, Tick,
};
use physics::rapier3d::prelude::*;
use physics::{Body, Physics, max_contact_impulse};

pub struct DestructionPlugin;

impl Plugin for DestructionPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            FixedUpdate,
            (break_props, expire_chunks)
                .chain()
                .in_set(SimSet::PostPhysics),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn break_props(
    mut commands: Commands,
    tick: Res<Tick>,
    q: Query<(Entity, &SimId, &Body, &Destructible)>,
    mut phys: ResMut<Physics>,
    mut ids: ResMut<NextSimId>,
    mut rng: ResMut<SimRng>,
    mut log: ResMut<BreakLog>,
) {
    let mut hit: Vec<(SimId, Entity, Body, Destructible)> = q
        .iter()
        .filter(|(_, _, b, d)| max_contact_impulse(&phys, b.col) > d.threshold)
        .map(|(e, id, b, d)| (*id, e, *b, d.clone()))
        .collect();
    hit.sort_by_key(|x| x.0);
    for (id, e, b, d) in hit {
        let center = phys.0.bodies[b.rb].translation();
        phys.0.remove_body(b.rb);
        commands.entity(e).despawn();
        let [nx, ny, nz] = d.pieces;
        let size = Vector::new(
            d.half[0] * 2.0 / nx as f32,
            d.half[1] * 2.0 / ny as f32,
            d.half[2] * 2.0 / nz as f32,
        );
        let min = center - Vector::new(d.half[0], d.half[1], d.half[2]) + size * 0.5;
        for ix in 0..nx {
            for iy in 0..ny {
                for iz in 0..nz {
                    let pos = min
                        + Vector::new(ix as f32 * size.x, iy as f32 * size.y, iz as f32 * size.z);
                    let jitter = Vector::new(
                        rng.next_f32() - 0.5,
                        rng.next_f32() * 0.5,
                        rng.next_f32() - 0.5,
                    );
                    let (rb, col) = phys.0.insert(
                        RigidBodyBuilder::dynamic().translation(pos).linvel(jitter),
                        ColliderBuilder::cuboid(size.x * 0.49, size.y * 0.49, size.z * 0.49),
                    );
                    commands.spawn((
                        ids.alloc(),
                        Body { rb, col },
                        Chunk {
                            spawned_tick: tick.0,
                        },
                    ));
                }
            }
        }
        log.0.push((tick.0, id.0, nx * ny * nz));
    }
}

fn expire_chunks(
    mut commands: Commands,
    tick: Res<Tick>,
    q: Query<(Entity, &SimId, &Body, &Chunk)>,
    mut phys: ResMut<Physics>,
) {
    let mut old: Vec<(SimId, Entity, Body)> = q
        .iter()
        .filter(|(_, _, b, c)| {
            tick.0 - c.spawned_tick >= CHUNK_LIFETIME_TICKS
                && phys.0.bodies.get(b.rb).is_some_and(|rb| !rb.is_sleeping())
        })
        .map(|(e, id, b, _)| (*id, e, *b))
        .collect();
    old.sort_by_key(|x| x.0);
    for (_, e, b) in old {
        phys.0.remove_body(b.rb);
        commands.entity(e).despawn();
    }
}
