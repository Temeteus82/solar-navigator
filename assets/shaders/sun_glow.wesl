// Fragment shader of `SunGlowMaterial` (materials.rs): the Sun's corona, added
// over whatever lies behind it. Drawn on the far side of a shell around the Sun,
// so that it works from inside the shell too; the Sun's disc hides its middle.
//
// Lengths are in solar radii and positions are relative to the Sun's centre.
import bevy_pbr::render::mesh_functions::get_world_from_local;
import bevy_pbr::render::forward_io::VertexOutput;
import bevy_pbr::render::mesh_view_bindings::view;

// rgb = light at the edge of the disc, w = the Sun's radius in mesh units
@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> light: vec4<f32>;
// x = where the glow ends
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var<uniform> extent: vec4<f32>;

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let world_from_local = get_world_from_local(in.instance_index);
    let radius = light.w * length(world_from_local[0].xyz);
    let camera = (view.world_position - world_from_local[3].xyz) / radius;
    let dir = normalize(in.world_position.xyz - view.world_position);

    // Where the line of sight passes closest to the Sun, `ahead` of the camera.
    let ahead = -dot(camera, dir);
    let closest = max(length(camera + dir * max(ahead, 0.0)), 1.0);
    // The share of the glow along that line that is in front of the camera.
    let in_front = 0.5 + 0.5 * ahead / length(vec2(ahead, closest));

    // Steep close to the Sun, slow further out, like the real corona's.
    let falloff = 0.6 * pow(closest, -18.0) + 0.1 * pow(closest, -4.0);
    let fade = 1.0 - smoothstep(1.0, extent.x, closest);
    return vec4(light.rgb * falloff * fade * in_front, 0.0);
}
