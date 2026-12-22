use super::types::{
    BODIES, BodyRuntime, CameraMode, FREE_CAMERA_BOOST_MULTIPLIER, FREE_CAMERA_LOOK_SENSITIVITY,
    FREE_CAMERA_MAX_SPEED, FREE_CAMERA_MIN_SPEED, FREE_CAMERA_SPEED_FACTOR, HoldRenderOrigin,
    MainCamera, ORBIT_KEY_ROTATE_SPEED, ORBIT_KEY_ZOOM_RATE, OrbitCameraState, RenderOrigin,
    RenderSettings, SimulationState, drawn_size_factor,
};
use bevy::math::DVec3;
use bevy::prelude::*;
use bevy_egui::input::EguiWantsInput;
use std::f32::consts::FRAC_PI_2;

const MIN_PITCH: f32 = -FRAC_PI_2 + 0.02;
const MAX_PITCH: f32 = FRAC_PI_2 - 0.02;

pub(super) fn handle_jump_requests(
    mut simulation_state: ResMut<SimulationState>,
    render_settings: Res<RenderSettings>,
    body_runtime: Res<BodyRuntime>,
    mut orbit_camera: ResMut<OrbitCameraState>,
) {
    let Some(target_index) = simulation_state.jump_request.take() else {
        return;
    };

    // Selecting a body always returns to the orbit camera (e.g. clicking a
    // body in the list while flying around in Free mode) and centres on it.
    orbit_camera.mode = CameraMode::Orbit;
    orbit_camera.pan_offset = DVec3::ZERO;
    simulation_state.selected_body_index = Some(target_index);
    // Scaled with the body, so a true-scale jump frames it as large as the
    // enlarged one would be.
    let spec = &BODIES[target_index];
    let target_distance = compute_target_distance_for_body(spec.visual_radius)
        * drawn_size_factor(spec, render_settings.true_scale);

    if let Some(&target_position) = body_runtime.positions.get(target_index) {
        orbit_camera.target = target_position;
        match parent_body_index(target_index).and_then(|i| body_runtime.positions.get(i)) {
            Some(parent_position) => {
                orient_camera_away_from_parent(&mut orbit_camera, target_position, *parent_position)
            }
            None => orient_camera_toward_sunward(&mut orbit_camera, target_position.as_vec3()),
        }
    }
    orbit_camera.distance = target_distance;
}

/// `F` toggles between the orbit and free-fly cameras. Both directions hand
/// off seamlessly: entering Free seeds the fly-cam from the orbit camera's
/// current pose; returning to Orbit re-tethers to the selected (or nearest)
/// body without snapping the view.
pub(super) fn toggle_camera_mode(
    key_input: Res<ButtonInput<KeyCode>>,
    egui_input: Res<EguiWantsInput>,
    mut simulation_state: ResMut<SimulationState>,
    render_settings: Res<RenderSettings>,
    body_runtime: Res<BodyRuntime>,
    mut orbit_camera: ResMut<OrbitCameraState>,
) {
    if egui_input.wants_any_keyboard_input() {
        return;
    }
    if key_input.just_pressed(KeyCode::KeyF) {
        toggle_camera_mode_impl(
            &mut orbit_camera,
            &mut simulation_state,
            &body_runtime,
            render_settings.true_scale,
        );
    }
}

/// Shared mode-switch logic, called from both the `F` key and the UI button.
pub(super) fn toggle_camera_mode_impl(
    orbit_camera: &mut OrbitCameraState,
    simulation_state: &mut SimulationState,
    body_runtime: &BodyRuntime,
    true_scale: bool,
) {
    match orbit_camera.mode {
        CameraMode::Orbit => {
            // Seed the fly-cam from the orbit camera's current world pose so
            // the switch is invisible until the user moves.
            let position = orbit_camera_world_position(orbit_camera);
            let look_dir = (orbit_camera.target - position)
                .as_vec3()
                .normalize_or_zero();
            let (yaw, pitch) = look_angles_from_direction(look_dir);
            orbit_camera.free_position = position;
            orbit_camera.free_yaw = yaw;
            orbit_camera.free_pitch = pitch;
            orbit_camera.mode = CameraMode::Free;
        }
        CameraMode::Free => {
            // Re-tether to the selected body, or the nearest one if nothing is
            // selected, preserving the current position/orientation.
            let anchor = simulation_state
                .selected_body_index
                .filter(|&i| body_runtime.positions.get(i).is_some())
                .or_else(|| nearest_body_index(body_runtime, orbit_camera.free_position));

            if let Some(index) = anchor {
                let target = body_runtime.positions[index];
                let offset = (orbit_camera.free_position - target).as_vec3();
                let (min_distance, max_distance) =
                    orbit_distance_range(orbit_camera, Some(index), true_scale);
                let distance = offset.length().clamp(min_distance, max_distance);
                let (yaw, pitch) = look_angles_from_direction(offset.normalize_or_zero());
                orbit_camera.target = target;
                orbit_camera.pan_offset = DVec3::ZERO;
                orbit_camera.distance = distance;
                orbit_camera.yaw = yaw;
                orbit_camera.pitch = pitch.clamp(MIN_PITCH, MAX_PITCH);
                simulation_state.selected_body_index = Some(index);
            }
            orbit_camera.mode = CameraMode::Orbit;
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn orbit_camera_input(
    time: Res<Time>,
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    keyboard: Res<ButtonInput<KeyCode>>,
    mouse_motion: Res<bevy::input::mouse::AccumulatedMouseMotion>,
    mut mouse_wheel_events: MessageReader<bevy::input::mouse::MouseWheel>,
    egui_input: Res<EguiWantsInput>,
    simulation_state: Res<SimulationState>,
    render_settings: Res<RenderSettings>,
    mut orbit_camera: ResMut<OrbitCameraState>,
) {
    if orbit_camera.mode != CameraMode::Orbit {
        return;
    }
    let (min_distance, max_distance) = orbit_distance_range(
        &orbit_camera,
        simulation_state.selected_body_index,
        render_settings.true_scale,
    );

    // Keyboard orbit + zoom: a pointer-free path to every mouse gesture so the
    // inspection camera is fully operable from the keyboard (WCAG 2.1.1). WASD
    // rotates, Q/E zooms (mirroring free-fly's WASD-move / Q-E pairing); held
    // keys act continuously, scaled by frame time. Gated on egui not wanting
    // the keyboard so typing in the side panel never drives the camera.
    if !egui_input.wants_any_keyboard_input() {
        let dt = time.delta_secs();
        let mut yaw_delta = 0.0;
        let mut pitch_delta = 0.0;
        if keyboard.pressed(KeyCode::KeyA) {
            yaw_delta += ORBIT_KEY_ROTATE_SPEED * dt;
        }
        if keyboard.pressed(KeyCode::KeyD) {
            yaw_delta -= ORBIT_KEY_ROTATE_SPEED * dt;
        }
        if keyboard.pressed(KeyCode::KeyW) {
            pitch_delta += ORBIT_KEY_ROTATE_SPEED * dt;
        }
        if keyboard.pressed(KeyCode::KeyS) {
            pitch_delta -= ORBIT_KEY_ROTATE_SPEED * dt;
        }
        if keyboard.any_pressed([KeyCode::KeyA, KeyCode::KeyD, KeyCode::KeyW, KeyCode::KeyS]) {
            orbit_camera.yaw += yaw_delta;
            orbit_camera.pitch = (orbit_camera.pitch + pitch_delta).clamp(MIN_PITCH, MAX_PITCH);
        }

        // Q zooms out, E zooms in.
        let mut zoom_dir = 0.0;
        if keyboard.pressed(KeyCode::KeyQ) {
            zoom_dir += 1.0;
        }
        if keyboard.pressed(KeyCode::KeyE) {
            zoom_dir -= 1.0;
        }
        if keyboard.any_pressed([KeyCode::KeyQ, KeyCode::KeyE]) {
            let zoom_factor = (1.0 + zoom_dir * ORBIT_KEY_ZOOM_RATE * dt).clamp(0.2, 5.0);
            orbit_camera.distance =
                (orbit_camera.distance * zoom_factor).clamp(min_distance, max_distance);
        }
    }

    if egui_input.wants_any_pointer_input() {
        return;
    }

    let delta = mouse_motion.delta;
    let shift_held = keyboard.pressed(KeyCode::ShiftLeft) || keyboard.pressed(KeyCode::ShiftRight);

    let orbit_drag = mouse_buttons.pressed(MouseButton::Right)
        || (mouse_buttons.pressed(MouseButton::Left) && !shift_held);

    if orbit_drag && delta.length_squared() > 0.01 {
        orbit_camera.yaw -= delta.x * 0.004;
        orbit_camera.pitch -= delta.y * 0.003;
        orbit_camera.pitch = orbit_camera.pitch.clamp(MIN_PITCH, MAX_PITCH);
    }

    if shift_held && mouse_buttons.pressed(MouseButton::Left) && delta.length_squared() > 0.01 {
        let forward = Vec3::new(
            orbit_camera.pitch.cos() * orbit_camera.yaw.sin(),
            orbit_camera.pitch.sin(),
            orbit_camera.pitch.cos() * orbit_camera.yaw.cos(),
        )
        .normalize_or_zero();
        let right = forward.cross(Vec3::Y).normalize_or_zero();
        let up = Vec3::Y;
        let pan_scale = pan_units_per_pixel(orbit_camera.distance);
        let pan = ((-right * delta.x + up * delta.y) * pan_scale).as_dvec3();
        orbit_camera.target += pan;
        // Remember the pan relative to the tracked body, or
        // `track_selected_body` would lerp the pivot straight back onto it.
        orbit_camera.pan_offset += pan;
    }

    let mut zoom_steps = 0.0_f32;
    for event in mouse_wheel_events.read() {
        zoom_steps += match event.unit {
            bevy::input::mouse::MouseScrollUnit::Line => event.y,
            bevy::input::mouse::MouseScrollUnit::Pixel => event.y * 0.004,
        };
    }

    if zoom_steps != 0.0 {
        let zoom_factor = (1.0 - zoom_steps * 0.12).clamp(0.2, 5.0);
        orbit_camera.distance =
            (orbit_camera.distance * zoom_factor).clamp(min_distance, max_distance);
    }
}

/// Free-fly camera: WASD to move in the look plane, Q/E for down/up, drag to
/// look. Speed auto-scales with the distance to the nearest body; hold Shift
/// to boost. Only active in `CameraMode::Free`.
pub(super) fn free_camera_input(
    time: Res<Time>,
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    keyboard: Res<ButtonInput<KeyCode>>,
    mouse_motion: Res<bevy::input::mouse::AccumulatedMouseMotion>,
    egui_input: Res<EguiWantsInput>,
    body_runtime: Res<BodyRuntime>,
    mut orbit_camera: ResMut<OrbitCameraState>,
) {
    if orbit_camera.mode != CameraMode::Free {
        return;
    }

    // Mouse-look on any drag — there is no orbit pivot to drag against here.
    if !egui_input.wants_any_pointer_input() {
        let dragging =
            mouse_buttons.pressed(MouseButton::Left) || mouse_buttons.pressed(MouseButton::Right);
        let delta = mouse_motion.delta;
        if dragging && delta.length_squared() > 0.01 {
            orbit_camera.free_yaw -= delta.x * FREE_CAMERA_LOOK_SENSITIVITY;
            orbit_camera.free_pitch = (orbit_camera.free_pitch
                - delta.y * FREE_CAMERA_LOOK_SENSITIVITY)
                .clamp(MIN_PITCH, MAX_PITCH);
        }
    }

    if egui_input.wants_any_keyboard_input() {
        return;
    }

    let forward = direction_from_look_angles(orbit_camera.free_yaw, orbit_camera.free_pitch);
    let right = forward.cross(Vec3::Y).normalize_or_zero();

    let mut movement = Vec3::ZERO;
    if keyboard.pressed(KeyCode::KeyW) {
        movement += forward;
    }
    if keyboard.pressed(KeyCode::KeyS) {
        movement -= forward;
    }
    if keyboard.pressed(KeyCode::KeyD) {
        movement += right;
    }
    if keyboard.pressed(KeyCode::KeyA) {
        movement -= right;
    }
    if keyboard.pressed(KeyCode::KeyE) {
        movement += Vec3::Y;
    }
    if keyboard.pressed(KeyCode::KeyQ) {
        movement -= Vec3::Y;
    }

    let movement = movement.normalize_or_zero();
    if movement == Vec3::ZERO {
        return;
    }

    // Auto-scale speed with distance to the nearest body: slow for close-up
    // inspection, fast across interplanetary gaps.
    let nearest = nearest_body_distance(&body_runtime, orbit_camera.free_position);
    let boost = if keyboard.pressed(KeyCode::ShiftLeft) || keyboard.pressed(KeyCode::ShiftRight) {
        FREE_CAMERA_BOOST_MULTIPLIER
    } else {
        1.0
    };
    let speed = free_camera_speed(nearest) * boost;

    orbit_camera.free_position += (movement * speed * time.delta_secs()).as_dvec3();
}

/// World units the orbit pivot moves per pixel of a shift-drag.
fn pan_units_per_pixel(orbit_distance: f32) -> f32 {
    orbit_distance * 0.0024
}

/// Free-camera speed, before any boost, in world units per second.
fn free_camera_speed(nearest_body_distance: f32) -> f32 {
    (nearest_body_distance * FREE_CAMERA_SPEED_FACTOR)
        .clamp(FREE_CAMERA_MIN_SPEED, FREE_CAMERA_MAX_SPEED)
}

pub(super) fn track_selected_body(
    simulation_state: Res<SimulationState>,
    body_runtime: Res<BodyRuntime>,
    mut orbit_camera: ResMut<OrbitCameraState>,
) {
    // Keep the selected body centered even while simulation time advances.
    if orbit_camera.mode != CameraMode::Orbit {
        return;
    }
    let Some(selected_index) = simulation_state.selected_body_index else {
        return;
    };

    let Some(target_position) = body_runtime.positions.get(selected_index).copied() else {
        return;
    };

    // Follow the body exactly, offset by however far the user has panned from
    // it. Easing toward it instead trails a fast-moving body by a fixed
    // fraction of its speed, which at high simulation rates is off screen.
    orbit_camera.target = target_position + orbit_camera.pan_offset;
}

/// How far a held render origin may fall behind the camera, in distances to the
/// nearest body. Over 2, so that orbiting the body never moves it.
const HELD_ORIGIN_REACH: f64 = 4.0;

/// Upper limit of the same in scene units, because the sky sphere is centred on
/// the origin: 0.02° of sky, under a pixel.
const HELD_ORIGIN_MAX_LAG: f64 = 400.0;

/// The render origin for a camera at `eye` under `HoldRenderOrigin`: a point at a
/// fixed offset from the nearest body, so that the body stays put in render space
/// even while the simulation runs. It moves to the camera when that gets too far
/// away or nearer to another body.
fn held_origin(body_runtime: &BodyRuntime, eye: DVec3, held: &mut Option<(usize, DVec3)>) -> DVec3 {
    let Some(nearest) = nearest_body_index(body_runtime, eye) else {
        return eye;
    };
    let body = body_runtime.positions[nearest];
    let reach = (body.distance(eye) * HELD_ORIGIN_REACH).min(HELD_ORIGIN_MAX_LAG);
    if let Some((index, offset)) = *held
        && index == nearest
        && (body + offset).distance(eye) <= reach
    {
        return body + offset;
    }
    *held = Some((nearest, eye - body));
    eye
}

/// Builds the camera's final pose and makes its world position the floating
/// origin (`RenderOrigin`), so the camera itself renders at `(0, 0, 0)` and
/// `render::apply_render_origin` places everything else relative to it.
/// Under `HoldRenderOrigin` the origin only stays near the camera.
pub(super) fn update_camera_transform(
    mut camera_query: Query<&mut Transform, (With<MainCamera>, With<Camera3d>)>,
    orbit_camera: Res<OrbitCameraState>,
    body_runtime: Res<BodyRuntime>,
    hold: Res<HoldRenderOrigin>,
    mut held: Local<Option<(usize, DVec3)>>,
    mut render_origin: ResMut<RenderOrigin>,
) {
    let Ok(mut transform) = camera_query.single_mut() else {
        return;
    };

    let (eye, forward) = match orbit_camera.mode {
        CameraMode::Orbit => {
            let eye = orbit_camera_world_position(&orbit_camera);
            // Differenced in f64, so the direction stays exact far from the Sun.
            (eye, (orbit_camera.target - eye).as_vec3())
        }
        CameraMode::Free => (
            orbit_camera.free_position,
            direction_from_look_angles(orbit_camera.free_yaw, orbit_camera.free_pitch),
        ),
    };

    render_origin.0 = if hold.0 {
        held_origin(&body_runtime, eye, &mut held)
    } else {
        eye
    };
    *transform =
        Transform::from_translation((eye - render_origin.0).as_vec3()).looking_to(forward, Vec3::Y);
}

fn compute_target_distance_for_body(visual_radius: f32) -> f32 {
    (visual_radius * 12.0).clamp(0.25, 120.0)
}

/// How close the orbit camera may get to its target body, in multiples of the
/// body's radius from its centre: just outside the surface, never inside it.
pub(super) const ORBIT_MIN_RADIUS_MULTIPLE: f32 = 1.2;

/// Zoom limits for an orbit around `target_index` (the selected body, if any).
/// A selected body sets its own floor just outside its drawn surface, so a
/// true-scale moon (Charon's radius is ~0.001) can be approached as closely as
/// an enlarged one; `min_distance` applies only with nothing selected.
fn orbit_distance_range(
    orbit_camera: &OrbitCameraState,
    target_index: Option<usize>,
    true_scale: bool,
) -> (f32, f32) {
    let min_distance = target_index.map_or(orbit_camera.min_distance, |i| {
        let spec = &BODIES[i];
        spec.visual_radius * drawn_size_factor(spec, true_scale) * ORBIT_MIN_RADIUS_MULTIPLE
    });
    (min_distance, orbit_camera.max_distance)
}

/// World-space position of the orbit camera from its spherical parameters.
fn orbit_camera_world_position(orbit_camera: &OrbitCameraState) -> DVec3 {
    let x = orbit_camera.distance * orbit_camera.pitch.cos() * orbit_camera.yaw.sin();
    let y = orbit_camera.distance * orbit_camera.pitch.sin();
    let z = orbit_camera.distance * orbit_camera.pitch.cos() * orbit_camera.yaw.cos();
    orbit_camera.target + Vec3::new(x, y, z).as_dvec3()
}

/// Unit look direction from yaw/pitch (matches the orbit camera's angle
/// convention so handoffs between the two cameras don't rotate the view).
fn direction_from_look_angles(yaw: f32, pitch: f32) -> Vec3 {
    Vec3::new(
        pitch.cos() * yaw.sin(),
        pitch.sin(),
        pitch.cos() * yaw.cos(),
    )
}

/// Inverse of `direction_from_look_angles`: yaw/pitch for a given direction.
fn look_angles_from_direction(dir: Vec3) -> (f32, f32) {
    if dir.length_squared() < 1e-12 {
        return (0.0, 0.0);
    }
    let yaw = dir.x.atan2(dir.z);
    let pitch = dir.y.clamp(-1.0, 1.0).asin();
    (yaw, pitch)
}

/// Index of the body whose scene position is closest to `position`, if any.
fn nearest_body_index(body_runtime: &BodyRuntime, position: DVec3) -> Option<usize> {
    body_runtime
        .positions
        .iter()
        .enumerate()
        .map(|(index, p)| (index, p.distance_squared(position)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

/// Distance from `position` to the nearest body center (0 if there are none).
fn nearest_body_distance(body_runtime: &BodyRuntime, position: DVec3) -> f32 {
    nearest_body_index(body_runtime, position)
        .map(|index| body_runtime.positions[index].distance(position) as f32)
        .unwrap_or(0.0)
}

/// How far the viewer is from what they are looking at: the orbit distance,
/// or in Free mode the distance to the nearest body. Sets the world-unit
/// scale of view-dependent effects (`render::scale_view_dependent_effects`).
pub(super) fn view_focus_distance(
    orbit_camera: &OrbitCameraState,
    body_runtime: &BodyRuntime,
) -> f32 {
    match orbit_camera.mode {
        CameraMode::Orbit => orbit_camera.distance,
        CameraMode::Free => nearest_body_distance(body_runtime, orbit_camera.free_position),
    }
}

/// Index of `index`'s parent body (the planet a moon orbits), if it has one.
fn parent_body_index(index: usize) -> Option<usize> {
    let parent_name = match BODIES[index].display_name {
        "Moon" => "Earth",
        "Io" | "Europa" | "Ganymede" | "Callisto" => "Jupiter",
        "Charon" => "Pluto",
        _ => return None,
    };
    BODIES
        .iter()
        .position(|body| body.display_name == parent_name)
}

fn orient_camera_toward_sunward(orbit_camera: &mut OrbitCameraState, target_position: Vec3) {
    // When jumping to a planet, place the camera toward the Sun side so
    // the textured day hemisphere is visible instead of a black night side.
    // The Sun itself has no sunward side: keep the current view angle rather
    // than let the elevation bias alone turn it into a straight-down one.
    if target_position.length_squared() < 1e-6 {
        return;
    }
    orient_camera_toward_direction(orbit_camera, -target_position);
}

/// A moon's own offset from its planet is tiny next to its heliocentric
/// distance, so a Sun-relative angle barely differs from the planet's own —
/// whether the planet ends up in frame comes down to the moon's orbital
/// phase, not viewing direction. Look from the side facing away from the
/// parent instead, so it's reliably visible behind the moon.
fn orient_camera_away_from_parent(
    orbit_camera: &mut OrbitCameraState,
    target_position: DVec3,
    parent_position: DVec3,
) {
    // `moon_view_direction` already carries the elevation bias, so the angles
    // are set directly rather than through `orient_camera_toward_direction`
    // (which would apply the bias a second time and pull the camera back off
    // the lit side).
    set_orbit_angles(
        orbit_camera,
        moon_view_direction(target_position, parent_position),
    );
}

/// Smallest fraction of the moon's camera-facing hemisphere that must be lit,
/// expressed as the cosine between the view direction and the Sun direction.
/// 0.35 leaves roughly two thirds of the visible disc in daylight — enough to
/// read the surface texture while still allowing a pronounced terminator.
const MIN_SUNLIT_VIEW_DOT: f32 = 0.35;

/// Viewing direction for a moon: anti-parent (so the planet sits behind it),
/// rotated toward the Sun only as far as needed to light the visible face.
///
/// Anti-parent alone is a coin flip on illumination — half of every moon's
/// orbit has its anti-planet hemisphere in shadow, and flying there frames a
/// black disc against black space (Europa at a ~168° phase angle is the case
/// that surfaced this). Rotating by the *minimum* angle keeps the parent as
/// close to frame as the lighting allows, and leaves an already-lit anti-parent
/// view untouched.
fn moon_view_direction(target_position: DVec3, parent_position: DVec3) -> Vec3 {
    // The elevation bias is folded in up front: it is a fixed offset against a
    // moon's small orbital radius (for Charon it dominates outright), so
    // applying it afterwards would tilt the camera back off the lit side.
    // Subtracted in f64: Charon's orbit is only a few f32 steps wide out there.
    let offset = (target_position - parent_position).as_vec3() + Vec3::Y * ELEVATION_BIAS;
    let Some(anti_parent) = offset.try_normalize() else {
        return offset;
    };
    // The Sun sits at the scene origin, so this points from the moon to it.
    let Some(sunward) = (-target_position).as_vec3().try_normalize() else {
        return offset;
    };

    let lit_dot = anti_parent.dot(sunward);
    if lit_dot >= MIN_SUNLIT_VIEW_DOT {
        return offset;
    }

    // Rotate within the anti-parent/sunward plane. When the two are exactly
    // opposed the cross product vanishes and any perpendicular axis will do.
    let axis = anti_parent
        .cross(sunward)
        .try_normalize()
        .unwrap_or_else(|| anti_parent.any_orthonormal_vector());
    let correction = lit_dot.clamp(-1.0, 1.0).acos() - MIN_SUNLIT_VIEW_DOT.acos();
    (Quat::from_axis_angle(axis, correction) * anti_parent) * offset.length()
}

/// Nudge that lifts the camera slightly above the ecliptic so bodies are seen
/// from a shallow angle rather than dead-on edge. Absolute, not proportional:
/// negligible against a planet's heliocentric distance, meaningful against a
/// moon's orbital radius.
const ELEVATION_BIAS: f32 = 0.18;

fn orient_camera_toward_direction(orbit_camera: &mut OrbitCameraState, direction: Vec3) {
    set_orbit_angles(orbit_camera, direction + Vec3::Y * ELEVATION_BIAS);
}

/// Points the orbit camera along `direction` (already biased) from its target.
fn set_orbit_angles(orbit_camera: &mut OrbitCameraState, direction: Vec3) {
    let direction = direction.normalize_or_zero();
    if direction.length_squared() > 0.0 {
        orbit_camera.yaw = direction.x.atan2(direction.z);
        orbit_camera.pitch = direction
            .y
            .clamp(-1.0, 1.0)
            .asin()
            .clamp(MIN_PITCH, MAX_PITCH);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_target_distance_for_body_clamps_to_expected_bounds() {
        assert_eq!(compute_target_distance_for_body(0.001), 0.25);
        assert_eq!(compute_target_distance_for_body(2.0), 24.0);
        assert_eq!(compute_target_distance_for_body(20.0), 120.0);
    }

    #[test]
    fn moon_view_direction_keeps_anti_parent_when_that_side_is_lit() {
        // Moon on the sunward side of its planet: the anti-parent direction
        // points back toward the Sun, so that view is already fully lit.
        let parent = Vec3::new(1000.0, 0.0, 0.0);
        let target = parent - Vec3::new(2.0, 0.0, 0.0);
        let biased_anti_parent = (target - parent) + Vec3::Y * ELEVATION_BIAS;

        let direction = moon_view_direction(target.as_dvec3(), parent.as_dvec3());

        // Unrotated: still the plain anti-parent direction plus elevation bias.
        assert!((direction - biased_anti_parent).length() < 1e-5);
    }

    #[test]
    fn moon_view_direction_rotates_toward_sun_when_anti_parent_is_dark() {
        // Moon on the far side of its planet from the Sun: the anti-parent
        // direction points straight away from the Sun, so that view is fully
        // unlit (the Europa case — a black disc against black space).
        let parent = Vec3::new(1000.0, 0.0, 0.0);
        let target = parent + Vec3::new(2.0, 0.0, 0.0);
        let biased = (target - parent) + Vec3::Y * ELEVATION_BIAS;
        let sunward = (-target).normalize();

        assert!(
            biased.normalize().dot(sunward) < -0.99,
            "test setup should start essentially unlit"
        );

        let direction = moon_view_direction(target.as_dvec3(), parent.as_dvec3());

        // Now lit to the required threshold, and no further.
        let lit_dot = direction.normalize().dot(sunward);
        assert!(
            (lit_dot - MIN_SUNLIT_VIEW_DOT).abs() < 1e-4,
            "expected minimum rotation to the lit threshold, got dot {lit_dot}"
        );
        // Distance from the moon is preserved; only the direction changed.
        assert!((direction.length() - biased.length()).abs() < 1e-4);
    }

    #[test]
    fn moon_view_direction_lights_a_moon_whose_orbit_is_dwarfed_by_the_bias() {
        // Charon sits ~0.03 scene units from Pluto, far less than the fixed
        // elevation bias — the correction still has to reach the threshold.
        let parent = Vec3::new(4946.0, -643.0, 7359.0);
        let target = parent + Vec3::new(0.0, 0.0, 0.033);
        let sunward = (-target).normalize();

        let lit_dot = moon_view_direction(target.as_dvec3(), parent.as_dvec3())
            .normalize()
            .dot(sunward);

        assert!(
            lit_dot >= MIN_SUNLIT_VIEW_DOT - 1e-4,
            "expected at least the lit threshold, got dot {lit_dot}"
        );
    }

    #[test]
    fn moon_view_direction_leaves_degenerate_offsets_alone() {
        // Coincident bodies: only the elevation bias survives, and it must not
        // produce a NaN direction.
        let parent = Vec3::new(1000.0, 0.0, 0.0);
        assert!(moon_view_direction(parent.as_dvec3(), parent.as_dvec3()).is_finite());
    }

    #[test]
    fn orient_camera_toward_sunward_keeps_pitch_in_valid_range() {
        let mut camera = OrbitCameraState {
            mode: CameraMode::Orbit,
            yaw: 0.0,
            pitch: 0.0,
            distance: 10.0,
            min_distance: 1.0,
            max_distance: 100.0,
            target: DVec3::ZERO,
            pan_offset: DVec3::ZERO,
            free_position: DVec3::ZERO,
            free_yaw: 0.0,
            free_pitch: 0.0,
        };

        orient_camera_toward_sunward(&mut camera, Vec3::new(12.0, 3.0, -4.0));

        assert!(camera.yaw.is_finite());
        assert!(camera.pitch.is_finite());
        assert!((MIN_PITCH..=MAX_PITCH).contains(&camera.pitch));
    }

    #[test]
    fn orient_camera_toward_sunward_keeps_the_view_when_the_target_is_the_sun() {
        let mut camera = OrbitCameraState {
            mode: CameraMode::Orbit,
            yaw: 1.0,
            pitch: 0.3,
            distance: 10.0,
            min_distance: 1.0,
            max_distance: 100.0,
            target: DVec3::ZERO,
            pan_offset: DVec3::ZERO,
            free_position: DVec3::ZERO,
            free_yaw: 0.0,
            free_pitch: 0.0,
        };

        orient_camera_toward_sunward(&mut camera, Vec3::ZERO);

        assert_eq!((camera.yaw, camera.pitch), (1.0, 0.3));
    }

    #[test]
    fn parent_body_index_resolves_each_moon_to_its_planet() {
        let index_of = |name: &str| BODIES.iter().position(|b| b.display_name == name).unwrap();

        for (moon, planet) in [
            ("Moon", "Earth"),
            ("Io", "Jupiter"),
            ("Europa", "Jupiter"),
            ("Ganymede", "Jupiter"),
            ("Callisto", "Jupiter"),
            ("Charon", "Pluto"),
        ] {
            assert_eq!(
                parent_body_index(index_of(moon)),
                Some(index_of(planet)),
                "{moon} should resolve to {planet}"
            );
        }
    }

    #[test]
    fn parent_body_index_is_none_for_non_moons() {
        for name in ["Sun", "Earth", "Jupiter"] {
            let index = BODIES.iter().position(|b| b.display_name == name).unwrap();
            assert_eq!(parent_body_index(index), None, "{name} has no parent");
        }
    }

    #[test]
    fn body_kind_moon_matches_parent_body_index() {
        use crate::app::types::BodyKind;
        // The dropdown groups by `BodySpec::kind`; the camera frames moons via
        // `parent_body_index`. A body added to one but not the other drifts.
        for (index, body) in BODIES.iter().enumerate() {
            assert_eq!(
                body.kind == BodyKind::Moon,
                parent_body_index(index).is_some(),
                "{} kind disagrees with parent_body_index",
                body.display_name
            );
        }
    }

    #[test]
    fn orient_camera_away_from_parent_keeps_the_planet_in_view() {
        let moon_position = Vec3::new(100.0, 0.0, 0.0);
        let planet_position = Vec3::new(99.5, 0.0, 0.0);
        let mut camera = OrbitCameraState {
            mode: CameraMode::Orbit,
            yaw: 0.0,
            pitch: 0.0,
            distance: 10.0,
            min_distance: 1.0,
            max_distance: 100.0,
            target: moon_position.as_dvec3(),
            pan_offset: DVec3::ZERO,
            free_position: DVec3::ZERO,
            free_yaw: 0.0,
            free_pitch: 0.0,
        };

        orient_camera_away_from_parent(
            &mut camera,
            moon_position.as_dvec3(),
            planet_position.as_dvec3(),
        );

        assert!(camera.yaw.is_finite());
        assert!(camera.pitch.is_finite());
        assert!((MIN_PITCH..=MAX_PITCH).contains(&camera.pitch));

        // The planet should sit almost exactly along the camera's gaze toward
        // the moon (i.e. visible behind it), not off to the side.
        let camera_position = orbit_camera_world_position(&camera).as_vec3();
        let to_moon = (moon_position - camera_position).normalize();
        let to_planet = (planet_position - camera_position).normalize();
        assert!(
            to_moon.dot(to_planet) > 0.99,
            "expected planet roughly behind the moon in view, to_moon={to_moon:?} to_planet={to_planet:?}"
        );
    }

    #[test]
    fn look_angle_direction_round_trips() {
        for dir in [
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(1.0, 2.0, -3.0).normalize(),
            Vec3::new(-4.0, -1.0, 2.0).normalize(),
        ] {
            let dir = dir.normalize();
            let (yaw, pitch) = look_angles_from_direction(dir);
            let rebuilt = direction_from_look_angles(yaw, pitch);
            assert!(
                rebuilt.distance(dir) < 1e-5,
                "round trip failed: {dir:?} -> {rebuilt:?}"
            );
        }
    }

    #[test]
    fn held_origin_follows_the_body_and_not_the_camera() {
        let distance = 0.0256;
        let mut bodies = BodyRuntime {
            positions: vec![DVec3::ZERO, DVec3::new(250.0, 0.0, 0.0)],
        };
        let mut held = None;
        let eye =
            |body: DVec3, turn: f64| body + DVec3::new(turn.cos(), 0.0, turn.sin()) * distance;
        let first = held_origin(&bodies, eye(bodies.positions[1], 0.0), &mut held);
        let offset = first - bodies.positions[1];

        // A full orbit around a body that moves by many times that distance.
        for step in 1..=628 {
            bodies.positions[1].z += 0.01;
            let body = bodies.positions[1];
            let origin = held_origin(&bodies, eye(body, f64::from(step) * 0.01), &mut held);
            assert!((origin - body).distance(offset) < 1e-9, "moved at {step}");
        }

        // Out of reach, or beside another body, it returns to the camera.
        for far in [
            bodies.positions[1] + DVec3::Y * 500.0,
            DVec3::new(3.0, 0.0, 0.0),
        ] {
            assert_eq!(held_origin(&bodies, far, &mut held), far);
        }
    }

    #[test]
    fn nearest_body_index_picks_closest() {
        let body_runtime = BodyRuntime {
            positions: vec![
                DVec3::new(100.0, 0.0, 0.0),
                DVec3::new(5.0, 0.0, 0.0),
                DVec3::new(-50.0, 0.0, 0.0),
            ],
        };
        let nearest = nearest_body_index(&body_runtime, DVec3::new(6.0, 0.0, 0.0));
        assert_eq!(nearest, Some(1));
        let distance = nearest_body_distance(&body_runtime, DVec3::new(6.0, 0.0, 0.0));
        assert!((distance - 1.0).abs() < 1e-5);
    }

    #[test]
    fn nearest_body_index_is_none_when_empty() {
        let body_runtime = BodyRuntime {
            positions: Vec::new(),
        };
        assert_eq!(nearest_body_index(&body_runtime, DVec3::ZERO), None);
        assert_eq!(nearest_body_distance(&body_runtime, DVec3::ZERO), 0.0);
    }

    #[test]
    fn camera_steps_stay_small_next_to_the_inspected_body() {
        // The distance-proportional rules alone give 2 % of a radius per frame
        // and 0.3 % per pixel here; the limits leave room for a slow floor.
        const MAX_FLIGHT_STEP_RADII: f32 = 0.05;
        const MAX_PAN_STEP_RADII: f32 = 0.01;

        let mut too_fast = Vec::new();
        for body in &BODIES {
            let radius = body.visual_radius * drawn_size_factor(body, true);
            // One radius above the surface, unboosted, at the frame-rate cap.
            let flight =
                free_camera_speed(2.0 * radius) / crate::app::types::MAX_FRAME_RATE as f32 / radius;
            let pan = pan_units_per_pixel(ORBIT_MIN_RADIUS_MULTIPLE * radius) / radius;
            if flight > MAX_FLIGHT_STEP_RADII || pan > MAX_PAN_STEP_RADII {
                too_fast.push(format!(
                    "{}: flies {flight:.3} radii per frame, pans {pan:.3} radii per pixel",
                    body.display_name
                ));
            }
        }
        assert!(too_fast.is_empty(), "{too_fast:#?}");
    }

    #[test]
    fn jump_to_charon_aims_as_precisely_as_f64() {
        use crate::app::types::AU_TO_SCENE_UNITS;
        use crate::app::util::eclipj2000_to_scene;
        use crate::ephemeris::{CHARON_ORBIT, heliocentric_orbit, satellite_offset_au};
        use bevy::ecs::system::RunSystemOnce;

        // `moon_view_direction`, in f64 throughout.
        fn exact_view(target: DVec3, parent: DVec3) -> DVec3 {
            let anti_parent =
                ((target - parent) + DVec3::Y * f64::from(ELEVATION_BIAS)).normalize();
            let sunward = -target.normalize();
            let min_dot = f64::from(MIN_SUNLIT_VIEW_DOT);
            let lit_dot = anti_parent.dot(sunward);
            if lit_dot >= min_dot {
                return anti_parent;
            }
            let axis = anti_parent.cross(sunward).normalize();
            bevy::math::DQuat::from_axis_angle(axis, lit_dot.acos() - min_dot.acos()) * anti_parent
        }

        let index_of = |name: &str| BODIES.iter().position(|b| b.display_name == name).unwrap();
        let (pluto, charon) = (index_of("Pluto"), index_of("Charon"));

        let mut worst_deg = 0.0_f64;
        for step in 0..64 {
            let unix_days = 20_809.0 + f64::from(step) * 0.1;
            let orbit = heliocentric_orbit(BODIES[pluto].spice_target, unix_days).unwrap();
            let parent = eclipj2000_to_scene(orbit.position_au(), AU_TO_SCENE_UNITS);
            let target = parent
                + eclipj2000_to_scene(
                    satellite_offset_au(&CHARON_ORBIT, unix_days),
                    AU_TO_SCENE_UNITS,
                );

            let mut positions = vec![DVec3::ZERO; BODIES.len()];
            positions[pluto] = parent;
            positions[charon] = target;
            let mut world = World::new();
            world.insert_resource(BodyRuntime { positions });
            world.insert_resource(RenderSettings::default());
            world.insert_resource(SimulationState {
                jump_request: Some(charon),
                ..default()
            });
            world.insert_resource(OrbitCameraState {
                mode: CameraMode::Orbit,
                yaw: 0.0,
                pitch: 0.0,
                distance: 10.0,
                min_distance: 0.05,
                max_distance: 100.0,
                target: DVec3::ZERO,
                pan_offset: DVec3::ZERO,
                free_position: DVec3::ZERO,
                free_yaw: 0.0,
                free_pitch: 0.0,
            });
            world.run_system_once(handle_jump_requests).unwrap();

            let camera = world.resource::<OrbitCameraState>();
            let aimed = direction_from_look_angles(camera.yaw, camera.pitch).as_dvec3();
            let error = aimed.angle_between(exact_view(target, parent));
            worst_deg = worst_deg.max(error.to_degrees());
        }
        assert!(worst_deg < 0.01, "view direction is {worst_deg:.3} deg off");
    }
}
