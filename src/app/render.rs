use super::asteroids::AsteroidOrbit;
use super::camera::view_focus_distance;
use super::materials::{PlanetAtmosphereMaterial, PlanetRingMaterial, ScatteringMaterial};
use super::types::{
    AU_TO_SCENE_UNITS, AppStatus, BODIES, BodyLayer, BodyRuntime, BodyTrails, CameraMode,
    EphemerisResource, LayerKind, LightingRig, MAX_FRAME_RATE, MainCamera, OrbitCameraState,
    RenderOrigin, RenderSettings, SIDE_PANEL_WIDTH_PX, SUNLIGHT_LUX, SimulationState,
    StarsBackdrop, TRAIL_MAX_POINTS, WorldPosition,
};
use super::util::{eclipj2000_to_scene, format_simulation_speed};
use crate::ephemeris::{OsculatingOrbit, heliocentric_orbit};
use bevy::camera::Viewport;
use bevy::light::cascade::Cascade;
use bevy::light::{
    CascadeShadowConfig, CascadeShadowConfigBuilder, Cascades, DirectionalLightShadowMap,
};
use bevy::math::proj;
use bevy::math::{Affine3A, DQuat, DVec3, Vec3A};
use bevy::pbr::{ContactShadows, ScreenSpaceAmbientOcclusion};
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use std::f64::consts::PI;
use std::time::{Duration, Instant};

pub(super) fn apply_lighting_preset(
    lighting_rig: Res<LightingRig>,
    orbit_camera: Res<OrbitCameraState>,
    mut ambient: ResMut<GlobalAmbientLight>,
    mut point_lights: Query<&mut PointLight>,
    mut directional_lights: Query<&mut DirectionalLight>,
    mut transforms: Query<&mut Transform>,
) {
    let Ok(mut solar_key) = point_lights.get_mut(lighting_rig.solar_key) else {
        return;
    };
    let Ok(mut sky_fill) = directional_lights.get_mut(lighting_rig.sky_fill) else {
        return;
    };

    // The Sun's primary illumination is delivered by `sky_fill` as a
    // DirectionalLight (no inverse-square falloff), so every planet
    // receives equal sunlight regardless of its distance from origin.
    // Each frame the light direction is updated to point from the Sun
    // toward whatever the camera is focused on, keeping the lit
    // hemisphere of the inspected body correctly oriented.
    // Aim the sun toward whatever the viewer is focused on: the orbit target,
    // or the free camera's own position (so the camera-facing hemisphere of
    // nearby bodies stays lit while flying around).
    let focus = match orbit_camera.mode {
        CameraMode::Orbit => orbit_camera.target,
        CameraMode::Free => orbit_camera.free_position,
    };
    let focus = focus.as_vec3();
    let sun_dir = if focus.length_squared() > 1e-4 {
        focus.normalize()
    } else {
        Vec3::new(1.0, -0.05, 0.0).normalize()
    };
    if let Ok(mut transform) = transforms.get_mut(lighting_rig.sky_fill) {
        *transform = Transform::IDENTITY.looking_to(sun_dir, Vec3::Y);
    }

    sky_fill.illuminance = SUNLIGHT_LUX;
    sky_fill.color = Color::srgb(1.0, 0.97, 0.9);
    sky_fill.shadow_maps_enabled = true;

    // Point light at the Sun is kept dim — its only role is to add a
    // small amount of inner-system specular detail and bloom near the
    // Sun itself. The directional light handles the actual planet shading.
    solar_key.intensity = 80_000_000.0;
    solar_key.color = Color::srgb(1.0, 0.97, 0.9);
    solar_key.shadow_maps_enabled = false;

    ambient.brightness = 0.25;
}

/// Bevy's default first shadow cascade ends this far from the camera. Its
/// world-unit defaults for shadow cascades, depth bias, SSAO and contact
/// shadows are all tuned for a view at roughly this scale.
const DEFAULT_FIRST_CASCADE_FAR_BOUND: f32 = 10.0;

/// The first (sharpest) shadow cascade reaches this multiple of the focus
/// distance, so it covers the inspected body and whatever casts onto it.
const FIRST_CASCADE_FOCUS_MULTIPLE: f32 = 1.5;

/// Factor by which Bevy's world-unit defaults are scaled for a viewer
/// `focus_distance` from their subject.
fn view_effect_scale(focus_distance: f32) -> f32 {
    focus_distance * FIRST_CASCADE_FOCUS_MULTIPLE / DEFAULT_FIRST_CASCADE_FAR_BOUND
}

/// Bevy's default near plane, kept for any view farther out than
/// `DEFAULT_NEAR_PLANE / NEAR_PLANE_FOCUS_FRACTION`.
const DEFAULT_NEAR_PLANE: f32 = 0.1;
/// Fraction of the focus distance the near plane sits at in close-ups. The
/// orbit camera stops at `camera::ORBIT_MIN_RADIUS_MULTIPLE` (1.2) body radii,
/// so the surface is at least 1/6 of the focus distance away, far beyond this.
const NEAR_PLANE_FOCUS_FRACTION: f32 = 0.01;

/// Near-plane distance for a viewer `focus_distance` from their subject.
/// Bevy's fixed 0.1 is wider than Mercury (radius 0.06), so a close zoom cut
/// the near side off the globe; the projection is infinite reverse-Z, so a
/// small near plane costs no depth precision worth noticing.
fn near_plane_for_focus(focus_distance: f32) -> f32 {
    (focus_distance * NEAR_PLANE_FOCUS_FRACTION).clamp(1e-5, DEFAULT_NEAR_PLANE)
}

/// Scales the sun's shadow cascades and depth bias, SSAO radius and thickness, and
/// contact-shadow ray length with the camera's focus distance, and pulls the
/// near plane in for close-ups.
///
/// Bevy's defaults are fixed world-unit values tuned for a ~10-unit view, but
/// here the view spans from Voyager close-ups (~0.036 units per metre, so the
/// default 0.02 depth bias alone is ~56 cm on the model) to the whole solar
/// system. Scaling the entire default set uniformly keeps its tuned ratios —
/// e.g. depth bias ≈ 3 shadow-map texels — at every zoom level, and puts the
/// sharpest cascade's texels where the viewer is actually looking.
pub(super) fn scale_view_dependent_effects(
    lighting_rig: Res<LightingRig>,
    orbit_camera: Res<OrbitCameraState>,
    body_runtime: Res<BodyRuntime>,
    mut lights: Query<(&mut DirectionalLight, &mut CascadeShadowConfig)>,
    mut cameras: Query<
        (
            // Absent while the raytracing experiment lights the scene.
            Option<&mut ScreenSpaceAmbientOcclusion>,
            &mut ContactShadows,
            &mut Projection,
        ),
        With<MainCamera>,
    >,
) {
    let focus_distance = view_focus_distance(&orbit_camera, &body_runtime);
    let scale = view_effect_scale(focus_distance);
    if !scale.is_finite() || scale <= 0.0 {
        return;
    }

    // Compare before writing: a write marks the component changed, and the
    // focus distance is often static between frames.
    if let Ok((mut light, mut cascades)) = lights.get_mut(lighting_rig.sky_fill) {
        let depth_bias = DirectionalLight::DEFAULT_SHADOW_DEPTH_BIAS * scale;
        if light.shadow_depth_bias != depth_bias {
            light.shadow_depth_bias = depth_bias;
        }
        let defaults = CascadeShadowConfigBuilder::default();
        let scaled: CascadeShadowConfig = CascadeShadowConfigBuilder {
            minimum_distance: defaults.minimum_distance * scale,
            maximum_distance: defaults.maximum_distance * scale,
            first_cascade_far_bound: defaults.first_cascade_far_bound * scale,
            ..defaults
        }
        .into();
        if cascades.bounds != scaled.bounds || cascades.minimum_distance != scaled.minimum_distance
        {
            *cascades = scaled;
        }
    }

    for (ssao, mut contact_shadows, mut projection) in &mut cameras {
        if let Projection::Perspective(perspective) = projection.as_ref() {
            let near = near_plane_for_focus(focus_distance);
            if perspective.near != near
                && let Projection::Perspective(perspective) = projection.as_mut()
            {
                perspective.near = near;
            }
        }
        let defaults = ScreenSpaceAmbientOcclusion::default();
        let (radius, thickness) = (
            defaults.radius * scale,
            defaults.constant_object_thickness * scale,
        );
        if let Some(mut ssao) = ssao
            && (ssao.radius != radius || ssao.constant_object_thickness != thickness)
        {
            ssao.radius = radius;
            ssao.constant_object_thickness = thickness;
        }
        let defaults = ContactShadows::default();
        let (contact_thickness, contact_length) =
            (defaults.thickness * scale, defaults.length * scale);
        if contact_shadows.thickness != contact_thickness
            || contact_shadows.length != contact_length
        {
            contact_shadows.thickness = contact_thickness;
            contact_shadows.length = contact_length;
        }
    }
}

/// Refits the main camera's shadow cascades, replacing the ones Bevy has just built.
///
/// Bevy rounds each cascade's width up to a whole world unit, about 600 000 km here,
/// so shadows on a true-scale moon got a few texels. It also snaps the shadow-map
/// grid to the render origin, which moves with the camera, so shadow edges shimmered.
/// These cascades have no minimum width, and their grid is fixed relative to the Sun.
pub(super) fn fit_shadow_cascades(
    shadow_map: Res<DirectionalLightShadowMap>,
    render_origin: Res<RenderOrigin>,
    camera: Single<(Entity, &GlobalTransform, &Projection), With<MainCamera>>,
    mut lights: Query<(&GlobalTransform, &CascadeShadowConfig, &mut Cascades)>,
) {
    let (camera, world_from_camera, projection) = *camera;
    for (light, config, mut cascades) in &mut lights {
        let Some(cascades) = cascades.cascades.get_mut(&camera) else {
            continue;
        };
        let world_from_light = light.rotation();
        let light_from_world = world_from_light.inverse();
        let light_from_camera = Affine3A::from_quat(light_from_world) * world_from_camera.affine();
        let origin = light_from_world.as_dquat().normalize() * render_origin.0;

        let mut near = config.minimum_distance;
        for (cascade, &far) in cascades.iter_mut().zip(&config.bounds) {
            let corners = projection.get_frustum_corners(-near, -far);
            near = far * (1.0 - config.overlap_proportion);

            // The slice's longest diagonal, so that turning the camera does not
            // resize the cascade.
            let diameter = corners[0]
                .distance(corners[6])
                .max(corners[4].distance(corners[6]));
            let texel_size = diameter / shadow_map.size as f32;
            let corners = corners.map(|corner| light_from_camera.transform_point3a(corner));
            let min = corners.into_iter().reduce(Vec3A::min).unwrap_or_default();
            let max = corners.into_iter().reduce(Vec3A::max).unwrap_or_default();

            // Whole texels from the Sun, in f64, then back to render space.
            let snap = |centre: f32, origin: f64| {
                let texel = f64::from(texel_size);
                (((f64::from(centre) + origin) / texel).round() * texel - origin) as f32
            };
            let near_centre = Vec3::new(
                snap(0.5 * (min.x + max.x), origin.x),
                snap(0.5 * (min.y + max.y), origin.y),
                max.z,
            );
            let half = 0.5 * diameter;
            // Near and far are swapped for reverse Z.
            let clip_from_cascade =
                proj::orthographic(-half, half, -half, half, max.z - min.z, 0.0);
            *cascade = Cascade {
                world_from_cascade: Mat4::from_rotation_translation(
                    world_from_light,
                    world_from_light * near_centre,
                ),
                clip_from_cascade,
                clip_from_world: clip_from_cascade
                    * Mat4::from_rotation_translation(light_from_world, -near_centre),
                texel_size,
            };
        }
    }
}

/// Shows or hides what the panel's Display toggles cover. Cloud shells have no
/// toggle, and Earth's stays hidden until it has a map, so they are left alone.
#[allow(clippy::type_complexity)]
pub(super) fn sync_visibility_toggles(
    settings: Res<RenderSettings>,
    mut query: Query<(
        &mut Visibility,
        AnyOf<(&BodyLayer, &StarsBackdrop, &AsteroidOrbit)>,
    )>,
) {
    for (mut visibility, (layer, stars, _asteroid)) in &mut query {
        let enabled = match layer.map(|layer| layer.kind) {
            Some(LayerKind::Atmosphere) => settings.atmosphere_enabled,
            Some(LayerKind::Rings) => settings.rings_enabled,
            Some(LayerKind::Clouds) => continue,
            None if stars.is_some() => settings.stars_enabled,
            None => settings.asteroids_enabled,
        };
        // Writes only on change, so an untouched toggle does not mark every
        // layer changed each frame.
        visibility.set_if_neq(if enabled {
            Visibility::Visible
        } else {
            Visibility::Hidden
        });
    }
}

/// Floating origin, final step: turns every `WorldPosition` into a
/// render-space translation relative to `RenderOrigin` (at or near the camera). The
/// subtraction happens in f64, so only the small camera-relative offset is
/// ever rounded to f32 — Voyager's model keeps sub-millimetre vertex
/// precision ~170 AU out instead of snapping to an ~11 cm grid.
///
/// Runs in `PostUpdate` ahead of transform propagation, so it sees the final
/// world positions and origin of the frame whatever order `Update` ran in.
/// The sky sphere carries no `WorldPosition`: left at the render origin it
/// stays centred on the camera like a skybox, wherever the camera goes (to
/// within `camera::HELD_ORIGIN_MAX_LAG` while the origin is held).
pub(super) fn apply_render_origin(
    render_origin: Res<RenderOrigin>,
    mut query: Query<(&WorldPosition, &mut Transform)>,
) {
    for (world_position, mut transform) in &mut query {
        transform.translation = render_space(world_position.0, render_origin.0);
    }
}

/// `world` relative to the floating origin, rounded to f32 only after the
/// subtraction.
fn render_space(world: DVec3, origin: DVec3) -> Vec3 {
    (world - origin).as_vec3()
}

/// The custom atmosphere and ring shaders light from the Sun, which sits at
/// the world origin — at `-RenderOrigin` in render space. Push that position
/// into their `sun_position` uniforms whenever the origin moves.
pub(super) fn sync_shader_sun_positions(
    render_origin: Res<RenderOrigin>,
    mut atmosphere_materials: ResMut<Assets<PlanetAtmosphereMaterial>>,
    mut ring_materials: ResMut<Assets<PlanetRingMaterial>>,
    mut scattering_materials: ResMut<Assets<ScatteringMaterial>>,
) {
    let sun = render_space(DVec3::ZERO, render_origin.0).extend(0.0);
    // Check before taking `&mut`: a mutable access re-uploads the material.
    let stale_atmospheres: Vec<_> = atmosphere_materials
        .iter()
        .filter(|(_, material)| material.sun_position != sun)
        .map(|(id, _)| id)
        .collect();
    for id in stale_atmospheres {
        if let Some(mut material) = atmosphere_materials.get_mut(id) {
            material.sun_position = sun;
        }
    }
    let stale_rings: Vec<_> = ring_materials
        .iter()
        .filter(|(_, material)| material.sun_position != sun)
        .map(|(id, _)| id)
        .collect();
    for id in stale_rings {
        if let Some(mut material) = ring_materials.get_mut(id) {
            material.sun_position = sun;
        }
    }
    let stale_scattering: Vec<_> = scattering_materials
        .iter()
        .filter(|(_, material)| material.sun.truncate() != sun.truncate())
        .map(|(id, _)| id)
        .collect();
    for id in stale_scattering {
        if let Some(mut material) = scattering_materials.get_mut(id) {
            material.sun = sun.truncate().extend(material.sun.w);
        }
    }
}

pub(super) fn record_body_trails(
    simulation_state: Res<SimulationState>,
    render_settings: Res<RenderSettings>,
    body_runtime: Res<BodyRuntime>,
    mut trails: ResMut<BodyTrails>,
) {
    if !render_settings.trails_enabled || simulation_state.paused {
        return;
    }

    for (index, position) in body_runtime.positions.iter().enumerate() {
        let Some(trail) = trails.points.get_mut(index) else {
            continue;
        };
        let sample = *position;
        // Skip duplicates (avoids zero-length trail segments when camera is idle).
        if trail
            .back()
            .is_some_and(|last| last.distance_squared(sample) < 1e-6)
        {
            continue;
        }
        trail.push_back(sample);
        while trail.len() > TRAIL_MAX_POINTS {
            trail.pop_front();
        }
    }
}

pub(super) fn draw_body_trails(
    render_settings: Res<RenderSettings>,
    trails: Res<BodyTrails>,
    render_origin: Res<RenderOrigin>,
    mut gizmos: Gizmos,
) {
    if !render_settings.trails_enabled {
        return;
    }

    for (index, trail) in trails.points.iter().enumerate() {
        if trail.len() < 2 {
            continue;
        }
        let Some(spec) = BODIES.get(index) else {
            continue;
        };
        let base = Color::srgba(spec.color[0], spec.color[1], spec.color[2], 0.9);
        gizmos.linestrip(
            trail
                .iter()
                .map(|&point| render_space(point, render_origin.0)),
            base,
        );
    }
}

/// Points along each orbit ring. Pluto's ellipse (e 0.25) needs the most to
/// stay smooth near perihelion; the cost is one Kepler solve per point.
const ORBIT_PATH_SEGMENTS: u32 = 192;

/// Points along `orbit`, turned and scaled about the Sun so that the ring passes
/// through `body`. The ellipse comes from the analytic elements, but the body may
/// come from the kernel, ~0.3 deg away (Pluto up to ~1 deg): dozens of radii.
///
/// The middle point sits on the body, because a chord between two others passes up
/// to ~1 unit inside Neptune's ellipse. The points crowd towards it: Bevy's line
/// shader drops a segment that runs behind the camera when less than 0.05 % of it is
/// in front, as with evenly spaced points (~300 units apart) beside Pluto.
fn orbit_ring(orbit: &OsculatingOrbit, body: DVec3) -> impl Iterator<Item = DVec3> {
    let point = |turn: f64| {
        eclipj2000_to_scene(
            orbit.position_at_mean_anomaly_au(orbit.mean_anomaly + turn),
            AU_TO_SCENE_UNITS,
        )
    };
    let start = point(0.0);
    let rotation = DQuat::from_rotation_arc(start.normalize(), body.normalize());
    let scale = body.length() / start.length();
    (0..=ORBIT_PATH_SEGMENTS).map(move |i| {
        let along = 2.0 * f64::from(i) / f64::from(ORBIT_PATH_SEGMENTS) - 1.0;
        rotation * point(PI * along * along.abs().powf(1.5)) * scale
    })
}

/// Draws each heliocentric body's orbit as the ellipse its own elements
/// describe on the current date (`ephemeris::heliocentric_orbit`), fitted to
/// where the body is drawn: Pluto's 17 deg tilt and 0.25 eccentricity take it
/// ~10 AU off the flat circle of its semi-major axis.
pub(super) fn draw_orbit_paths(
    render_settings: Res<RenderSettings>,
    simulation_state: Res<SimulationState>,
    ephemeris: NonSend<EphemerisResource>,
    body_runtime: Res<BodyRuntime>,
    render_origin: Res<RenderOrigin>,
    mut gizmos: Gizmos,
) {
    if !render_settings.orbits_enabled {
        return;
    }
    let unix_days = ephemeris
        .ephemeris
        .unix_days_at(simulation_state.elapsed_simulation_days);
    for (index, spec) in BODIES.iter().enumerate() {
        let Some(orbit) = heliocentric_orbit(spec.spice_target, unix_days) else {
            continue;
        };
        let is_selected = simulation_state.selected_body_index == Some(index);
        let alpha = if is_selected { 0.55 } else { 0.12 };
        let color = Color::srgba(spec.color[0], spec.color[1], spec.color[2], alpha);
        // Feed the ring points straight into the gizmo iterator instead of
        // collecting into a per-frame Vec for every body.
        gizmos.linestrip(
            orbit_ring(&orbit, body_runtime.positions[index])
                .map(|point| render_space(point, render_origin.0)),
            color,
        );
    }
}

/// Restricts the 3D view to the window area right of the side panel, so the
/// camera's subject is centred in what is visible instead of sitting left of
/// centre, partly behind the panel. The panel is opaque and drawn by its own
/// camera (`setup.rs:setup_scene`), so nothing shows through where this one
/// no longer renders.
pub(super) fn fit_viewport_beside_panel(
    windows: Query<&Window, With<PrimaryWindow>>,
    mut cameras: Query<&mut Camera, With<MainCamera>>,
) {
    let Ok(window) = windows.single() else {
        return;
    };
    let panel = (SIDE_PANEL_WIDTH_PX * window.scale_factor()).round() as u32;
    let size = window.physical_size();
    // Minimised, or narrower than the panel: there is no area to fit.
    if size.x <= panel || size.y == 0 {
        return;
    }
    let (position, size) = (UVec2::new(panel, 0), UVec2::new(size.x - panel, size.y));
    for mut camera in &mut cameras {
        // Compare before writing: a write marks the camera changed.
        let current = camera
            .viewport
            .as_ref()
            .map(|viewport| (viewport.physical_position, viewport.physical_size));
        if current != Some((position, size)) {
            camera.viewport = Some(Viewport {
                physical_position: position,
                physical_size: size,
                ..default()
            });
        }
    }
}

pub(super) fn update_window_title(
    app_status: Res<AppStatus>,
    simulation_state: Res<SimulationState>,
    orbit_camera: Res<OrbitCameraState>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
) {
    let Ok(mut window) = windows.single_mut() else {
        return;
    };

    let mode = if app_status.spice_enabled {
        "SPICE"
    } else {
        "Fallback"
    };

    let camera_label = match orbit_camera.mode {
        CameraMode::Orbit => "",
        CameraMode::Free => " | Free cam",
    };

    let selection_label = simulation_state
        .selected_body_index
        .map(|idx| format!(" | Selected: {}", BODIES[idx].display_name))
        .unwrap_or_default();

    window.title = format!(
        "Solar Navigator [{mode}] | Speed: {}{camera_label}{selection_label}",
        format_simulation_speed(simulation_state.simulation_rate),
    );
}

/// Sleeps out the rest of the frame so the app never renders faster than
/// `MAX_FRAME_RATE`. Runs last in the main schedule; with pipelined rendering
/// the render world can't get ahead of the main world, so this paces the GPU too.
pub(super) fn cap_frame_rate(mut next_frame: Local<Option<Instant>>) {
    let now = Instant::now();
    let (sleep, next) = frame_pacing(
        now,
        *next_frame,
        Duration::from_secs_f64(1.0 / MAX_FRAME_RATE),
    );
    if let Some(sleep) = sleep {
        std::thread::sleep(sleep);
    }
    *next_frame = Some(next);
}

/// How long to sleep now, and when the following frame is due. Deadlines
/// advance by whole frame periods so pacing doesn't drift; a frame that
/// overran its deadline resets the schedule instead of trying to catch up.
fn frame_pacing(
    now: Instant,
    deadline: Option<Instant>,
    period: Duration,
) -> (Option<Duration>, Instant) {
    match deadline {
        Some(deadline) if deadline > now => (Some(deadline - now), deadline + period),
        _ => (None, now + period),
    }
}

#[cfg(test)]
mod tests {
    use super::super::types::HoldRenderOrigin;
    use super::super::types::drawn_size_factor;
    use super::*;

    #[test]
    fn frame_pacing_sleeps_until_deadline_and_advances_by_one_period() {
        let now = Instant::now();
        let period = Duration::from_millis(16);
        let deadline = now + Duration::from_millis(5);
        let (sleep, next) = frame_pacing(now, Some(deadline), period);
        assert_eq!(sleep, Some(Duration::from_millis(5)));
        assert_eq!(next, deadline + period);
    }

    #[test]
    fn frame_pacing_resets_after_an_overrun_or_on_the_first_frame() {
        let now = Instant::now();
        let period = Duration::from_millis(16);
        for deadline in [None, Some(now), Some(now - Duration::from_millis(40))] {
            let (sleep, next) = frame_pacing(now, deadline, period);
            assert_eq!(sleep, None);
            assert_eq!(next, now + period);
        }
    }

    #[test]
    fn render_space_keeps_precision_far_from_the_sun() {
        // A vertex 1 mm (in model metres, at Voyager's ~0.036 units/m scale)
        // from a camera ~170 AU out. In plain f32 world space both would snap
        // to the same 0.004-unit grid point; relative to the origin the offset
        // survives intact.
        let origin = DVec3::new(42_500.0, -1_234.5, 7_777.25);
        let offset = DVec3::new(0.000_036, 0.0, -0.000_036);

        let rendered = render_space(origin + offset, origin);

        assert!((rendered.as_dvec3() - offset).length() < 1e-9);
        assert_eq!(
            (origin + offset).as_vec3(),
            origin.as_vec3(),
            "test premise: f32 world coordinates cannot resolve the offset"
        );
    }

    #[test]
    fn view_effect_scale_matches_bevy_defaults_at_their_reference_view() {
        // A view whose first cascade lands on Bevy's default bound keeps
        // Bevy's defaults unchanged.
        let reference_focus = DEFAULT_FIRST_CASCADE_FAR_BOUND / FIRST_CASCADE_FOCUS_MULTIPLE;
        assert!((view_effect_scale(reference_focus) - 1.0).abs() < 1e-6);
        assert_eq!(
            CascadeShadowConfigBuilder::default().first_cascade_far_bound,
            DEFAULT_FIRST_CASCADE_FAR_BOUND,
            "Bevy's default first cascade bound moved; retune the reference"
        );
    }

    #[test]
    fn near_plane_stays_in_front_of_the_closest_orbit() {
        assert_eq!(
            PerspectiveProjection::default().near,
            DEFAULT_NEAR_PLANE,
            "Bevy's default near plane moved; retune DEFAULT_NEAR_PLANE"
        );
        // Far views keep Bevy's default.
        assert_eq!(near_plane_for_focus(188.3), DEFAULT_NEAR_PLANE);
        // At the orbit camera's closest approach the surface must lie beyond
        // the near plane, or the front of the globe is clipped away.
        for true_scale in [false, true] {
            for body in &BODIES {
                let radius = body.visual_radius * drawn_size_factor(body, true_scale);
                let closest = radius * super::super::camera::ORBIT_MIN_RADIUS_MULTIPLE;
                let surface_gap = closest - radius;
                assert!(
                    near_plane_for_focus(closest) < surface_gap,
                    "{} would be clipped at its closest zoom (true scale: {true_scale})",
                    body.display_name
                );
            }
        }
    }

    #[test]
    fn view_effect_scale_is_proportional_to_focus_distance() {
        assert!((view_effect_scale(0.6) / view_effect_scale(6.0) - 0.1).abs() < 1e-6);
    }

    /// Light direction for the shadow tests: no axis lines up with the world's.
    fn slanted_light() -> Transform {
        Transform::IDENTITY.looking_to(Vec3::new(0.6, -0.1, 0.5), Vec3::Y)
    }

    /// The real camera, effect-scaling and shadow cascade systems, without a GPU,
    /// for an orbit camera `distance` from `target`.
    fn view_app(target: DVec3, distance: f32) -> App {
        use super::super::camera::update_camera_transform;
        use bevy::light::cascade::build_directional_light_cascades;

        let mut app = App::new();
        app.add_plugins(TransformPlugin)
            .init_resource::<DirectionalLightShadowMap>()
            .init_resource::<RenderOrigin>()
            .init_resource::<HoldRenderOrigin>()
            .insert_resource(BodyRuntime {
                positions: Vec::new(),
            })
            .insert_resource(OrbitCameraState {
                mode: CameraMode::Orbit,
                yaw: 0.4,
                pitch: 0.3,
                distance,
                target,
                pan_offset: DVec3::ZERO,
                free_position: DVec3::ZERO,
                free_yaw: 0.0,
                free_pitch: 0.0,
            })
            .add_systems(
                Update,
                (update_camera_transform, scale_view_dependent_effects).chain(),
            )
            .add_systems(
                Last,
                (build_directional_light_cascades, fit_shadow_cascades).chain(),
            );

        app.world_mut().spawn((
            Camera3d::default(),
            MainCamera,
            Projection::Perspective(PerspectiveProjection {
                aspect_ratio: 1.3,
                ..default()
            }),
            ScreenSpaceAmbientOcclusion::default(),
            ContactShadows::default(),
        ));
        let solar_key = app.world_mut().spawn(PointLight::default()).id();
        let sky_fill = app
            .world_mut()
            .spawn((
                DirectionalLight {
                    shadow_maps_enabled: true,
                    ..default()
                },
                CascadeShadowConfig::default(),
                Cascades::default(),
                slanted_light(),
            ))
            .id();
        app.insert_resource(LightingRig {
            solar_key,
            sky_fill,
        });
        app
    }

    /// The sharpest cascade: its texel size, and where `world` falls on it in texels.
    fn first_cascade(app: &App, world: DVec3) -> (f32, Vec2) {
        let light = app.world().resource::<LightingRig>().sky_fill;
        let cascades = app.world().get::<Cascades>(light).unwrap();
        let cascade = &cascades.cascades.values().next().unwrap()[0];
        let origin = app.world().resource::<RenderOrigin>().0;
        let clip = cascade
            .clip_from_world
            .project_point3(render_space(world, origin));
        let map_size = app.world().resource::<DirectionalLightShadowMap>().size as f32;
        (cascade.texel_size, clip.truncate() * 0.5 * map_size)
    }

    fn closest_view(body: &super::super::types::BodySpec) -> f32 {
        body.visual_radius
            * drawn_size_factor(body, true)
            * super::super::camera::ORBIT_MIN_RADIUS_MULTIPLE
    }

    #[test]
    fn shadow_texels_shrink_with_the_view() {
        let texel_per_focus = |focus: f32| {
            let mut app = view_app(DVec3::ZERO, focus);
            app.update();
            first_cascade(&app, DVec3::ZERO).0 / focus
        };
        let intended =
            texel_per_focus(DEFAULT_FIRST_CASCADE_FAR_BOUND / FIRST_CASCADE_FOCUS_MULTIPLE);
        let coarse: Vec<_> = BODIES
            .iter()
            .filter_map(|body| {
                let ratio = texel_per_focus(closest_view(body)) / intended;
                (ratio > 2.0).then(|| format!("{}: {ratio:.1}x too coarse", body.display_name))
            })
            .collect();
        assert!(coarse.is_empty(), "{coarse:#?}");
    }

    #[test]
    fn ssao_radius_scales_with_the_view() {
        let radius_per_focus = |focus: f32| {
            let mut app = view_app(DVec3::ZERO, focus);
            app.update();
            let mut ssao = app.world_mut().query::<&ScreenSpaceAmbientOcclusion>();
            ssao.single(app.world()).unwrap().radius / focus
        };
        let intended =
            radius_per_focus(DEFAULT_FIRST_CASCADE_FAR_BOUND / FIRST_CASCADE_FOCUS_MULTIPLE);
        for focus in [0.0128, 0.128, 1.4, 188.3] {
            let ratio = radius_per_focus(focus) / intended;
            assert!(
                (ratio - 1.0).abs() < 1e-3,
                "{focus} units away the SSAO radius is {ratio:.3}x the intended size"
            );
        }
    }

    #[test]
    fn shadow_grid_stays_put_when_the_camera_moves() {
        // Undoes the floating origin, for the premise check below.
        fn pin_origin_to_the_sun(
            mut origin: ResMut<RenderOrigin>,
            mut cameras: Query<&mut Transform, With<MainCamera>>,
        ) {
            for mut transform in &mut cameras {
                transform.translation += origin.0.as_vec3();
            }
            origin.0 = DVec3::ZERO;
        }

        // How far a fixed point slides across the texel grid, in texels, when
        // the camera moves sideways by 0.3 of one.
        let slide = |pinned: bool| {
            let point = DVec3::new(250.0, 0.0, 0.0);
            let grid_position = |target: DVec3| {
                let mut app = view_app(target, 6.0);
                if pinned {
                    app.add_systems(
                        Update,
                        pin_origin_to_the_sun.after(super::super::camera::update_camera_transform),
                    );
                }
                app.update();
                first_cascade(&app, point)
            };
            let (texel, before) = grid_position(point);
            let sideways = slanted_light().right().as_dvec3() * f64::from(texel) * 0.3;
            let (_, after) = grid_position(point + sideways);
            let moved = after - before;
            // Whole texels are invisible; only the remainder shimmers.
            (moved - moved.round()).length()
        };

        let pinned = slide(true);
        assert!(
            pinned < 0.05,
            "test premise: a fixed origin holds the grid still, slid {pinned:.3}"
        );
        let floating = slide(false);
        assert!(floating < 0.05, "shadows slide {floating:.3} texels");
    }

    #[test]
    fn orbit_rings_stay_visible_beside_their_bodies() {
        // `EPSILON` in bevy_gizmos_render's `lines.wesl`: the share of a segment
        // that must be in front of the camera for its clipping to work.
        const BEVY_CLIP_EPSILON: f64 = 4.88e-4;

        for spec in &BODIES {
            let Some(orbit) = heliocentric_orbit(spec.spice_target, 20_809.0) else {
                continue;
            };
            let body = eclipj2000_to_scene(orbit.position_au(), AU_TO_SCENE_UNITS);
            let ring: Vec<DVec3> = orbit_ring(&orbit, body).collect();
            let middle = ring.len() / 2;
            for next in [middle - 1, middle + 1] {
                let in_front = f64::from(closest_view(spec)) / ring[middle].distance(ring[next]);
                assert!(
                    in_front > 2.0 * BEVY_CLIP_EPSILON,
                    "{}: only {in_front:.1e} of a segment is in front of the camera",
                    spec.display_name
                );
            }
        }
    }

    #[cfg(feature = "spice")]
    #[test]
    fn orbit_rings_pass_through_the_bodies_in_spice_mode() {
        let (_guard, ephemeris) = crate::ephemeris::spice_ephemeris_for_test();

        let mut missed = Vec::new();
        // 1800, 1900, 2026-12-22, 2100 and 2200: both sides of the kernel's edges.
        for unix_days in [-62_091.0, -25_567.0, 20_809.0, 47_482.0, 84_006.0] {
            let elapsed = unix_days - ephemeris.unix_days_at(0.0);
            for spec in &BODIES {
                let Some(orbit) = heliocentric_orbit(spec.spice_target, unix_days) else {
                    continue;
                };
                let body = eclipj2000_to_scene(
                    ephemeris.position_au(spec.spice_target, elapsed),
                    AU_TO_SCENE_UNITS,
                );
                let gap = orbit_ring(&orbit, body)
                    .map(|point| point.distance(body))
                    .fold(f64::INFINITY, f64::min);
                let radii = gap / f64::from(spec.visual_radius * drawn_size_factor(spec, true));
                if radii > 1.0 {
                    missed.push(format!(
                        "{} by {radii:.1} radii on unix day {unix_days}",
                        spec.display_name
                    ));
                }
            }
        }
        assert!(missed.is_empty(), "rings miss their bodies: {missed:#?}");
    }
}
