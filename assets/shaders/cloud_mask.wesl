// Fragment shader of `CloudMaskMaterial` (materials.rs): StandardMaterial
// lighting for a white cloud layer whose opacity is the map's brightness. The
// material is alpha-blended, so it never runs in the prepass and only the
// forward path is needed here.
import bevy_pbr::render::forward_io::{VertexOutput, FragmentOutput};
import bevy_pbr::render::pbr_fragment::pbr_input_from_standard_material;
import bevy_pbr::render::pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing};

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> opacity: f32;

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    let cover = pbr_input.material.base_color.r;
    pbr_input.material.base_color = vec4<f32>(1.0, 1.0, 1.0, cover * opacity);

    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
