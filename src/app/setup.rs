use super::materials::{
    CloudMask, CloudMaskMaterial, PlanetAtmosphereMaterial, PlanetRingMaterial, ScatteringMaterial,
};
use super::simulation::position_is_reconstructed;
use super::types::{
    AppPaths, AppStatus, BODIES, BodyEntity, BodyLayer, CloudKind, EnvironmentMapFiltered,
    EphemerisResource, HorizonsSyncResult, HorizonsSyncState, HorizonsSyncTaskInput,
    HorizonsTargetSample, KM_PER_AU, LayerKind, LightingRig, MainCamera, PlanetTextureEntry,
    PlanetTextureRegistry, StarsBackdrop, TextureStatus, WorldPosition, model_scale, pole_rotation,
};
use super::util::{
    color_from_rgba, eclipj2000_to_scene, equirectangular_to_cubemap_image, linear_from_rgb,
    resolve_texture_load_path, sphere_mesh,
};
use crate::ephemeris::{fetch_horizons_positions_au, horizons_command_for_target};
use bevy::camera::CameraOutputMode;
use bevy::camera::visibility::RenderLayers;
use bevy::core_pipeline::prepass::{DepthPrepass, NormalPrepass};
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::light::{GeneratedEnvironmentMapLight, NotShadowCaster};
use bevy::math::DVec3;
use bevy::pbr::generate::{GeneratorBindGroups, GeneratorPipelines, RenderEnvironmentMap};
use bevy::pbr::{ContactShadows, ScreenSpaceAmbientOcclusion};
use bevy::post_process::auto_exposure::AutoExposure;
use bevy::post_process::bloom::Bloom;
use bevy::prelude::*;
use bevy::render::render_resource::{BlendState, PipelineCache};
use bevy::tasks::{AsyncComputeTaskPool, futures_lite::future};
use bevy_egui::PrimaryEguiContext;
use chrono::{SubsecRound, Utc};
use std::sync::atomic::Ordering;

static ICON_PNG_SMALL: &[u8] = include_bytes!("../../assets/icon/AppIcon.iconset/icon_32x32.png");
// Only consumed by the Windows-specific taskbar icon path in `set_window_icon`.
#[cfg(target_os = "windows")]
static ICON_PNG_LARGE: &[u8] = include_bytes!("../../assets/icon/AppIcon.iconset/icon_256x256.png");

const HORIZONS_RETRY_BASE_DELAY_SECS: f64 = 1.0;
const HORIZONS_RETRY_MAX_DELAY_SECS: f64 = 30.0;
const HORIZONS_RETRY_MAX_ATTEMPTS: u32 = 5;

#[derive(Resource)]
pub(super) struct SkyEnvironmentState {
    source_equirect_texture: Handle<Image>,
    generated_cubemap: Option<Handle<Image>>,
    applied_to_camera: bool,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn setup_scene(
    mut commands: Commands,
    paths: Res<AppPaths>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut atmosphere_materials: ResMut<Assets<PlanetAtmosphereMaterial>>,
    mut ring_materials: ResMut<Assets<PlanetRingMaterial>>,
    mut scattering_materials: ResMut<Assets<ScatteringMaterial>>,
    mut cloud_materials: ResMut<Assets<CloudMaskMaterial>>,
    mut images: ResMut<Assets<Image>>,
    asset_server: Res<AssetServer>,
) {
    commands.insert_resource(GlobalAmbientLight {
        color: Color::WHITE,
        brightness: 0.3,
        ..default()
    });

    let camera_translation = Vec3::new(0.0, 55.0, -180.0);
    commands.spawn((
        Camera3d::default(),
        Msaa::Off,
        Tonemapping::AcesFitted,
        // Auto-exposure evens out the view between a sunlit limb and deep
        // space. The range is kept to ±2 stops, far inside Bevy's ±8 default:
        // planet shading comes from the distance-independent directional
        // light (`render.rs:apply_lighting_preset`), so there is no
        // inverse-square dimming to compensate for, and a wider range would
        // let a frame of mostly black sky over-brighten whatever is in it.
        AutoExposure {
            range: -2.0..=2.0,
            speed_brighten: 2.0,
            speed_darken: 3.0,
            ..AutoExposure::default()
        },
        Bloom {
            intensity: 0.11,
            high_pass_frequency: 0.92,
            ..Bloom::NATURAL
        },
        Transform::from_translation(camera_translation).looking_at(Vec3::ZERO, Vec3::Y),
        MainCamera,
        // Depth and normal prepasses feed SSAO.
        DepthPrepass,
        NormalPrepass,
        // SSAO adds subtle ambient occlusion at sphere edges and
        // the planet-space terminator boundary.
        ScreenSpaceAmbientOcclusion::default(),
        // Screen-space contact shadows sharpen small-scale shadow detail
        // (e.g. ring-on-planet, rock-on-rock in the asteroid belt) that the
        // shadow map alone is too coarse to resolve.
        ContactShadows::default(),
    ));

    // Egui's overlay pass and Bloom's PostProcess composite pass are both
    // only loosely ordered (`.after(EarlyPostProcess)`/`.in_set(PostProcess)`)
    // against each other in the Core3d schedule (seen on Bevy 0.19 and not
    // re-tested on 0.20), and empirically the
    // scheduler runs Bloom's view-target swap after egui's paint — silently
    // erasing the whole side panel. Give egui its own dedicated UI-only
    // camera (no world geometry, alpha-blended on top at a higher `order`)
    // so it composites after the *entire* fully bloomed/tonemapped 3D output
    // instead of racing part of that pipeline. Matches bevy_egui's own
    // `side_panel` example for this Bevy/egui version pairing.
    commands.spawn((
        PrimaryEguiContext,
        Camera2d,
        RenderLayers::none(),
        Camera {
            order: 1,
            output_mode: CameraOutputMode::Write {
                blend_state: Some(BlendState::ALPHA_BLENDING),
                clear_color: ClearColorConfig::None,
            },
            clear_color: ClearColorConfig::Custom(Color::NONE),
            ..default()
        },
    ));

    // Both lights get their intensity, colour, shadows and (for `sky_fill`)
    // direction from `render.rs:apply_lighting_preset` every frame; only the
    // point light's range is set here.
    let solar_key = commands
        .spawn((
            PointLight {
                range: 14_000.0,
                ..default()
            },
            // The Sun sits at the world origin, which is not the render
            // origin — `apply_render_origin` places it relative to the camera.
            WorldPosition::default(),
        ))
        .id();

    let sky_fill = commands.spawn(DirectionalLight::default()).id();

    commands.insert_resource(LightingRig {
        solar_key,
        sky_fill,
    });

    let texture_dir = paths.assets_root.join("textures");

    let mut texture_registry = PlanetTextureRegistry::default();

    for (index, spec) in BODIES.iter().enumerate() {
        if let Some(model_file) = spec.model_file {
            // Spacecraft: a glTF scene instead of a textured sphere, with no
            // atmosphere/cloud/ring layers. `update_body_positions` places and
            // orients it like any other body.
            commands.spawn((
                WorldAssetRoot(asset_server.load(GltfAssetLabel::Scene(0).from_asset(model_file))),
                Transform::from_scale(Vec3::splat(model_scale(spec))),
                WorldPosition::default(),
                BodyEntity { index },
            ));
            continue;
        }

        let sphere_handle = sphere_mesh(&mut meshes, spec.visual_radius, spec.mesh_subdivisions);

        // Prefer a generated GPU-compressed variant (.ktx2/.dds) when present,
        // otherwise fall back to the plain downloaded image.
        let texture_handle =
            resolve_texture_load_path(&texture_dir, spec.texture_file).map(|relative_path| {
                let handle = asset_server.load(relative_path.clone());
                texture_registry.entries.push(PlanetTextureEntry {
                    body_name: spec.display_name,
                    path: relative_path,
                    handle: handle.clone(),
                });
                handle
            });

        if texture_handle.is_none() {
            warn!(
                "Texture file missing for {}: no {} (or .ktx2/.dds) in {}",
                spec.display_name,
                spec.texture_file,
                texture_dir.display()
            );
        }

        let base_color = if texture_handle.is_some() {
            Color::WHITE
        } else {
            color_from_rgba(spec.color)
        };

        let material = materials.add(StandardMaterial {
            base_color,
            base_color_texture: texture_handle,
            metallic: spec.metallic,
            perceptual_roughness: spec.roughness,
            // Lower reflectance reduces broad specular wash on textured planets.
            reflectance: 0.08,
            emissive: linear_from_rgb(spec.emissive),
            cull_mode: None,
            ..default()
        });

        let body_entity = commands
            .spawn((
                Mesh3d(sphere_handle),
                MeshMaterial3d(material),
                // Stand the mesh's +Z pole on the body's spin pole; the per-frame
                // spin in `update_body_positions` rebuilds this from the same
                // rotation plus the phase. Tilts e.g. Pluto onto its side.
                Transform::from_rotation(pole_rotation(spec)),
                WorldPosition::default(),
                BodyEntity { index },
            ))
            .id();

        if index == 0 {
            commands.entity(body_entity).insert(NotShadowCaster);
        }

        if let Some(air) = &spec.scattering {
            let material = ScatteringMaterial::new(air, spec);
            commands.spawn((
                Mesh3d(sphere_mesh(
                    &mut meshes,
                    material.mesh_radius(),
                    spec.mesh_subdivisions,
                )),
                MeshMaterial3d(scattering_materials.add(material)),
                Transform::default(),
                WorldPosition::default(),
                BodyLayer {
                    index,
                    kind: LayerKind::Atmosphere,
                },
                NotShadowCaster,
            ));
        } else if spec.atmosphere_scale > 1.0 {
            let atmosphere_mesh = sphere_mesh(
                &mut meshes,
                spec.visual_radius * spec.atmosphere_scale,
                spec.mesh_subdivisions,
            );

            let atmosphere_material = atmosphere_materials.add(PlanetAtmosphereMaterial {
                tint: color_from_rgba(spec.atmosphere_emissive).to_linear(),
                // density, rim power, forward phase power, brightness
                params: Vec4::new(
                    (spec.atmosphere_emissive[3] * 1.75).clamp(0.05, 0.35),
                    2.4,
                    8.0,
                    1.6,
                ),
                // Set every frame by `sync_shader_sun_positions`.
                sun_position: Vec4::ZERO,
                shell: Vec4::new((1.0 - spec.atmosphere_scale.powi(-2)).sqrt(), 0.0, 0.0, 0.0),
            });

            commands.spawn((
                Mesh3d(atmosphere_mesh),
                MeshMaterial3d(atmosphere_material),
                Transform::default(),
                WorldPosition::default(),
                BodyLayer {
                    index,
                    kind: LayerKind::Atmosphere,
                },
                NotShadowCaster,
            ));
        }

        if let Some(clouds) = spec.clouds {
            let cloud_texture =
                resolve_texture_load_path(&texture_dir, clouds.texture_file).map(|relative_path| {
                    let handle = asset_server.load(relative_path.clone());
                    texture_registry.entries.push(PlanetTextureEntry {
                        body_name: spec.display_name,
                        path: relative_path,
                        handle: handle.clone(),
                    });
                    handle
                });
            if cloud_texture.is_none() {
                warn!(
                    "Cloud texture missing for {}: no {} in {}",
                    spec.display_name,
                    clouds.texture_file,
                    texture_dir.display()
                );
            }

            let cloud_mesh = sphere_mesh(
                &mut meshes,
                spec.visual_radius * clouds.shell_scale,
                spec.mesh_subdivisions,
            );
            // Default back-face culling renders only the near hemisphere of the
            // shell — correct for a translucent layer over an opaque body.
            let lit_white = StandardMaterial {
                base_color: Color::WHITE,
                base_color_texture: cloud_texture.clone(),
                metallic: 0.0,
                perceptual_roughness: 0.9,
                reflectance: 0.05,
                alpha_mode: AlphaMode::Blend,
                ..default()
            };
            let layer = (
                Mesh3d(cloud_mesh),
                // Same pole pre-rotation as the body; `sync_cloud_layers` then
                // turns it every frame.
                Transform::from_rotation(pole_rotation(spec)),
                WorldPosition::default(),
                BodyLayer {
                    index,
                    kind: LayerKind::Clouds,
                },
                NotShadowCaster,
            );
            match clouds.kind {
                // The JPEG cloud map carries no alpha channel, so a uniform
                // alpha makes the whole deck semi-transparent.
                CloudKind::Overcast { .. } if cloud_texture.is_some() => {
                    let material = materials.add(StandardMaterial {
                        base_color: Color::srgba(1.0, 1.0, 1.0, 0.9),
                        ..lit_white
                    });
                    commands.spawn((layer, MeshMaterial3d(material)));
                }
                CloudKind::Overcast { .. } => {}
                CloudKind::Weather => {
                    // Spawned even without a map, since the daily imagery may
                    // still arrive (`clouds.rs`); hidden until one exists, as an
                    // untextured mask would be one white sphere.
                    let visibility = if cloud_texture.is_some() {
                        Visibility::Inherited
                    } else {
                        Visibility::Hidden
                    };
                    let material = cloud_materials.add(CloudMaskMaterial {
                        base: lit_white,
                        extension: CloudMask { opacity: 0.95 },
                    });
                    commands.spawn((layer, visibility, MeshMaterial3d(material)));
                }
            }
        }

        if let Some(ring) = spec.rings {
            // Same .ktx2 -> .dds -> .png preference as the body maps. The ring
            // strip is 8192x500 (both already 4-aligned, so no block-alignment
            // resize) and BC7/ASTC keep its alpha, which the shader relies on.
            let ring_texture = match resolve_texture_load_path(&texture_dir, "saturn_ring.png") {
                Some(relative_path) => asset_server.load::<Image>(relative_path),
                None => {
                    // PlanetRingMaterial requires a texture handle; fall back to
                    // Bevy's default 1x1 white image so the tint colour drives the appearance.
                    images.add(Image::default())
                }
            };
            let ring_handle = meshes.add(
                Annulus::new(ring.inner_radius, ring.outer_radius)
                    .mesh()
                    .resolution(128),
            );
            let ring_material = ring_materials.add(PlanetRingMaterial {
                tint: Color::srgba(0.83, 0.77, 0.56, 0.92).to_linear(),
                // x = inner_radius, y = outer_radius, z = planet_radius (umbra),
                // w = ring_brightness
                params: Vec4::new(
                    ring.inner_radius,
                    ring.outer_radius,
                    spec.visual_radius,
                    1.15,
                ),
                // x = forward_scatter, y = back_scatter, z = specular, w = ambient
                lighting: Vec4::new(0.65, 0.45, 0.35, 0.06),
                // Updated each frame from BodyRuntime::positions.
                planet_position: Vec4::ZERO,
                color_texture: ring_texture,
                // Set every frame by `sync_shader_sun_positions`.
                sun_position: Vec4::ZERO,
            });
            // Lay the disc in the equatorial plane of the pole the planet
            // itself spins about, so rings and spin axis cannot disagree.
            commands.spawn((
                Mesh3d(ring_handle),
                MeshMaterial3d(ring_material),
                Transform::from_rotation(pole_rotation(spec)),
                WorldPosition::default(),
                BodyLayer {
                    index,
                    kind: LayerKind::Rings,
                },
                NotShadowCaster,
            ));
        }
    }

    commands.insert_resource(texture_registry);

    let milky_way_path = texture_dir.join("milky_way_8k.png");
    if milky_way_path.is_file() {
        let sky_texture = asset_server.load("textures/milky_way_8k.png");
        let sky_mesh = sphere_mesh(&mut meshes, super::types::STARFIELD_RADIUS, 96);
        let sky_material = materials.add(StandardMaterial {
            base_color: Color::WHITE,
            base_color_texture: Some(sky_texture.clone()),
            emissive: LinearRgba::BLACK,
            unlit: true,
            cull_mode: None,
            ..default()
        });

        commands.spawn((
            Mesh3d(sky_mesh),
            MeshMaterial3d(sky_material),
            Transform::default(),
            StarsBackdrop,
            NotShadowCaster,
        ));
        commands.insert_resource(SkyEnvironmentState {
            source_equirect_texture: sky_texture,
            generated_cubemap: None,
            applied_to_camera: false,
        });
    } else {
        warn!(
            "Milky Way backdrop not found at {}; the sky stays plain and casts no light. \
             Textures are not stored in git; fetch them with \
             `scripts/download_textures_solar_system_scope.sh` (or the .ps1 port).",
            milky_way_path.display()
        );
    }
}

pub(super) fn sync_environment_lighting_from_sky(
    mut commands: Commands,
    sky_environment: Option<ResMut<SkyEnvironmentState>>,
    mut images: ResMut<Assets<Image>>,
    camera_query: Query<Entity, With<MainCamera>>,
) {
    let Some(mut sky_environment) = sky_environment else {
        return;
    };
    if sky_environment.applied_to_camera {
        return;
    }

    if sky_environment.generated_cubemap.is_none() {
        let Some(source_image) = images.get(&sky_environment.source_equirect_texture) else {
            return;
        };

        let Some(cubemap_image) = equirectangular_to_cubemap_image(source_image, 256) else {
            return;
        };
        sky_environment.generated_cubemap = Some(images.add(cubemap_image));
    }

    let Some(cubemap_handle) = sky_environment.generated_cubemap.clone() else {
        return;
    };

    for camera_entity in &camera_query {
        commands
            .entity(camera_entity)
            .insert(GeneratedEnvironmentMapLight {
                environment_map: cubemap_handle.clone(),
                // Kept low: the sky only faintly fills what the sun light misses.
                intensity: 150.0,
                rotation: Quat::IDENTITY,
                affects_lightmapped_mesh_diffuse: true,
            });
    }

    sky_environment.applied_to_camera = true;
}

/// Render world: raises `EnvironmentMapFiltered` on the first frame the sky's
/// environment map is actually filtered. The filter passes skip themselves
/// until their compute pipelines finish compiling, and `PipelineCache` only
/// marks pipelines ready in `RenderSystems::Render`, so running right after
/// `filtering_system` sees exactly the readiness the filter saw.
pub(super) fn detect_environment_map_filtered(
    flag: Res<EnvironmentMapFiltered>,
    pipelines: Option<Res<GeneratorPipelines>>,
    pipeline_cache: Res<PipelineCache>,
    maps: Query<(), (With<GeneratorBindGroups>, With<RenderEnvironmentMap>)>,
) {
    let Some(pipelines) = pipelines else {
        return;
    };
    let ready = [
        pipelines.copy,
        pipelines.downsample_first,
        pipelines.downsample_second,
        pipelines.radiance,
        pipelines.irradiance,
    ]
    .into_iter()
    .all(|id| pipeline_cache.get_compute_pipeline(id).is_some());
    if ready && !maps.is_empty() {
        flag.0.store(true, Ordering::Relaxed);
    }
}

/// Bevy re-filters a `GeneratedEnvironmentMapLight` every frame for as long as
/// the component exists, which cost ~3.6 ms of GPU time per frame (measured
/// 2026-10-20, RX 6900 XT) for a sky that never changes. Once the maps have
/// been filtered, drop the component: the filtered `EnvironmentMapLight` it
/// left on the camera keeps lighting the scene from the same GPU textures.
pub(super) fn freeze_filtered_environment_map(
    mut commands: Commands,
    flag: Res<EnvironmentMapFiltered>,
    cameras: Query<Entity, (With<MainCamera>, With<GeneratedEnvironmentMapLight>)>,
) {
    if !flag.0.load(Ordering::Relaxed) {
        return;
    }
    for camera in &cameras {
        commands
            .entity(camera)
            .remove::<GeneratedEnvironmentMapLight>();
    }
}

pub(super) fn start_horizons_sync(
    app_status: Res<AppStatus>,
    ephemeris: NonSend<EphemerisResource>,
    mut horizons_sync: ResMut<HorizonsSyncState>,
) {
    *horizons_sync = HorizonsSyncState::new(BODIES.len());

    queue_horizons_sync_task(&app_status, &ephemeris, &mut horizons_sync);
}

pub(super) fn process_horizons_sync_requests(
    time: Res<Time>,
    app_status: Res<AppStatus>,
    ephemeris: NonSend<EphemerisResource>,
    mut horizons_sync: ResMut<HorizonsSyncState>,
) {
    if horizons_sync.task.is_some() {
        return;
    }

    let now_seconds = time.elapsed_secs_f64();
    let scheduled_retry_due = should_trigger_scheduled_retry(&horizons_sync, now_seconds);
    let manual_retry_requested = horizons_sync.retry_requested;
    if !manual_retry_requested && !scheduled_retry_due {
        return;
    }

    if manual_retry_requested {
        horizons_sync.retry_attempt = 0;
    }
    horizons_sync.retry_requested = false;
    horizons_sync.next_retry_deadline_seconds = None;

    queue_horizons_sync_task(&app_status, &ephemeris, &mut horizons_sync);
}

pub(super) fn poll_horizons_sync_task(
    time: Res<Time>,
    mut horizons_sync: ResMut<HorizonsSyncState>,
) {
    let Some(task) = horizons_sync.task.as_mut() else {
        return;
    };

    let Some(result) = future::block_on(future::poll_once(task)) else {
        return;
    };

    horizons_sync.task = None;
    apply_horizons_sync_result(&mut horizons_sync, result, time.elapsed_secs_f64());

    info!("{}", horizons_sync.status_line);
    for failure in &horizons_sync.failures {
        warn!("Horizons sync issue: {failure}");
    }
}

/// Bodies the Horizons sync has nothing useful to say about.
///
/// The Sun sits at the origin of the heliocentric frame, so its offset is
/// meaningless by construction. The reconstructed satellites (Charon and the
/// Galilean moons) have their scene positions overwritten from their primary
/// after the ephemeris pass, so an offset fetched for them is discarded before
/// it reaches a transform — see `simulation::RECONSTRUCTED_TARGETS`.
///
/// Skipping them keeps the reported max Δ meaningful: Charon's fallback orbit
/// is an analytic circle standing in for Pluto, which put it ~53 AU from where
/// Horizons reports it and made the status line's headline number an inert
/// figure that masked the real worst case among corrected bodies.
fn horizons_sync_skips_target(spice_target: &str) -> bool {
    spice_target.eq_ignore_ascii_case("SUN") || position_is_reconstructed(spice_target)
}

fn queue_horizons_sync_task(
    app_status: &AppStatus,
    ephemeris: &EphemerisResource,
    horizons_sync: &mut HorizonsSyncState,
) {
    if !app_status.spice_enabled {
        horizons_sync.status_line = "Horizons sync disabled: SPICE mode not active".to_string();
        return;
    }

    // Whole seconds, so SPICE is read at exactly the time Horizons is asked for.
    let now = Utc::now().trunc_subsecs(0);
    let elapsed_days = ephemeris.ephemeris.elapsed_days_at(now);
    let utc_timestamp = now.format("%Y-%m-%d %H:%M:%S").to_string();
    let target_count = BODIES
        .iter()
        .filter(|spec| !horizons_sync_skips_target(spec.spice_target))
        .count();

    let mut targets = Vec::new();
    let mut initial_failures = Vec::new();

    for (index, spec) in BODIES.iter().enumerate() {
        if horizons_sync_skips_target(spec.spice_target) {
            continue;
        }

        let Some(command) = horizons_command_for_target(spec.spice_target) else {
            initial_failures.push(format!(
                "{}: no Horizons command mapping",
                spec.display_name
            ));
            continue;
        };

        let spice_au = ephemeris
            .ephemeris
            .position_au(spec.spice_target, elapsed_days);
        targets.push(HorizonsTargetSample {
            index,
            display_name: spec.display_name,
            command,
            spice_au,
        });
    }

    horizons_sync.status_line = format!(
        "Horizons sync in progress: {}/{} queued @ {utc_timestamp} UTC",
        targets.len(),
        target_count
    );
    horizons_sync.failures.clear();

    let input = HorizonsSyncTaskInput {
        utc_timestamp,
        target_count,
        targets,
        initial_failures,
    };

    let task_pool = AsyncComputeTaskPool::get();
    horizons_sync.task = Some(task_pool.spawn(async move { run_horizons_sync_task(input) }));
}

fn apply_horizons_sync_result(
    horizons_sync: &mut HorizonsSyncState,
    result: HorizonsSyncResult,
    now_seconds: f64,
) {
    let HorizonsSyncResult {
        enabled,
        status_line,
        failures,
        per_body_au_offset,
    } = result;

    horizons_sync.enabled = enabled;
    horizons_sync.status_line = status_line;
    horizons_sync.failures = failures;
    horizons_sync.per_body_au_offset = per_body_au_offset;

    if enabled {
        horizons_sync.retry_attempt = 0;
        horizons_sync.next_retry_deadline_seconds = None;
        return;
    }

    if horizons_sync.retry_attempt >= HORIZONS_RETRY_MAX_ATTEMPTS {
        horizons_sync.next_retry_deadline_seconds = None;
        horizons_sync.status_line = format!(
            "{} | retries exhausted ({HORIZONS_RETRY_MAX_ATTEMPTS} attempts)",
            horizons_sync.status_line
        );
        return;
    }

    let delay_seconds = compute_retry_delay_seconds(horizons_sync.retry_attempt);
    horizons_sync.retry_attempt += 1;
    horizons_sync.next_retry_deadline_seconds = Some(now_seconds + delay_seconds);
    horizons_sync.status_line = format!(
        "{} | retrying in {:.1}s ({}/{})",
        horizons_sync.status_line,
        delay_seconds,
        horizons_sync.retry_attempt,
        HORIZONS_RETRY_MAX_ATTEMPTS
    );
}

fn compute_retry_delay_seconds(retry_attempt: u32) -> f64 {
    let delay = HORIZONS_RETRY_BASE_DELAY_SECS * 2_f64.powi(retry_attempt as i32);
    delay.min(HORIZONS_RETRY_MAX_DELAY_SECS)
}

fn should_trigger_scheduled_retry(horizons_sync: &HorizonsSyncState, now_seconds: f64) -> bool {
    matches!(
        horizons_sync.next_retry_deadline_seconds,
        Some(deadline) if now_seconds >= deadline
    )
}

pub(super) fn refresh_texture_status(
    asset_server: Res<AssetServer>,
    texture_registry: Option<Res<PlanetTextureRegistry>>,
    mut texture_status: ResMut<TextureStatus>,
) {
    let Some(texture_registry) = texture_registry else {
        return;
    };

    if texture_registry.entries.is_empty() {
        texture_status.summary = "Textures: 0/0 loaded".to_string();
        texture_status.failed.clear();
        return;
    }

    let mut loaded = 0usize;
    let mut failed = Vec::new();

    for entry in &texture_registry.entries {
        match asset_server.load_state(entry.handle.id()) {
            bevy::asset::LoadState::Loaded => loaded += 1,
            bevy::asset::LoadState::Failed(error) => {
                failed.push(format!("{} ({}): {}", entry.body_name, entry.path, error))
            }
            bevy::asset::LoadState::Loading | bevy::asset::LoadState::NotLoaded => {}
        }
    }

    let new_summary = format!(
        "Textures: {loaded}/{} loaded",
        texture_registry.entries.len()
    );

    if new_summary != texture_status.summary || failed != texture_status.failed {
        info!("{new_summary}");
        for line in &failed {
            warn!("Texture load failed: {line}");
        }
    }

    texture_status.summary = new_summary;
    texture_status.failed = failed;
}

fn run_horizons_sync_task(input: HorizonsSyncTaskInput) -> HorizonsSyncResult {
    let mut failures = input.initial_failures;
    let mut per_body_au_offset = vec![DVec3::ZERO; BODIES.len()];
    let mut validated_count = 0usize;
    let mut max_delta_km = 0.0_f64;
    let mut max_delta_body = "N/A";

    let commands: Vec<_> = input.targets.iter().map(|target| target.command).collect();
    let positions =
        fetch_horizons_positions_au(&commands, &input.utc_timestamp).unwrap_or_else(|err| {
            failures.push(err);
            Vec::new()
        });

    for (target, position) in input.targets.iter().zip(positions) {
        match position {
            Ok(horizons_au) => {
                let dx = horizons_au[0] - target.spice_au[0];
                let dy = horizons_au[1] - target.spice_au[1];
                let dz = horizons_au[2] - target.spice_au[2];

                let delta_km = (dx * dx + dy * dy + dz * dz).sqrt() * KM_PER_AU;
                if delta_km > max_delta_km {
                    max_delta_km = delta_km;
                    max_delta_body = target.display_name;
                }

                per_body_au_offset[target.index] = eclipj2000_to_scene([dx, dy, dz], 1.0);
                validated_count += 1;
            }
            Err(err) => {
                failures.push(format!("{}: {err}", target.display_name));
            }
        }
    }

    let enabled = validated_count > 0;
    let status_line = if enabled {
        if failures.is_empty() {
            format!(
                "Horizons sync active: {validated_count}/{} validated @ {} UTC (max Δ {:.0} km: {max_delta_body})",
                input.target_count, input.utc_timestamp, max_delta_km
            )
        } else {
            format!(
                "Horizons sync partial: {validated_count}/{} validated @ {} UTC ({} failed, max Δ {:.0} km: {max_delta_body})",
                input.target_count,
                input.utc_timestamp,
                failures.len(),
                max_delta_km
            )
        }
    } else {
        format!(
            "Horizons sync unavailable @ {} UTC: {}",
            input.utc_timestamp,
            failures
                .first()
                .cloned()
                .unwrap_or_else(|| "no targets validated".to_string())
        )
    };

    HorizonsSyncResult {
        enabled,
        status_line,
        failures,
        per_body_au_offset,
    }
}

pub(super) fn set_window_icon(
    _marker: bevy::ecs::system::NonSendMarker,
    windows: Query<Entity, With<Window>>,
    mut done: Local<bool>,
) {
    if *done {
        return;
    }
    let Ok(window_entity) = windows.single() else {
        return;
    };
    let mut applied = false;
    bevy::winit::WINIT_WINDOWS.with_borrow(|winit_windows| {
        let Some(winit_window) = winit_windows.get_window(window_entity) else {
            return;
        };
        let Some(small) = decode_icon(ICON_PNG_SMALL) else {
            return;
        };
        match winit::window::Icon::from_rgba(small.0, small.1, small.2) {
            Ok(icon) => winit_window.set_window_icon(Some(icon)),
            Err(err) => warn!("Failed to create window icon: {err}"),
        }
        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::WindowExtWindows;
            if let Some(large) = decode_icon(ICON_PNG_LARGE) {
                match winit::window::Icon::from_rgba(large.0, large.1, large.2) {
                    Ok(icon) => winit_window.set_taskbar_icon(Some(icon)),
                    Err(err) => warn!("Failed to create taskbar icon: {err}"),
                }
            }
        }
        applied = true;
    });
    if applied {
        *done = true;
    }
}

fn decode_icon(bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    match image::load_from_memory(bytes) {
        Ok(img) => {
            let rgba = img.into_rgba8();
            let (w, h) = rgba.dimensions();
            Some((rgba.into_raw(), w, h))
        }
        Err(err) => {
            warn!("Failed to decode window icon: {err}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_retry_delay_seconds_uses_exponential_backoff_with_cap() {
        assert_eq!(compute_retry_delay_seconds(0), 1.0);
        assert_eq!(compute_retry_delay_seconds(1), 2.0);
        assert_eq!(compute_retry_delay_seconds(2), 4.0);
        assert_eq!(
            compute_retry_delay_seconds(10),
            HORIZONS_RETRY_MAX_DELAY_SECS
        );
    }

    #[test]
    fn apply_horizons_sync_result_success_resets_retry_state() {
        let mut state = HorizonsSyncState::new(3);
        state.retry_attempt = 3;
        state.next_retry_deadline_seconds = Some(999.0);

        apply_horizons_sync_result(
            &mut state,
            HorizonsSyncResult {
                enabled: true,
                status_line: "ok".to_string(),
                failures: Vec::new(),
                per_body_au_offset: vec![DVec3::ZERO; 3],
            },
            100.0,
        );

        assert!(state.enabled);
        assert_eq!(state.retry_attempt, 0);
        assert!(state.next_retry_deadline_seconds.is_none());
    }

    #[test]
    fn apply_horizons_sync_result_failure_schedules_retry() {
        let mut state = HorizonsSyncState::new(2);

        apply_horizons_sync_result(
            &mut state,
            HorizonsSyncResult {
                enabled: false,
                status_line: "unavailable".to_string(),
                failures: vec!["earth failed".to_string()],
                per_body_au_offset: vec![DVec3::ZERO; 2],
            },
            10.0,
        );

        assert!(!state.enabled);
        assert_eq!(state.retry_attempt, 1);
        assert_eq!(state.next_retry_deadline_seconds, Some(11.0));
        assert!(state.status_line.contains("retrying in"));
    }

    #[test]
    fn apply_horizons_sync_result_failure_stops_after_max_attempts() {
        let mut state = HorizonsSyncState::new(1);
        state.retry_attempt = HORIZONS_RETRY_MAX_ATTEMPTS;

        apply_horizons_sync_result(
            &mut state,
            HorizonsSyncResult {
                enabled: false,
                status_line: "still unavailable".to_string(),
                failures: vec!["request failed".to_string()],
                per_body_au_offset: vec![DVec3::ZERO; 1],
            },
            20.0,
        );

        assert_eq!(state.retry_attempt, HORIZONS_RETRY_MAX_ATTEMPTS);
        assert!(state.next_retry_deadline_seconds.is_none());
        assert!(state.status_line.contains("retries exhausted"));
    }

    #[test]
    fn should_trigger_scheduled_retry_when_deadline_passed() {
        let mut state = HorizonsSyncState::new(1);
        state.next_retry_deadline_seconds = Some(5.0);
        assert!(!should_trigger_scheduled_retry(&state, 4.9));
        assert!(should_trigger_scheduled_retry(&state, 5.0));
    }

    #[test]
    fn every_synced_body_has_a_horizons_command() {
        for spec in &BODIES {
            assert!(
                horizons_sync_skips_target(spec.spice_target)
                    || horizons_command_for_target(spec.spice_target).is_some(),
                "{} has no Horizons command",
                spec.display_name
            );
        }
    }

    #[test]
    fn run_horizons_sync_task_reports_unavailable_when_no_targets_validate() {
        let result = run_horizons_sync_task(HorizonsSyncTaskInput {
            utc_timestamp: "2026-04-18 12:00:00".to_string(),
            target_count: 1,
            targets: Vec::new(),
            initial_failures: vec!["Earth: no mapping".to_string()],
        });

        assert!(!result.enabled);
        assert!(result.status_line.contains("unavailable"));
        assert_eq!(result.failures[0], "Earth: no mapping");
    }
}
