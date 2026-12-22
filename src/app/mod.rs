mod asteroids;
mod camera;
#[cfg(feature = "spice")]
mod clouds;
mod materials;
#[cfg(feature = "raytracing")]
mod raytracing;
mod render;
mod setup;
mod simulation;
mod theme;
mod types;
mod ui;
mod util;

use crate::ephemeris::{SpiceEphemeris, build_horizons_client};
use bevy::light::SimulationLightSystems;
use bevy::log::{BoxedLayer, LogPlugin, tracing_subscriber};
use bevy::math::DVec3;
use bevy::pbr::MaterialPlugin;
use bevy::pbr::generate::filtering_system;
use bevy::post_process::auto_exposure::AutoExposurePlugin;
use bevy::prelude::*;
use bevy::render::{Render, RenderApp, RenderSystems};
use bevy::transform::TransformSystems;
use bevy_egui::{EguiGlobalSettings, EguiPlugin, EguiPrimaryContextPass};
use chrono::Datelike;
use materials::{CloudMaskMaterial, PlanetAtmosphereMaterial, PlanetRingMaterial};
use std::f32::consts::PI;
use std::sync::Mutex;
use std::time::Duration;
use types::{
    AppPaths, AppStatus, BODIES, BodyRuntime, BodyTrails, DatePickerRange, EnvironmentMapFiltered,
    EphemerisResource, HoldRenderOrigin, HorizonsHttpClient, HorizonsSyncState, OrbitCameraState,
    RenderOrigin, RenderSettings, SimulationEpoch, SimulationState, TextureStatus,
};

/// Log file mirroring the terminal output, overwritten on every run. Written to
/// the working directory, or to the temp directory when that is read-only (an
/// install under Program Files, which also has no terminal to fall back on).
const LOG_FILE_NAME: &str = "solar-navigator.log";

/// `LogPlugin::custom_layer`: a second formatter that writes every event the
/// terminal shows (same filter, no ANSI colours) to `LOG_FILE_NAME`. Panics and
/// anything printed straight to stderr bypass it.
fn log_file_layer(_app: &mut App) -> Option<BoxedLayer> {
    let file = std::fs::File::create(LOG_FILE_NAME)
        .or_else(|_| std::fs::File::create(std::env::temp_dir().join(LOG_FILE_NAME)));
    let file = match file {
        Ok(file) => file,
        Err(err) => {
            // The logger is what's being built, so stderr is all there is.
            eprintln!("Could not create {LOG_FILE_NAME}: {err}");
            return None;
        }
    };
    Some(Box::new(
        tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(Mutex::new(file)),
    ))
}

pub(crate) fn run() {
    let assets_root = util::resolve_assets_root();
    let asset_file_path = assets_root.to_string_lossy().to_string();
    let spice_dir = assets_root.join("spice");

    let ephemeris = SpiceEphemeris::new(&spice_dir);
    let status_line = ephemeris.status_line().to_string();
    let spice_enabled = ephemeris.is_spice_enabled();
    let date_picker_range = DatePickerRange::from_coverage(ephemeris.spice_coverage_unix_days());
    // The one launch instant: the ephemeris anchors every analytic position
    // and the SPICE epoch to it, and the panel's date label and picker start
    // from the same value, so simulation day 0 means one date everywhere.
    let start_utc = ephemeris.start_utc();

    let horizons_client = build_horizons_client(Duration::from_secs(2));
    let horizons_client_error = horizons_client.as_ref().err().cloned();

    let mut app = App::new();
    app.insert_resource(ClearColor(Color::srgba(0.003, 0.005, 0.02, 1.0)))
        .insert_resource(AppPaths { assets_root })
        .insert_resource(AppStatus {
            spice_enabled,
            status_line,
        })
        .insert_resource(HorizonsSyncState::new(BODIES.len()))
        .insert_resource(TextureStatus::default())
        .insert_resource(SimulationState {
            picker_year: start_utc.year(),
            picker_month: start_utc.month(),
            picker_day: start_utc.day(),
            ..SimulationState::default()
        })
        .insert_resource(RenderSettings::default())
        .insert_resource(BodyRuntime {
            positions: vec![DVec3::ZERO; BODIES.len()],
        })
        .insert_resource(BodyTrails::new(BODIES.len()))
        .insert_resource(RenderOrigin::default())
        .insert_resource(HoldRenderOrigin::default())
        .insert_resource(SimulationEpoch { start_utc })
        .insert_resource(date_picker_range)
        .insert_resource(OrbitCameraState {
            mode: types::CameraMode::default(),
            yaw: PI,
            pitch: (55.0 / types::DEFAULT_ORBIT_DISTANCE).asin(),
            distance: types::DEFAULT_ORBIT_DISTANCE,
            min_distance: 0.05,
            max_distance: types::MAX_ORBIT_DISTANCE,
            target: DVec3::ZERO,
            pan_offset: DVec3::ZERO,
            free_position: DVec3::ZERO,
            free_yaw: 0.0,
            free_pitch: 0.0,
        })
        .insert_non_send(EphemerisResource { ephemeris })
        // We spawn our own dedicated UI-only camera for egui in setup::setup_scene
        // (see the comment there) instead of letting bevy_egui auto-attach a
        // primary context to the first camera it finds.
        .insert_resource(EguiGlobalSettings {
            auto_create_primary_context: false,
            ..default()
        })
        .add_plugins(
            DefaultPlugins
                .set(AssetPlugin {
                    file_path: asset_file_path,
                    ..default()
                })
                .set(LogPlugin {
                    custom_layer: log_file_layer,
                    ..default()
                }),
        )
        .add_plugins(MaterialPlugin::<PlanetAtmosphereMaterial>::default())
        .add_plugins(MaterialPlugin::<PlanetRingMaterial>::default())
        .add_plugins(MaterialPlugin::<CloudMaskMaterial>::default())
        .add_plugins(AutoExposurePlugin)
        // Bindless egui page-faulted the GPU on DX12 (RGD capture, 2026-10-16:
        // the sampler-array lookup in egui.wgsl's fs_main). The panel draws only a
        // couple of textures, so bindless saves next to nothing anyway.
        .add_plugins(EguiPlugin {
            bindless_mode_array_size: None,
        })
        // These are known before the App exists, but logging only starts with
        // `LogPlugin`, so report them from the first frame to reach the log file.
        .add_systems(Startup, move |app_status: Res<AppStatus>| {
            info!("{}", app_status.status_line);
            if let Some(err) = &horizons_client_error {
                warn!("Horizons HTTP client unavailable: {err}");
            }
        })
        .add_systems(
            Startup,
            (
                setup::setup_scene,
                setup::start_horizons_sync,
                asteroids::spawn_asteroid_belt,
            )
                .chain(),
        );
    add_update_systems(&mut app);
    app.add_systems(
        PostUpdate,
        (
            render::apply_render_origin.before(TransformSystems::Propagate),
            render::fit_shadow_cascades
                .after(SimulationLightSystems::UpdateDirectionalLightCascades)
                .before(SimulationLightSystems::UpdateLightFrusta),
        ),
    )
    .add_systems(
        EguiPrimaryContextPass,
        (theme::apply_theme, ui::draw_side_panel).chain(),
    );

    // The raytracing experiment measures GPU cost by frame time, which the
    // 60 fps cap would hide; `raytracing.rs` also turns vsync off for this.
    #[cfg(feature = "raytracing")]
    let capped = !raytracing::uncapped();
    #[cfg(not(feature = "raytracing"))]
    let capped = true;
    if capped {
        app.add_systems(Last, render::cap_frame_rate);
    }

    // The raytracing experiment schedules its own version of this.
    #[cfg(not(feature = "raytracing"))]
    app.add_systems(Update, render::fit_viewport_beside_panel);
    #[cfg(feature = "raytracing")]
    app.add_plugins(raytracing::RaytracingPlugin);

    // NASA's daily cloud imagery for Earth (the portable build has no HTTP
    // client and keeps the static map).
    #[cfg(feature = "spice")]
    app.add_systems(Startup, clouds::start_daily_clouds)
        .add_systems(Update, clouds::apply_daily_clouds);

    if let Ok(client) = horizons_client {
        app.insert_resource(HorizonsHttpClient { client });
    }

    // The render world reports when the sky's environment map has been
    // filtered, so the main world can stop Bevy re-filtering it every frame.
    let environment_map_filtered = EnvironmentMapFiltered::default();
    app.insert_resource(environment_map_filtered.clone());
    if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
        render_app
            .insert_resource(environment_map_filtered)
            .add_systems(
                Render,
                setup::detect_environment_map_filtered
                    .after(filtering_system)
                    .before(RenderSystems::Render),
            );
    }

    app.run();
}

/// The per-frame systems and their ordering, apart from the feature-gated ones
/// `run` adds itself. Separate so a test can build this schedule without a window.
fn add_update_systems(app: &mut App) {
    app.add_systems(
        Update,
        (
            // Input that changes the clock runs before this frame's
            // ephemeris pass, so a pause or Backspace reset shows at once.
            (
                simulation::keyboard_controls,
                simulation::advance_simulation_time,
                simulation::update_body_positions,
            )
                .chain(),
            // Everything that reads `BodyRuntime::positions` waits for
            // the ephemeris pass. `update_body_positions` is a NonSend
            // system pinned to the main thread; without these edges a
            // reader could run first on a worker and place an atmosphere
            // or ring where its body was last frame — at the 100 000×
            // speed cap that is half an Earth-halo radius behind.
            (
                (
                    simulation::sync_atmosphere_positions,
                    simulation::sync_cloud_layers,
                    simulation::sync_ring_positions,
                    // Reads the clock rather than the positions.
                    asteroids::update_asteroid_positions,
                ),
                // Everything that moves the camera, one after another. A jump
                // moves it and clears any pan before tracking follows the body.
                (
                    simulation::apply_body_scale,
                    camera::toggle_camera_mode,
                    camera::free_camera_input,
                    camera::orbit_camera_input,
                    camera::handle_jump_requests,
                    camera::track_selected_body,
                )
                    .chain(),
            )
                .chain()
                .after(simulation::update_body_positions),
            setup::process_horizons_sync_requests,
            setup::poll_horizons_sync_task,
            setup::refresh_texture_status,
            setup::sync_environment_lighting_from_sky,
            setup::freeze_filtered_environment_map,
            asteroids::sync_asteroid_visibility,
            setup::set_window_icon,
        ),
    )
    .add_systems(
        Update,
        (
            // Fixes this frame's floating origin, so it runs after the last
            // system that moves the camera; everything that reads the camera
            // or `RenderOrigin` in `Update` runs after it.
            camera::update_camera_transform.after(camera::track_selected_body),
            render::sync_shader_sun_positions.after(camera::update_camera_transform),
            simulation::sync_ring_material_uniforms.after(camera::update_camera_transform),
            render::apply_lighting_preset.after(camera::update_camera_transform),
            render::scale_view_dependent_effects.after(camera::update_camera_transform),
            render::sync_visibility_toggles,
            (render::record_body_trails, render::draw_body_trails)
                .chain()
                .after(camera::update_camera_transform),
            render::draw_orbit_paths
                .after(camera::update_camera_transform)
                .after(simulation::update_body_positions),
            render::update_window_title,
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn systems_sharing_the_clock_bodies_or_camera_are_ordered() {
        let mut app = App::new();
        add_update_systems(&mut app);
        let mut schedule = app
            .world_mut()
            .resource_mut::<Schedules>()
            .remove(Update)
            .unwrap();
        schedule.initialize(app.world_mut()).unwrap();

        let world = app.world();
        let shared = [
            world.component_id::<SimulationState>().unwrap(),
            world.component_id::<BodyRuntime>().unwrap(),
            world.component_id::<OrbitCameraState>().unwrap(),
            world.component_id::<RenderOrigin>().unwrap(),
        ];
        // Initializing moves the systems out of the graph, names included.
        let names: HashMap<_, _> = schedule
            .systems()
            .unwrap()
            .map(|(key, system)| (key, system.name().shortname().to_string()))
            .collect();
        let unordered: Vec<_> = schedule
            .graph()
            .conflicting_systems()
            .iter()
            .filter(|(_, _, data)| data.iter().any(|id| shared.contains(id)))
            .map(|(a, b, _)| format!("{} / {}", names[a], names[b]))
            // A window title one frame late is harmless.
            .filter(|pair| !pair.contains("update_window_title"))
            .collect();
        assert!(unordered.is_empty(), "{unordered:#?}");
    }
}
