//! Asteroid belt: a procedurally generated swarm of small bodies between
//! Mars and Jupiter.
//!
//! Each asteroid follows a Keplerian ellipse around the Sun (heliocentric,
//! ecliptic frame). Positions are recomputed every frame from the simulation
//! time, the same way the named bodies are. To keep render cost bounded we
//! load a small set of distinct rock meshes (`ASTEROID_MODEL_PATHS`) and a
//! single shared rocky `StandardMaterial`; Bevy batches identical
//! `Handle<Mesh>` + `Handle<StandardMaterial>` pairs into instanced draws,
//! so thousands of entities boil down to a handful of draw calls.
//!
//! The orbital elements are deterministic for a given seed so the belt
//! looks the same across runs.

use super::simulation::spin_angle_radians;
use super::types::{
    AU_TO_SCENE_UNITS, RenderSettings, SECONDS_PER_DAY, SimulationState, WorldPosition,
};
use super::util::{eclipj2000_to_scene, random01};
use crate::ephemeris::orbital_position_au;
use bevy::math::DVec3;
use bevy::prelude::*;
use std::f64::consts::TAU;

/// The hand-modelled rocks, relative to the assets root. Each asteroid picks one
/// and applies a random non-uniform scale and rotation, so four shapes produce
/// thousands of visually distinct rocks while Bevy batches identical handles.
const ASTEROID_MODEL_PATHS: [&str; 4] = [
    "models/asteroids/rock_01.glb",
    "models/asteroids/rock_02.glb",
    "models/asteroids/rock_03.glb",
    "models/asteroids/rock_04.glb",
];

/// Number of asteroids spawned. ~3000 is a good middle ground: dense enough
/// to read as a belt, light enough to update every frame on the CPU.
const ASTEROID_COUNT: usize = 3_000;

/// Inner / outer edges of the main belt in AU. Loosely matches the real
/// 2.06–3.27 AU extent.
const INNER_AU: f64 = 2.1;
const OUTER_AU: f64 = 3.3;

/// Maximum eccentricity and inclination for a generated orbit. Real belt
/// asteroids cluster well below these bounds; generous caps add visual
/// variety without producing escapes or nonsensical geometry.
const MAX_ECCENTRICITY: f64 = 0.20;
const MAX_INCLINATION_RAD: f64 = 0.30; // ~17°

/// Visual radius of an "average" asteroid in scene units. The largest
/// real belt asteroid (Ceres, modelled as a named body) has a 15× visual
/// radius of 0.04, so 0.012 keeps these clearly subordinate while still
/// being visible at solar-system zoom.
const BASE_VISUAL_RADIUS: f32 = 0.012;

/// Fixed deterministic seed for orbital element generation. Change this
/// to reshuffle the belt without altering element ranges.
const SEED: u64 = 0xA57E_0A1D_BE17_5EED;

/// Orbital elements and spin of one asteroid, on its entity. Also what marks an
/// entity as part of the belt.
#[derive(Component, Clone, Copy)]
pub(super) struct AsteroidOrbit {
    /// Semi-major axis (AU).
    pub(super) a: f64,
    /// Eccentricity (0 = circle, < 1 = ellipse).
    pub(super) e: f64,
    /// Inclination relative to the ecliptic (radians).
    pub(super) i: f64,
    /// Longitude of ascending node (radians, ECLIPJ2000).
    pub(super) raan: f64,
    /// Argument of perihelion (radians).
    pub(super) arg_peri: f64,
    /// Mean anomaly at the simulation epoch (radians).
    pub(super) mean_anomaly_at_epoch: f64,
    /// Mean motion (radians / simulation second). Pre-baked from Kepler's
    /// third law assuming `GM_sun` so we don't recompute every frame.
    pub(super) mean_motion: f64,
    /// Spin rate around the asteroid's local Y axis (rad / sim second).
    pub(super) spin: f32,
    /// Attitude at simulation time zero; the spin is applied on top of it
    /// from the absolute simulation time each frame.
    pub(super) initial_rotation: Quat,
}

/// Spawn the entire belt at startup. Runs after `setup_scene` so the
/// shared starfield/lighting infrastructure is already up.
pub(super) fn spawn_asteroid_belt(
    mut commands: Commands,
    mut materials: ResMut<Assets<StandardMaterial>>,
    asset_server: Res<AssetServer>,
) {
    // Blender exports a single primitive per mesh, so `Mesh0/Primitive0` is the rock.
    let mesh_handles = ASTEROID_MODEL_PATHS
        .map(|path| asset_server.load::<Mesh>(format!("{path}#Mesh0/Primitive0")));

    // Single shared material — keeps draws batched. A muted carbonaceous
    // grey covers most C-type asteroids; individual variation comes from
    // mesh shape + scale, not colour.
    let asteroid_material = materials.add(StandardMaterial {
        base_color: Color::srgb(0.42, 0.38, 0.34),
        perceptual_roughness: 0.95,
        metallic: 0.02,
        reflectance: 0.05,
        ..default()
    });

    let mut rng_state = SEED;

    for _ in 0..ASTEROID_COUNT {
        // --- orbital elements -------------------------------------------------
        // Power-law-ish radial distribution biased slightly toward the
        // inner belt, where real density peaks.
        let r1 = random01(&mut rng_state) as f64;
        let a = INNER_AU + (OUTER_AU - INNER_AU) * r1.powf(0.85);
        let e = (random01(&mut rng_state) as f64).powi(2) * MAX_ECCENTRICITY;
        // Square biasing keeps most asteroids near the ecliptic with a
        // long tail of inclined ones — matches the observed distribution.
        let i = (random01(&mut rng_state) as f64).powi(2) * MAX_INCLINATION_RAD;
        let raan = (random01(&mut rng_state) as f64) * TAU;
        let arg_peri = (random01(&mut rng_state) as f64) * TAU;
        let mean_anomaly_at_epoch = (random01(&mut rng_state) as f64) * TAU;

        // Kepler's third law in solar-mass units: T(years) = a^1.5.
        let period_years = a.powf(1.5);
        let period_seconds = period_years * 365.25 * SECONDS_PER_DAY;
        let mean_motion = TAU / period_seconds;

        // Spin: a few hours to a couple days. Sign random for retrograde.
        let spin_hours = 4.0 + random01(&mut rng_state) * 60.0;
        let spin_sign = if random01(&mut rng_state) < 0.5 {
            -1.0
        } else {
            1.0
        };
        let spin = spin_sign * std::f32::consts::TAU / (spin_hours * 3600.0);

        // --- render params ----------------------------------------------------
        // Pick one of the base meshes; non-uniform scale + tilt produce
        // unique-looking rocks from a handful of templates.
        let variant = (random01(&mut rng_state) * ASTEROID_MODEL_PATHS.len() as f32).floor()
            as usize
            % ASTEROID_MODEL_PATHS.len();
        let size_jitter = 0.5 + random01(&mut rng_state) * 1.8; // 0.5×–2.3×
        let scale_x = BASE_VISUAL_RADIUS * size_jitter * (0.75 + random01(&mut rng_state) * 0.5);
        let scale_y = BASE_VISUAL_RADIUS * size_jitter * (0.75 + random01(&mut rng_state) * 0.5);
        let scale_z = BASE_VISUAL_RADIUS * size_jitter * (0.75 + random01(&mut rng_state) * 0.5);

        let initial_rotation = Quat::from_euler(
            EulerRot::XYZ,
            random01(&mut rng_state) * std::f32::consts::TAU,
            random01(&mut rng_state) * std::f32::consts::TAU,
            random01(&mut rng_state) * std::f32::consts::TAU,
        );

        commands.spawn((
            Mesh3d(mesh_handles[variant].clone()),
            MeshMaterial3d(asteroid_material.clone()),
            Transform {
                rotation: initial_rotation,
                scale: Vec3::new(scale_x, scale_y, scale_z),
                ..default()
            },
            WorldPosition::default(), // overwritten on first frame
            AsteroidOrbit {
                a,
                e,
                i,
                raan,
                arg_peri,
                mean_anomaly_at_epoch,
                mean_motion,
                spin,
                initial_rotation,
            },
        ));
    }
}

/// Per-frame: re-evaluate every asteroid's heliocentric position and spin
/// phase from `simulation_state.elapsed_simulation_days`, so the belt is a
/// pure function of the simulation clock like the named bodies.
pub(super) fn update_asteroid_positions(
    simulation_state: Res<SimulationState>,
    render_settings: Res<RenderSettings>,
    mut query: Query<(&AsteroidOrbit, &mut Transform, &mut WorldPosition)>,
) {
    if !render_settings.asteroids_enabled {
        return;
    }

    let elapsed_seconds = simulation_state.elapsed_simulation_days * SECONDS_PER_DAY;

    for (orbit, mut transform, mut world_position) in &mut query {
        let position_au = kepler_position(orbit, elapsed_seconds);
        world_position.0 = eclipj2000_to_scene(
            [position_au.x, position_au.y, position_au.z],
            AU_TO_SCENE_UNITS,
        );
        transform.rotation = orbit.initial_rotation
            * Quat::from_rotation_y(spin_angle_radians(orbit.spin, elapsed_seconds));
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Kepler helpers
// ─────────────────────────────────────────────────────────────────────────────

/// Heliocentric position in the ECLIPJ2000 frame (AU), from the orbital
/// elements at simulation time `t` (seconds since epoch).
fn kepler_position(orbit: &AsteroidOrbit, t_seconds: f64) -> DVec3 {
    DVec3::from_array(orbital_position_au(
        orbit.a,
        orbit.e,
        orbit.i,
        orbit.raan,
        orbit.arg_peri,
        orbit.mean_anomaly_at_epoch + orbit.mean_motion * t_seconds,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kepler_position_stays_within_orbit_bounds() {
        // A circular 2.7 AU orbit should stay near 2.7 AU at all times.
        let orbit = AsteroidOrbit {
            a: 2.7,
            e: 0.0,
            i: 0.0,
            raan: 0.0,
            arg_peri: 0.0,
            mean_anomaly_at_epoch: 0.0,
            mean_motion: TAU / (3.0 * 365.25 * SECONDS_PER_DAY),
            spin: 0.0,
            initial_rotation: Quat::IDENTITY,
        };
        for k in 0..32 {
            let t = k as f64 * SECONDS_PER_DAY * 30.0;
            let p = kepler_position(&orbit, t);
            let r = p.length();
            assert!((r - 2.7).abs() < 1e-9, "r={r} drifted from 2.7 AU");
            assert!(p.z.abs() < 1e-9, "circular ecliptic orbit should have z≈0");
        }
    }
}
