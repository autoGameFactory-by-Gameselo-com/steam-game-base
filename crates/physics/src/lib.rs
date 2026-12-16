//! Rapier 3D on the fixed 60 Hz step. Sequential solver, no `parallel`, no `enhanced-determinism` (rule D2).

use std::collections::BTreeMap;

use bevy::prelude::*;
use game_core::{EditOp, Fnv64, Input, SIM_HZ, SimId, SimSet, TickInputs};
pub use rapier3d;
use rapier3d::prelude::*;

#[derive(Resource)]
pub struct Physics(pub PhysicsWorld);

impl Default for Physics {
    fn default() -> Self {
        let mut w = PhysicsWorld::new();
        w.gravity = Vector::new(0.0, -9.81, 0.0);
        w.integration_parameters.dt = (1.0 / SIM_HZ) as f32;
        Self(w)
    }
}

/// Links a sim entity to its Rapier body.
#[derive(Component, Clone, Copy, Debug)]
pub struct Body {
    pub rb: RigidBodyHandle,
    pub col: ColliderHandle,
}

pub struct PhysicsPlugin;

impl Plugin for PhysicsPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(Physics::default()).add_systems(
            FixedUpdate,
            (
                apply_edits.in_set(SimSet::Edits),
                step.in_set(SimSet::Physics),
            ),
        );
    }
}

fn v3(a: [f32; 3]) -> Vector {
    Vector::new(a[0], a[1], a[2])
}

/// Applies changesets that were accepted for this tick, in input order.
fn apply_edits(inputs: Res<TickInputs>, bodies: Query<(&SimId, &Body)>, mut phys: ResMut<Physics>) {
    let map: BTreeMap<u32, RigidBodyHandle> = bodies.iter().map(|(id, b)| (id.0, b.rb)).collect();
    for input in &inputs.0 {
        let Input::Edit { ops, .. } = input else {
            continue;
        };
        for op in ops {
            match op {
                EditOp::SetLinvel { sim_id, v } => {
                    if let Some(rb) = map.get(sim_id).and_then(|h| phys.0.bodies.get_mut(*h)) {
                        rb.set_linvel(v3(*v), true);
                    }
                }
                EditOp::Impulse { sim_id, v } => {
                    if let Some(rb) = map.get(sim_id).and_then(|h| phys.0.bodies.get_mut(*h)) {
                        rb.apply_impulse(v3(*v), true);
                    }
                }
            }
        }
    }
}

fn step(mut phys: ResMut<Physics>) {
    phys.0.step();
}

/// Largest total contact impulse on a collider this tick. Max is order-independent.
pub fn max_contact_impulse(phys: &Physics, col: ColliderHandle) -> f32 {
    phys.0
        .narrow_phase
        .contact_pairs_with(col)
        .map(|p| p.total_impulse_magnitude())
        .fold(0.0, f32::max)
}

/// Hash of body state, in SimId order (rule D7).
pub fn hash_bodies(phys: &Physics, mut bodies: Vec<(SimId, Body)>) -> u64 {
    bodies.sort_by_key(|(id, _)| *id);
    let mut h = Fnv64::default();
    for (id, b) in bodies {
        h.u32(id.0);
        if let Some(rb) = phys.0.bodies.get(b.rb) {
            let t = rb.translation();
            let q = *rb.rotation();
            let v = rb.linvel();
            let w = rb.angvel();
            for x in [
                t.x, t.y, t.z, q.x, q.y, q.z, q.w, v.x, v.y, v.z, w.x, w.y, w.z,
            ] {
                h.f32(x);
            }
            h.u32(rb.is_sleeping() as u32);
        }
    }
    h.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_is_60hz() {
        let p = Physics::default();
        assert_eq!(p.0.integration_parameters.dt, 1.0 / 60.0);
    }
}
