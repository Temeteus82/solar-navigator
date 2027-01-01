use super::types::{BodySpec, SUNLIGHT_LUX, ScatteringSpec};
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{
    ExtendedMaterial, Material, MaterialExtension, MaterialPipeline, MaterialPipelineKey,
};
use bevy::prelude::*;
use bevy::reflect::TypePath;
use bevy::render::render_resource::{
    AsBindGroup, Face, RenderPipelineDescriptor, SpecializedMeshPipelineError,
};
use bevy::shader::ShaderRef;

#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub(super) struct PlanetAtmosphereMaterial {
    #[uniform(0)]
    pub(super) tint: LinearRgba,
    #[uniform(1)]
    pub(super) params: Vec4,
    /// xyz = the Sun's render-space position (it sits at `-RenderOrigin`
    /// under the floating origin); w unused. Refreshed every frame by
    /// `render::sync_shader_sun_positions`.
    #[uniform(2)]
    pub(super) sun_position: Vec4,
    /// x = `-dot(normal, view)` where a ray grazing the planet's limb leaves
    /// the shell, `sqrt(1 - 1/scale^2)` for a shell `scale` planet radii out
    /// (the same from any viewing distance); yzw unused. The shader fades the
    /// glow from there to the shell's silhouette.
    #[uniform(3)]
    pub(super) shell: Vec4,
}

impl Material for PlanetAtmosphereMaterial {
    fn fragment_shader() -> ShaderRef {
        "shaders/planet_atmosphere.wesl".into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Add
    }

    fn enable_shadows() -> bool {
        false
    }

    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.primitive.cull_mode = Some(Face::Front);

        if let Some(depth_stencil) = descriptor.depth_stencil.as_mut() {
            depth_stencil.depth_write_enabled = Some(false);
        }

        Ok(())
    }
}

/// Air drawn by adding up scattered sunlight along the line of sight
/// (`BodySpec::scattering`). Lengths in the uniforms are in planet radii.
#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub(super) struct ScatteringMaterial {
    /// xyz = the Sun's render-space position, refreshed every frame by
    /// `render::sync_shader_sun_positions`; w = its illuminance (lux).
    #[uniform(0)]
    pub(super) sun: Vec4,
    /// xyz = scattering per radius at the surface for RGB, w = scale height.
    #[uniform(1)]
    pub(super) rayleigh: Vec4,
    /// The same for haze or dust.
    #[uniform(2)]
    pub(super) mie: Vec4,
    /// xyz = haze scattering plus absorption, w = its forward bias.
    #[uniform(3)]
    pub(super) mie_extinction: Vec4,
    /// x = the planet's radius in mesh units, y = top of the air, z = strength
    /// of repeated scattering.
    #[uniform(4)]
    pub(super) geometry: Vec4,
    /// Places it among the body's other translucent layers, which share its
    /// centre and so would tie in the back-to-front order: after (positive) a
    /// cloud shell, before (negative) rings.
    pub(super) sort_bias: f32,
}

impl ScatteringMaterial {
    /// Real air is about a pixel thick per scale height when a planet fills the
    /// view, so it is drawn this much taller, and thinner to match: looking
    /// straight down, it is as clear as the real thing.
    const HEIGHT_EXAGGERATION: f32 = 2.0;
    /// Where the air is taken to end, in scale heights.
    const TOP_SCALE_HEIGHTS: f32 = 10.0;
    /// Strength of light scattered more than once by `thick_haze`, set by eye: at
    /// 1 a hazy limb outshines the sunlit ground.
    const REPEATED_SCATTERING: f32 = 0.4;
    /// The shell's mesh over the top of the air, so that its flat facets stay
    /// outside it.
    const MESH_MARGIN: f32 = 1.005;

    pub(super) fn new(air: &ScatteringSpec, body: &BodySpec) -> Self {
        let radius_km = body.physical_radius_km as f32;
        let density = radius_km / Self::HEIGHT_EXAGGERATION;
        let height = Self::HEIGHT_EXAGGERATION / radius_km;
        let top_km = air.rayleigh_scale_height_km.max(air.mie_scale_height_km);
        let mut mie = Vec3::from(air.mie_per_km);
        let mut mie_extinction = Vec3::from(air.mie_extinction_per_km);
        let mut forward_bias = air.mie_forward_bias;
        if air.thick_haze {
            // Light scattered almost straight ahead carries on as if it had not
            // been (the delta-Eddington scaling of Joseph et al. 1976).
            let ahead = forward_bias * forward_bias;
            mie_extinction -= mie * ahead;
            mie *= 1.0 - ahead;
            forward_bias /= 1.0 + forward_bias;
        }
        Self {
            sun: Vec3::ZERO.extend(SUNLIGHT_LUX),
            rayleigh: (Vec3::from(air.rayleigh_per_km) * density)
                .extend(air.rayleigh_scale_height_km * height),
            mie: (mie * density).extend(air.mie_scale_height_km * height),
            mie_extinction: (mie_extinction * density).extend(forward_bias),
            geometry: Vec4::new(
                body.visual_radius,
                1.0 + Self::TOP_SCALE_HEIGHTS * top_km * height,
                if air.thick_haze {
                    Self::REPEATED_SCATTERING
                } else {
                    0.0
                },
                0.0,
            ),
            sort_bias: if body.rings.is_some() { -1e-3 } else { 1e-3 },
        }
    }

    /// Radius of the sphere mesh to draw it on.
    pub(super) fn mesh_radius(&self) -> f32 {
        self.geometry.x * self.geometry.y * Self::MESH_MARGIN
    }
}

impl Material for ScatteringMaterial {
    fn fragment_shader() -> ShaderRef {
        "shaders/atmosphere_scattering.wesl".into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Premultiplied
    }

    fn depth_bias(&self) -> f32 {
        self.sort_bias
    }

    fn enable_shadows() -> bool {
        false
    }

    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        // The shader picks the side to draw: it depends on where the camera is.
        descriptor.primitive.cull_mode = None;
        Ok(())
    }
}

/// Custom planetary-ring material: samples a radial color/alpha strip and
/// computes its own lighting in WESL — Lambert + sigmoid terminator,
/// cylindrical eclipse from the parent planet, plus forward / back scatter
/// terms that capture the way real ring particles respond to the sun.
///
/// Coordinate convention: the shader works heliocentrically. `sun_position`
/// is the Sun's render-space position (refreshed each frame by
/// `render::sync_shader_sun_positions`), which it subtracts from each
/// fragment's render-space position. `planet_position.xyz` is the parent
/// planet's render-space centre, updated each frame from
/// `BodyRuntime::positions` by `simulation::sync_ring_material_uniforms`.
#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub(super) struct PlanetRingMaterial {
    #[uniform(0)]
    pub(super) tint: LinearRgba,
    /// x = inner_radius (scene units, unused in shader but kept for parity)
    /// y = outer_radius (scene units, ditto)
    /// z = planet_radius (scene units — drives the umbra width)
    /// w = ring_brightness (overall multiplier on the lit term)
    #[uniform(1)]
    pub(super) params: Vec4,
    /// x = forward scatter strength (sun behind ring, viewer in front)
    /// y = back scatter / opposition surge (sun behind viewer)
    /// z = specular strength (icy particle highlight)
    /// w = ambient floor (so the unlit side isn't pitch-black)
    #[uniform(2)]
    pub(super) lighting: Vec4,
    /// xyz = parent planet's render-space position; w unused.
    #[uniform(3)]
    pub(super) planet_position: Vec4,
    #[texture(4)]
    #[sampler(5)]
    pub(super) color_texture: Handle<Image>,
    /// xyz = the Sun's render-space position; w unused.
    #[uniform(6)]
    pub(super) sun_position: Vec4,
}

impl Material for PlanetRingMaterial {
    fn fragment_shader() -> ShaderRef {
        "shaders/planet_ring.wesl".into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Blend
    }

    fn enable_shadows() -> bool {
        false
    }

    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        // Render both faces of the disc so the ring is visible from above and below.
        descriptor.primitive.cull_mode = None;

        if let Some(depth_stencil) = descriptor.depth_stencil.as_mut() {
            depth_stencil.depth_write_enabled = Some(false);
        }

        Ok(())
    }
}

/// A weather cloud shell (`CloudKind::Weather`): the base material's lit PBR
/// shading, but white, with the map's brightness as its opacity, so a cloud
/// map's black clear sky shows the surface below. Reads the red channel, which
/// covers both the greyscale Solar System Scope map and the single-channel
/// daily mask `clouds.rs` builds.
pub(super) type CloudMaskMaterial = ExtendedMaterial<StandardMaterial, CloudMask>;

#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub(super) struct CloudMask {
    /// Opacity of a fully white texel; scales the whole layer.
    #[uniform(100)]
    pub(super) opacity: f32,
}

impl MaterialExtension for CloudMask {
    fn fragment_shader() -> ShaderRef {
        "shaders/cloud_mask.wesl".into()
    }

    fn alpha_mode() -> Option<AlphaMode> {
        Some(AlphaMode::Blend)
    }

    fn enable_shadows() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::super::types::{
        AU_TO_SCENE_UNITS, BODIES, RingSpec, drawn_size_factor, pole_rotation,
    };
    use super::super::util::eclipj2000_to_scene;
    use super::ScatteringMaterial;
    use crate::ephemeris::heliocentric_orbit;
    use bevy::math::DVec3;
    use bevy::prelude::*;
    use std::f64::consts::TAU;

    /// `shadow_intensity` of `planet_ring.wesl`, in the shader's own precision.
    fn shader_shadow(render_pos: Vec3, sun: Vec3, planet: Vec3, planet_radius: f32) -> f32 {
        let to_sun = (sun - render_pos).normalize();
        let from_planet = render_pos - planet;
        let beyond = -from_planet.dot(to_sun);
        let perp_dist = (from_planet + to_sun * beyond).length();
        if beyond < 0.0 {
            return 0.0;
        }
        let t = ((perp_dist - planet_radius * 0.85) / (planet_radius * 0.35)).clamp(0.0, 1.0);
        1.0 - t * t * (3.0 - 2.0 * t)
    }

    /// The same shadow with everything in f64.
    fn exact_shadow(world_pos: DVec3, planet: DVec3, planet_radius: f64) -> f64 {
        let frag_dist = world_pos.length();
        let frag_dir = world_pos / frag_dist;
        let t_closest = planet.dot(frag_dir);
        let perp_dist = (planet - frag_dir * t_closest).length();
        if t_closest < 0.0 || t_closest > frag_dist {
            return 0.0;
        }
        let t = ((perp_dist - planet_radius * 0.85) / (planet_radius * 0.35)).clamp(0.0, 1.0);
        1.0 - t * t * (3.0 - 2.0 * t)
    }

    #[test]
    fn scattering_shell_mesh_stays_outside_the_air() {
        for body in &BODIES {
            let Some(air) = &body.scattering else {
                continue;
            };
            let material = ScatteringMaterial::new(air, body);
            // The middle of a UV sphere's facet is this much nearer the centre.
            let facet = (std::f32::consts::PI / body.mesh_subdivisions as f32)
                .cos()
                .powi(2);
            assert!(
                material.mesh_radius() * facet > material.geometry.x * material.geometry.y,
                "{}'s facets cut into its air",
                body.display_name
            );
        }
    }

    #[test]
    fn ring_shadow_is_smooth_at_true_scale() {
        let shader = include_str!("../../assets/shaders/planet_ring.wesl");
        assert!(
            shader.contains("let perp_dist = length(from_planet + to_sun * beyond);"),
            "the shader's shadow changed: update `shader_shadow` to match"
        );

        let saturn = BODIES.iter().find(|b| b.display_name == "Saturn").unwrap();
        let RingSpec {
            inner_radius,
            outer_radius,
        } = saturn.rings.unwrap();
        let size = f64::from(drawn_size_factor(saturn, true));
        let radius = f64::from(saturn.visual_radius) * size;
        let orbit = heliocentric_orbit(saturn.spice_target, 20_809.0).unwrap();
        let planet = eclipj2000_to_scene(orbit.position_au(), AU_TO_SCENE_UNITS);
        let tilt = pole_rotation(saturn).as_dquat();
        let eye = planet + tilt * DVec3::new(0.0, 2.0, 1.2) * radius;

        let mut worst = 0.0_f64;
        for angle in 0..1_440 {
            let (sin, cos) = (f64::from(angle) / 1_440.0 * TAU).sin_cos();
            for step in 0..=100 {
                let across = f64::from(step) / 100.0;
                let ring_radius =
                    f64::from(inner_radius).lerp(f64::from(outer_radius), across) * size;
                let point = planet + tilt * DVec3::new(cos, sin, 0.0) * ring_radius;
                // The inputs the shader gets, all relative to the camera.
                let shaded = shader_shadow(
                    (point - eye).as_vec3(),
                    (-eye).as_vec3(),
                    (planet - eye).as_vec3(),
                    radius as f32,
                );
                worst = worst.max((f64::from(shaded) - exact_shadow(point, planet, radius)).abs());
            }
        }
        // One step of an 8-bit display.
        assert!(worst < 1.0 / 255.0, "shadow is off by up to {worst:.4}");
    }
}
