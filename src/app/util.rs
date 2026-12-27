use bevy::asset::RenderAssetUsages;
use bevy::image::{Image, ImageSampler};
use bevy::math::DVec3;
use bevy::prelude::*;
use bevy::render::render_resource::{
    Extent3d, TextureDimension, TextureFormat, TextureViewDescriptor, TextureViewDimension,
};
use std::borrow::Cow;
use std::f32::consts::PI;
use std::path::{Path, PathBuf};

pub(super) fn sphere_mesh(
    meshes: &mut Assets<Mesh>,
    radius: f32,
    subdivisions: u32,
) -> Handle<Mesh> {
    let h_segments = subdivisions.max(16);
    let v_segments = (subdivisions / 2).max(8);
    meshes.add(Sphere::new(radius).mesh().uv(h_segments, v_segments))
}

pub(super) fn format_simulation_speed(multiplier: f64) -> String {
    if (multiplier - 1.0).abs() < 0.000_5 {
        "1.00x realtime".to_string()
    } else if multiplier >= 1000.0 {
        format!("{multiplier:.0}x realtime")
    } else if multiplier >= 10.0 {
        format!("{multiplier:.1}x realtime")
    } else {
        format!("{multiplier:.2}x realtime")
    }
}

pub(super) fn resolve_assets_root() -> PathBuf {
    if let Some(assets_root) = assets_root_from_env() {
        return assets_root;
    }

    if let Ok(exe_path) = std::env::current_exe()
        && let Some(assets_root) = assets_root_from_executable(&exe_path)
    {
        return assets_root;
    }

    Path::new(env!("CARGO_MANIFEST_DIR")).join("assets")
}

fn assets_root_from_env() -> Option<PathBuf> {
    let configured = std::env::var_os("SOLAR_NAVIGATOR_ASSETS")?;
    let candidate = PathBuf::from(configured);
    candidate.is_dir().then_some(candidate)
}

fn assets_root_from_executable(exe_path: &Path) -> Option<PathBuf> {
    if let Some(bundle_assets) = macos_bundle_assets(exe_path)
        && bundle_assets.is_dir()
    {
        return Some(bundle_assets);
    }

    let exe_dir = exe_path.parent()?;
    let candidates = [
        exe_dir.join("assets"),
        exe_dir.join("..").join("assets"),
        exe_dir.join("..").join("..").join("assets"),
        exe_dir
            .join("..")
            .join("share")
            .join("solar-navigator")
            .join("assets"),
    ];

    candidates.into_iter().find(|candidate| candidate.is_dir())
}

#[cfg(target_os = "macos")]
fn macos_bundle_assets(exe_path: &Path) -> Option<PathBuf> {
    let macos_dir = exe_path.parent()?;
    if macos_dir.file_name().and_then(|name| name.to_str()) != Some("MacOS") {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    Some(contents_dir.join("Resources").join("assets"))
}

#[cfg(not(target_os = "macos"))]
fn macos_bundle_assets(_exe_path: &Path) -> Option<PathBuf> {
    None
}

pub(super) fn color_from_rgba(value: [f32; 4]) -> Color {
    Color::srgba(value[0], value[1], value[2], value[3])
}

pub(super) fn linear_from_rgb(value: [f32; 3]) -> LinearRgba {
    LinearRgba::rgb(value[0], value[1], value[2])
}

pub(super) fn equirectangular_to_cubemap_image(source: &Image, face_size: u32) -> Option<Image> {
    if face_size == 0 {
        return None;
    }

    let (src_width, src_height, src_data) = image_to_rgba8_data(source)?;
    if src_width == 0 || src_height == 0 {
        return None;
    }

    let face_pixel_count = (face_size * face_size) as usize;
    let mut cubemap_data = vec![0_u8; face_pixel_count * 6 * 4];

    for face in 0..6_u32 {
        for y in 0..face_size {
            for x in 0..face_size {
                let s = (2.0 * (x as f32 + 0.5) / face_size as f32) - 1.0;
                let t = (2.0 * (y as f32 + 0.5) / face_size as f32) - 1.0;
                let direction = cubemap_face_direction(face, s, t).normalize_or_zero();

                // Where the sky sphere (`sphere_mesh`, a Bevy UV sphere) draws
                // this direction: u = 0 on +X growing about +Z, v = 0 at +Z.
                // Any other layout lights the scene from a rotated sky.
                let u = (direction.y.atan2(direction.x) / (2.0 * PI)).rem_euclid(1.0);
                let v = (0.5 - direction.z.asin() / PI).clamp(0.0, 1.0);

                let src_x = ((u * src_width as f32) as u32).min(src_width.saturating_sub(1));
                let src_y = ((v * src_height as f32) as u32).min(src_height.saturating_sub(1));
                let src_index = (src_y as usize * src_width as usize + src_x as usize) * 4;

                let dst_layer_row = face * face_size + y;
                let dst_index = (dst_layer_row as usize * face_size as usize + x as usize) * 4;
                cubemap_data[dst_index..dst_index + 4]
                    .copy_from_slice(&src_data[src_index..src_index + 4]);
            }
        }
    }

    let mut image = Image::new(
        Extent3d {
            width: face_size,
            height: face_size * 6,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        cubemap_data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );
    image.sampler = ImageSampler::linear();
    image.reinterpret_stacked_2d_as_array(6).ok()?;
    image.texture_view_descriptor = Some(TextureViewDescriptor {
        dimension: Some(TextureViewDimension::Cube),
        ..default()
    });

    Some(image)
}

/// The image's pixels as tightly packed RGBA8, borrowed when they already
/// are (the 8K backdrop is 134 MB and this runs on the main thread, so a
/// copy was a visible startup hitch) and converted otherwise.
fn image_to_rgba8_data(image: &Image) -> Option<(u32, u32, Cow<'_, [u8]>)> {
    match image.texture_descriptor.format {
        TextureFormat::Rgba8Unorm | TextureFormat::Rgba8UnormSrgb => Some((
            image.width(),
            image.height(),
            Cow::Borrowed(image.data.as_deref()?),
        )),
        _ => {
            let converted = image.convert(TextureFormat::Rgba8UnormSrgb)?;
            let (width, height) = (converted.width(), converted.height());
            Some((width, height, Cow::Owned(converted.data?)))
        }
    }
}

fn cubemap_face_direction(face: u32, s: f32, t: f32) -> Vec3 {
    match face {
        // +X
        0 => Vec3::new(1.0, -t, -s),
        // -X
        1 => Vec3::new(-1.0, -t, s),
        // +Y
        2 => Vec3::new(s, 1.0, t),
        // -Y
        3 => Vec3::new(s, -1.0, -t),
        // +Z
        4 => Vec3::new(s, -t, 1.0),
        // -Z
        _ => Vec3::new(-s, -t, -1.0),
    }
}

/// Deterministic LCG (Knuth MMIX constants) returning a value in
/// `[0, 1]`, so the asteroid belt looks the same on every run.
pub(super) fn random01(seed: &mut u64) -> f32 {
    *seed = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    ((*seed >> 32) as u32) as f32 / u32::MAX as f32
}

/// Pick the best on-disk variant for a configured texture filename, preferring
/// a same-stem GPU-compressed container (block-compressed + mipmapped) over the
/// original image. Order: `.ktx2` → `.dds` → the configured file. Returns the
/// asset-relative path to load (e.g. `"textures/earth.ktx2"`), or `None` if no
/// variant is present on disk.
///
/// This lets the renderer transparently use compressed textures when they have
/// been generated (see `examples/compress_textures.rs`) while still working with
/// the plain `.jpg`/`.png` downloads when they have not.
pub(super) fn resolve_texture_load_path(texture_dir: &Path, file: &str) -> Option<String> {
    if let Some(stem) = Path::new(file).file_stem().and_then(|s| s.to_str()) {
        for ext in ["ktx2", "dds"] {
            let candidate = format!("{stem}.{ext}");
            if texture_dir.join(&candidate).is_file() {
                return Some(format!("textures/{candidate}"));
            }
        }
    }
    if texture_dir.join(file).is_file() {
        return Some(format!("textures/{file}"));
    }
    None
}

/// Convert a heliocentric position from the ECLIPJ2000 frame (SPICE convention,
/// Z = ecliptic north, right-handed) to Bevy scene space (Y-up, right-handed).
///
/// The mapping is: scene X = spice X, scene Y = spice Z, scene Z = –spice Y.
/// `scale` is multiplied into every component (e.g. AU_TO_SCENE_UNITS).
pub(super) fn eclipj2000_to_scene(au: [f64; 3], scale: f64) -> DVec3 {
    DVec3::new(au[0] * scale, au[2] * scale, -au[1] * scale)
}

#[cfg(test)]
mod tests {
    use super::{
        assets_root_from_executable, equirectangular_to_cubemap_image, format_simulation_speed,
        resolve_texture_load_path,
    };
    use bevy::asset::RenderAssetUsages;
    use bevy::image::Image;
    use bevy::render::render_resource::{
        Extent3d, TextureDimension, TextureFormat, TextureViewDimension,
    };
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn format_simulation_speed_formats_near_realtime_with_two_decimals() {
        assert_eq!(format_simulation_speed(1.0), "1.00x realtime");
        assert_eq!(format_simulation_speed(1.0004), "1.00x realtime");
        assert_eq!(format_simulation_speed(9.876), "9.88x realtime");
    }

    #[test]
    fn format_simulation_speed_formats_tens_with_one_decimal() {
        assert_eq!(format_simulation_speed(10.25), "10.2x realtime");
        assert_eq!(format_simulation_speed(542.67), "542.7x realtime");
    }

    #[test]
    fn format_simulation_speed_formats_thousands_without_decimals() {
        assert_eq!(format_simulation_speed(1000.0), "1000x realtime");
        assert_eq!(format_simulation_speed(1234.5), "1234x realtime");
    }

    #[test]
    fn equirectangular_conversion_generates_cube_view() {
        let source = Image::new(
            Extent3d {
                width: 4,
                height: 2,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            vec![
                255, 0, 0, 255, 255, 128, 0, 255, 255, 255, 0, 255, 0, 255, 0, 255, 0, 255, 255,
                255, 0, 128, 255, 255, 0, 0, 255, 255, 128, 0, 255, 255,
            ],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        );

        let cubemap = equirectangular_to_cubemap_image(&source, 4)
            .expect("expected equirectangular image to convert");
        assert_eq!(cubemap.width(), 4);
        assert_eq!(cubemap.height(), 4);
        assert_eq!(cubemap.texture_descriptor.size.depth_or_array_layers, 6);
        assert_eq!(
            cubemap
                .texture_view_descriptor
                .as_ref()
                .and_then(|descriptor| descriptor.dimension),
            Some(TextureViewDimension::Cube)
        );
    }

    #[test]
    fn cubemap_poles_follow_the_sky_sphere() {
        // Top map row red, bottom row blue: the sky sphere draws them at its
        // +Z and -Z poles, so those cube faces (layers 4 and 5) must match.
        let source = Image::new(
            Extent3d {
                width: 2,
                height: 2,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            vec![
                255, 0, 0, 255, 255, 0, 0, 255, 0, 0, 255, 255, 0, 0, 255, 255,
            ],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        );
        let cubemap = equirectangular_to_cubemap_image(&source, 2).unwrap();
        let data = cubemap.data.as_ref().unwrap();
        let face = |layer: usize| &data[layer * 16..layer * 16 + 4];
        assert_eq!(face(4), [255, 0, 0, 255]);
        assert_eq!(face(5), [0, 0, 255, 255]);
    }

    #[test]
    fn assets_root_from_executable_finds_sibling_assets_directory() {
        let temp_root = unique_temp_path("assets-root");
        let binary_dir = temp_root.join("bin");
        let assets_dir = binary_dir.join("assets");
        fs::create_dir_all(&assets_dir).expect("failed to create test assets directory");

        let executable = binary_dir.join("solar-navigator");
        let resolved = assets_root_from_executable(&executable);
        assert_eq!(resolved, Some(assets_dir));

        let _ = fs::remove_dir_all(&temp_root);
    }

    #[test]
    fn resolve_texture_load_path_prefers_compressed_variants() {
        let root = unique_temp_path("texture-resolve");
        fs::create_dir_all(&root).expect("create temp texture dir");

        // Only the original present → use it.
        fs::write(root.join("earth.jpg"), b"jpg").unwrap();
        assert_eq!(
            resolve_texture_load_path(&root, "earth.jpg"),
            Some("textures/earth.jpg".to_string())
        );

        // A .dds is preferred over the plain image.
        fs::write(root.join("earth.dds"), b"dds").unwrap();
        assert_eq!(
            resolve_texture_load_path(&root, "earth.jpg"),
            Some("textures/earth.dds".to_string())
        );

        // A .ktx2 is preferred over everything else.
        fs::write(root.join("earth.ktx2"), b"ktx2").unwrap();
        assert_eq!(
            resolve_texture_load_path(&root, "earth.jpg"),
            Some("textures/earth.ktx2".to_string())
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_texture_load_path_returns_none_when_absent() {
        let root = unique_temp_path("texture-missing");
        fs::create_dir_all(&root).expect("create temp texture dir");
        assert_eq!(resolve_texture_load_path(&root, "venus.jpg"), None);
        let _ = fs::remove_dir_all(&root);
    }

    fn unique_temp_path(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock should be after epoch")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "solar-navigator-{prefix}-{}-{nanos}",
            std::process::id()
        ))
    }
}
