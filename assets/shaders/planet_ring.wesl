import bevy_pbr::render::forward_io::VertexOutput;
import bevy_pbr::render::mesh_view_bindings::view;

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> tint: vec4<f32>;
// x = inner_radius (scene units, informational)
// y = outer_radius (scene units, informational)
// z = planet_radius (scene units — drives the umbra width)
// w = ring_brightness (overall multiplier on the lit term)
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var<uniform> params: vec4<f32>;
// x = forward scatter strength (sun behind ring, viewer in front)
// y = back scatter / opposition surge (sun behind viewer)
// z = specular strength
// w = ambient floor
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var<uniform> lighting: vec4<f32>;
// xyz = parent planet's render-space position
@group(constants::MATERIAL_BIND_GROUP) @binding(3) var<uniform> planet_position: vec4<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(4) var color_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(5) var color_sampler: sampler;
// xyz = the Sun's render-space position (floating origin: not the world origin)
@group(constants::MATERIAL_BIND_GROUP) @binding(6) var<uniform> sun_position: vec4<f32>;

fn safe_normalize(v: vec3<f32>) -> vec3<f32> {
    let len2 = max(dot(v, v), 1e-6);
    return v * inverseSqrt(len2);
}

// Sigmoid-style soft step that gives the lit/unlit transition a sharper but
// still smooth edge than a raw `max(dot, 0)`. `k` controls the sharpness.
fn sigmoid_terminator(x: f32, k: f32) -> f32 {
    return 1.0 / (1.0 + exp(-k * x));
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let render_pos = in.world_position.xyz;
    // Ring mesh normals point along +Z in local space; the ring is two-sided,
    // so use the absolute dot-product for lighting and pick whichever face
    // is currently pointing toward the sun.
    let raw_normal = safe_normalize(in.world_normal);

    let to_sun = safe_normalize(sun_position.xyz - render_pos);
    let to_view = safe_normalize(view.world_position - render_pos);

    // Sample the color/alpha strip radially. Bevy's annulus mesh has UV.x = 0 at
    // the inner edge and 1 at the outer edge; the standard solarsystemscope ring
    // texture is a 1-D radial strip, so collapse to vec2(uv.x, 0.5).
    let radial_uv = vec2<f32>(in.uv.x, 0.5);
    let tex_sample = textureSample(color_texture, color_sampler, radial_uv);
    let base_color = tex_sample.rgb * tint.rgb;
    let base_alpha = tex_sample.a * tint.a;

    // ---- Eclipse: cylindrical shadow cast by the planet onto the ring ----
    //
    // A fragment is in shadow when it lies beyond the planet along the sunlight
    // and close to the line from the Sun through the planet's centre. Measured
    // from the planet: from the Sun, the f32 rounding at Saturn's distance is
    // coarse enough to roughen the shadow's edge.
    let from_planet = render_pos - planet_position.xyz;
    let beyond = -dot(from_planet, to_sun);
    let perp_dist = length(from_planet + to_sun * beyond);

    let in_shadow_range = step(0.0, beyond);
    let umbra_radius = max(params.z, 1e-4);
    // Soft penumbra band: full shadow inside ~85% of the umbra, fading to
    // none at ~120% of it.
    let shadow_intensity = in_shadow_range
        * (1.0 - smoothstep(umbra_radius * 0.85, umbra_radius * 1.20, perp_dist));
    let illumination = 1.0 - shadow_intensity;

    // ---- Lambertian term with sigmoid-sharpened terminator ----
    let n_dot_l_signed = dot(raw_normal, to_sun);
    let n_dot_l = abs(n_dot_l_signed);
    // Soft transition centred around n_dot_l ~ 0.05 so the unlit face fades in.
    let sharpened = sigmoid_terminator(n_dot_l - 0.05, 18.0);
    let lit = sharpened * n_dot_l * illumination;

    // ---- View-dependent scatter ----
    // Forward scatter: when the viewer is on the opposite side of the ring
    // from the sun, fine particles glow as light is scattered through them.
    let forward = max(-dot(to_view, to_sun), 0.0);
    let forward_scatter = pow(forward, 3.5) * lighting.x * base_alpha;

    // Back scatter / opposition surge: when the sun is behind the viewer,
    // ring particles light up brightly along that line of sight.
    let back = max(dot(to_view, to_sun), 0.0);
    let back_scatter = pow(back, 6.0) * lighting.y * illumination;

    // ---- Narrow specular off icy particles ----
    let half_dir = safe_normalize(to_sun + to_view);
    let spec_dot = abs(dot(raw_normal, half_dir));
    let specular = pow(spec_dot, 48.0) * lighting.z * illumination;

    let ambient = lighting.w;
    let intensity = lit * params.w + ambient + back_scatter + specular + forward_scatter;
    let color = base_color * intensity;

    // Fade alpha slightly inside the planet shadow so the dark band reads
    // as a true gap rather than just dimmed material, and lift alpha a touch
    // along the back-scatter peak for the bright opposition surge.
    let alpha = clamp(
        base_alpha * (illumination * 0.85 + 0.15) + back_scatter * 0.35,
        0.0,
        1.0,
    );

    return vec4(color, alpha);
}
