// Fragment shader of `ScatteringMaterial` (materials.rs): sunlight scattered
// once by a planet's air, added up along the line of sight. Drawn on a shell
// around the planet, over its disc as well as past its limb.
//
// Lengths are in planet radii and positions are relative to its centre.
import bevy_pbr::render::mesh_functions::get_world_from_local;
import bevy_pbr::render::forward_io::VertexOutput;
import bevy_pbr::render::mesh_view_bindings::view;

// xyz = the Sun's render-space position, w = its illuminance (lux)
@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> sun: vec4<f32>;
// Air: rgb = scattering per radius at the surface, w = scale height
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var<uniform> rayleigh: vec4<f32>;
// Haze or dust: the same
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var<uniform> mie: vec4<f32>;
// Haze or dust: rgb = scattering plus absorption, w = forward bias of the
// phase function
@group(constants::MATERIAL_BIND_GROUP) @binding(3) var<uniform> mie_extinction: vec4<f32>;
// x = planet radius in mesh units, y = top of the air, z = strength of
// the light that haze scatters more than once
@group(constants::MATERIAL_BIND_GROUP) @binding(4) var<uniform> geometry: vec4<f32>;

const PI: f32 = 3.14159265;
const SAMPLES: i32 = 16;

// Distances along the ray to both crossings of a sphere (x > y: a miss).
fn sphere_crossings(origin: vec3<f32>, dir: vec3<f32>, radius: f32) -> vec2<f32> {
    let middle = -dot(origin, dir);
    let off_axis = origin + dir * middle;
    let half_squared = radius * radius - dot(off_axis, off_axis);
    if half_squared < 0.0 {
        return vec2(1.0, -1.0);
    }
    let half = sqrt(half_squared);
    return vec2(middle - half, middle + half);
}

// Density times length from a point to space, relative to the surface density:
// Schüler's approximation of the Chapman function (GPU Pro 3, 2012). A ray that
// dips into the planet gets a huge value, which is what casts its shadow.
fn air_to_space(radius: f32, cos_zenith: f32, scale_height: f32) -> f32 {
    let x = radius / scale_height;
    let c = sqrt(0.5 * PI * x);
    let density = exp((1.0 - radius) / scale_height);
    if cos_zenith >= 0.0 {
        return scale_height * density * c / ((c - 1.0) * cos_zenith + 1.0);
    }
    let lowest = x * sqrt(max(1.0 - cos_zenith * cos_zenith, 0.0));
    let lowest_density = exp(min(1.0 / scale_height - lowest, 20.0));
    return scale_height
        * (2.0 * sqrt(0.5 * PI * lowest) * lowest_density
            - density * c / (1.0 - (c - 1.0) * cos_zenith));
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> @location(0) vec4<f32> {
    let world_from_local = get_world_from_local(in.instance_index);
    let center = world_from_local[3].xyz;
    let radius = geometry.x * length(world_from_local[0].xyz);

    // The ray starts on the shell, not at the camera, so that its numbers stay
    // small however far away the planet is.
    let origin = (in.world_position.xyz - center) / radius;
    let from_camera = (in.world_position.xyz - view.world_position) / radius;
    let camera_distance = length(from_camera);
    let dir = from_camera / camera_distance;

    // One fragment per pixel: the near side from outside the shell, the far side
    // from within it.
    let camera_outside = length((view.world_position - center) / radius) > length(origin);
    if is_front != camera_outside {
        discard;
    }

    let air = sphere_crossings(origin, dir, geometry.y);
    let ground = sphere_crossings(origin, dir, 1.0);
    let start = max(air.x, -camera_distance);
    var end = air.y;
    let hits_ground = ground.x < ground.y && ground.x > start;
    if hits_ground {
        end = ground.x;
    }
    if end <= start {
        discard;
    }

    let to_sun = normalize(sun.xyz - center);
    var depth = vec3(0.0);
    var rayleigh_light = vec3(0.0);
    var mie_light = vec3(0.0);
    var mie_repeated = vec3(0.0);
    var near = start;
    for (var i = 1; i <= SAMPLES; i++) {
        // Steps shrink towards the ground, where the air is densest.
        let left = 1.0 - f32(i) / f32(SAMPLES);
        let far = end - (end - start) * select(left, left * left, hits_ground);
        let step = far - near;
        let position = origin + dir * (near + 0.5 * step);
        near = far;
        let r = length(position);
        let rayleigh_density = exp((1.0 - r) / rayleigh.w) * step;
        let mie_density = exp((1.0 - r) / mie.w) * step;
        let step_depth = rayleigh.rgb * rayleigh_density + mie_extinction.rgb * mie_density;

        let cos_zenith = dot(position, to_sun) / r;
        let sun_depth = rayleigh.rgb * air_to_space(r, cos_zenith, rayleigh.w)
            + mie_extinction.rgb * air_to_space(r, cos_zenith, mie.w);
        let light = exp(-(sun_depth + depth + 0.5 * step_depth));
        rayleigh_light += light * rayleigh_density;
        mie_light += light * mie_density;
        // Light scattered again gets through haze more easily and has lost its
        // direction (the octaves of Wrenninge et al. 2013, stopped at one).
        mie_repeated += sqrt(light) * mie_density;
        depth += step_depth;
    }

    // The share of the light that turns from the Sun's direction to the camera's.
    let mu = dot(dir, to_sun);
    let g = mie_extinction.w;
    let rayleigh_phase = 3.0 / (16.0 * PI) * (1.0 + mu * mu);
    let mie_phase = 3.0 / (8.0 * PI) * (1.0 - g * g) * (1.0 + mu * mu)
        / ((2.0 + g * g) * pow(1.0 + g * g - 2.0 * g * mu, 1.5));
    let scattered = rayleigh_light * rayleigh.rgb * rayleigh_phase + mie.rgb
        * (mie_light * mie_phase
            + geometry.z * mie_repeated * mie.rgb / mie_extinction.rgb / (4.0 * PI));

    // Premultiplied blending: the alpha is how much of what lies behind is lost.
    let transmittance = dot(exp(-depth), vec3(1.0 / 3.0));
    return vec4(scattered * sun.w * view.exposure, 1.0 - transmittance);
}
