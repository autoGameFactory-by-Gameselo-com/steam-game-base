//! Windowed physics level. Keyboard input is written into the same tick-stamped
//! inputs the headless sim uses, so movement stays on the fixed 60 Hz step.

use std::collections::HashMap;

use bevy::prelude::*;
use game_core::{CorePlugin, Destructible, Input, Player, Projectile, SimSet, Tick, TickInputs};
use physics::rapier3d::prelude::{ColliderHandle, Shape};
use physics::{Body, Physics, PhysicsPlugin};

fn main() {
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "steam-game-base".into(),
                resolution: (1280, 720).into(),
                ..default()
            }),
            ..default()
        }))
        .add_plugins((
            CorePlugin { seed: 1 },
            PhysicsPlugin,
            feat_level::LevelPlugin,
            feat_player::PlayerPlugin,
            feat_destruction::DestructionPlugin,
        ))
        .insert_resource(ClearColor(Color::srgb(0.08, 0.09, 0.11)))
        .insert_resource(bevy::render::error_handler::RenderErrorHandler(
            |error, main_world, _| {
                // Mesa GLES cannot compile Bevy's unused SSAO preprocess shader.
                // Ignore only that pipeline so a real render error still quits.
                if error.description.contains("ssao_preprocess_depth_pipeline") {
                    bevy::render::error_handler::RenderErrorPolicy::Ignore
                } else {
                    main_world.write_message(AppExit::error());
                    bevy::render::error_handler::RenderErrorPolicy::StopRendering
                }
            },
        ))
        .add_systems(Startup, setup_view)
        .add_systems(FixedUpdate, drive_tick.in_set(SimSet::Input))
        .add_systems(Update, (sync_visuals, follow_player))
        .run();
}

#[derive(Component)]
struct Visual(ColliderHandle);

#[derive(Component)]
struct FollowCam;

fn setup_view(mut commands: Commands) {
    commands.spawn((
        Camera3d::default(),
        Transform::from_xyz(0.0, 14.0, -28.0).looking_at(Vec3::new(0.0, 1.0, -12.0), Vec3::Y),
        FollowCam,
    ));
    commands.spawn((
        DirectionalLight {
            illuminance: 12_000.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(8.0, 16.0, 6.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
}

/// Advance the sim tick and copy held keys into this tick's inputs.
fn drive_tick(
    keys: Res<ButtonInput<KeyCode>>,
    mut tick: ResMut<Tick>,
    mut inputs: ResMut<TickInputs>,
) {
    tick.0 += 1;
    inputs.0 = keyboard_inputs(&keys);
}

pub fn keyboard_inputs(keys: &ButtonInput<KeyCode>) -> Vec<Input> {
    let mut x: f32 = 0.0;
    let mut z: f32 = 0.0;
    if keys.pressed(KeyCode::KeyA) || keys.pressed(KeyCode::ArrowLeft) {
        x -= 1.0;
    }
    if keys.pressed(KeyCode::KeyD) || keys.pressed(KeyCode::ArrowRight) {
        x += 1.0;
    }
    if keys.pressed(KeyCode::KeyW) || keys.pressed(KeyCode::ArrowUp) {
        z += 1.0;
    }
    if keys.pressed(KeyCode::KeyS) || keys.pressed(KeyCode::ArrowDown) {
        z -= 1.0;
    }
    let mut out = Vec::new();
    if x != 0.0 || z != 0.0 {
        let len = (x * x + z * z).sqrt();
        out.push(Input::Move {
            x: x / len,
            z: z / len,
        });
    } else {
        out.push(Input::Move { x: 0.0, z: 0.0 });
    }
    if keys.just_pressed(KeyCode::Space) {
        out.push(Input::Jump);
    }
    if keys.just_pressed(KeyCode::KeyF) {
        out.push(Input::Fire {
            dir: [0.0, 0.05, 1.0],
            speed: 28.0,
        });
    }
    out
}

#[derive(bevy::ecs::system::SystemParam)]
struct DrawAssets<'w> {
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: ResMut<'w, Assets<StandardMaterial>>,
}

fn sync_visuals(
    mut commands: Commands,
    phys: Res<Physics>,
    players: Query<&Body, With<Player>>,
    walls: Query<&Body, With<Destructible>>,
    shots: Query<&Body, With<Projectile>>,
    mut visuals: Query<(Entity, &Visual, &mut Transform)>,
    mut draw: DrawAssets,
) {
    let player_cols: Vec<ColliderHandle> = players.iter().map(|b| b.col).collect();
    let wall_cols: Vec<ColliderHandle> = walls.iter().map(|b| b.col).collect();
    let shot_cols: Vec<ColliderHandle> = shots.iter().map(|b| b.col).collect();

    let mut live: HashMap<ColliderHandle, ()> = HashMap::new();
    for (handle, collider) in phys.0.colliders.iter() {
        if !collider.is_enabled() {
            continue;
        }
        live.insert(handle, ());
        let pose = collider.position();
        let t = pose.translation;
        let r = pose.rotation;
        let transform = Transform {
            translation: Vec3::new(t.x, t.y, t.z),
            rotation: Quat::from_xyzw(r.x, r.y, r.z, r.w),
            scale: Vec3::ONE,
        };
        if let Some((_, _, mut existing)) = visuals.iter_mut().find(|(_, v, _)| v.0 == handle) {
            *existing = transform;
            continue;
        }
        let Some(mesh) = mesh_for(collider.shape(), &mut draw.meshes) else {
            continue;
        };
        let color = if player_cols.contains(&handle) {
            Color::srgb(0.95, 0.55, 0.15)
        } else if wall_cols.contains(&handle) {
            Color::srgb(0.72, 0.28, 0.24)
        } else if shot_cols.contains(&handle) {
            Color::srgb(0.95, 0.9, 0.3)
        } else {
            Color::srgb(0.45, 0.52, 0.62)
        };
        commands.spawn((
            Mesh3d(mesh),
            MeshMaterial3d(draw.materials.add(StandardMaterial {
                base_color: color,
                perceptual_roughness: 0.8,
                ..default()
            })),
            transform,
            Visual(handle),
        ));
    }

    for (entity, visual, _) in &visuals {
        if !live.contains_key(&visual.0) {
            commands.entity(entity).despawn();
        }
    }
}

fn mesh_for(shape: &dyn Shape, meshes: &mut Assets<Mesh>) -> Option<Handle<Mesh>> {
    if let Some(c) = shape.as_cuboid() {
        let h = c.half_extents;
        return Some(meshes.add(Cuboid::new(h.x * 2.0, h.y * 2.0, h.z * 2.0)));
    }
    if let Some(b) = shape.as_ball() {
        return Some(meshes.add(Sphere::new(b.radius)));
    }
    if let Some(c) = shape.as_capsule() {
        return Some(meshes.add(Capsule3d::new(c.radius, c.half_height() * 2.0)));
    }
    None
}

fn follow_player(
    phys: Res<Physics>,
    player: Query<&Body, With<Player>>,
    mut cam: Query<&mut Transform, With<FollowCam>>,
) {
    let Ok(body) = player.single() else { return };
    let Some(rb) = phys.0.bodies.get(body.rb) else {
        return;
    };
    let p = rb.translation();
    let target = Vec3::new(p.x, p.y, p.z);
    for mut transform in &mut cam {
        let desired = target + Vec3::new(0.0, 12.0, -16.0);
        transform.translation = transform.translation.lerp(desired, 0.08);
        transform.look_at(target, Vec3::Y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wasd_moves_and_space_jumps() {
        let mut keys = ButtonInput::<KeyCode>::default();
        keys.press(KeyCode::KeyW);
        keys.press(KeyCode::Space);
        let inputs = keyboard_inputs(&keys);
        assert!(matches!(inputs[0], Input::Move { x, z } if x == 0.0 && z == 1.0));
        assert!(inputs.contains(&Input::Jump));
    }

    #[test]
    fn no_keys_stops_the_player() {
        let keys = ButtonInput::<KeyCode>::default();
        let inputs = keyboard_inputs(&keys);
        assert_eq!(inputs, vec![Input::Move { x: 0.0, z: 0.0 }]);
    }

    #[test]
    fn f_fires_the_way_w_moves() {
        let mut keys = ButtonInput::<KeyCode>::default();
        keys.press(KeyCode::KeyF);
        let inputs = keyboard_inputs(&keys);
        assert!(inputs.iter().any(|input| matches!(
            input,
            Input::Fire { dir, .. } if dir[2] > 0.0
        )));
    }
}
