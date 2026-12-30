//! Earth's clouds from NASA's daily satellite imagery (SPICE build only: the
//! portable build carries no HTTP client).
//!
//! The source is NASA GIBS: the VIIRS (NOAA-20) band I5 infrared brightness
//! temperature, day and night passes. Cloud tops are cold, so a temperature
//! ramp gives each texel's cloud cover, by night as well as by day. The
//! drawbacks are physical, not bugs: low warm cloud is missed, and very cold
//! ground (Antarctica, Greenland, Siberia in winter) reads as cloud.
//!
//! The servers are public and shared, so this is built to ask for little:
//! - one date per launch, the UTC day before launch (that day's mosaic is
//!   complete), never a simulated date — moving the clock fetches nothing;
//! - a disk cache keyed by that date, so at most one fetch per day per machine,
//!   and none when the file is already there;
//! - one background task making two requests one after the other, no retries;
//!   a failure leaves the static `earth_clouds.png` in place until next launch.

use super::materials::CloudMaskMaterial;
use super::types::SimulationEpoch;
use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::tasks::{AsyncComputeTaskPool, Task, futures_lite::future};
use chrono::{Days, NaiveDate};
use image::{GrayImage, ImageFormat, Luma, RgbaImage};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

const GIBS_WMS: &str = "https://gibs.earthdata.nasa.gov/wms/epsg4326/best/wms.cgi";
const DAY_LAYER: &str = "VIIRS_NOAA20_Brightness_Temp_BandI5_Day";
const NIGHT_LAYER: &str = "VIIRS_NOAA20_Brightness_Temp_BandI5_Night";
// The whole globe in one request per layer. 8192x4096 also works but takes the
// server ~3x as long, for a layer seen through a translucent shell.
const WIDTH: u32 = 4096;
const HEIGHT: u32 = 2048;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const DAYS_KEPT: usize = 7;
/// Below this share of texels with data, the day is not processed yet.
const MIN_COVERAGE: f32 = 0.5;
// Temperature ramp from clear (warmer) to full cloud cover (colder). Tuning
// knobs: lower `CLEAR_KELVIN` to drop more low cloud and cold ground.
const CLEAR_KELVIN: f32 = 280.0;
const OVERCAST_KELVIN: f32 = 235.0;

// GIBS colours band I5 with this 255-step palette, entry `i` covering
// `180 + (i + 0.5) * 160 / 255` K (within 0.1 K of every entry's published
// range). Copied from https://gibs.earthdata.nasa.gov/colormaps/v1.3/VIIRS_Brightness_Temp_BandI5.xml
// so no request is spent on it; GIBS's 0,0,0 no-data entry is transparent and
// never matched.
const PALETTE_MIN_KELVIN: f32 = 180.0;
const PALETTE_SPAN_KELVIN: f32 = 160.0;
#[rustfmt::skip]
const PALETTE: [[u8; 3]; 255] = [
    [0, 0, 22], [1, 2, 27], [3, 4, 32], [4, 7, 38], [5, 9, 43], [6, 11, 48], [8, 13, 53],
    [9, 15, 58], [10, 18, 64], [11, 20, 69], [13, 22, 74], [14, 24, 79], [15, 26, 84], [16, 28, 89],
    [18, 31, 95], [19, 33, 100], [20, 35, 105], [21, 36, 106], [23, 37, 107], [24, 38, 108],
    [25, 39, 109], [27, 39, 110], [28, 40, 111], [29, 41, 112], [31, 42, 114], [32, 43, 115],
    [33, 44, 116], [34, 45, 117], [36, 46, 118], [37, 46, 119], [38, 47, 120], [40, 48, 121],
    [41, 49, 122], [42, 50, 123], [44, 51, 124], [45, 51, 125], [46, 52, 126], [47, 53, 127],
    [49, 54, 128], [50, 55, 129], [51, 56, 130], [52, 56, 131], [54, 57, 132], [55, 58, 133],
    [56, 59, 134], [57, 60, 135], [59, 60, 136], [60, 61, 137], [61, 62, 138], [63, 63, 138],
    [64, 63, 139], [66, 64, 139], [68, 65, 140], [69, 65, 140], [71, 66, 140], [73, 67, 141],
    [75, 68, 141], [76, 68, 141], [78, 69, 142], [80, 70, 142], [81, 70, 143], [83, 71, 143],
    [85, 72, 143], [86, 72, 144], [88, 73, 144], [90, 74, 144], [92, 74, 145], [93, 75, 145],
    [95, 76, 145], [97, 76, 145], [99, 77, 146], [100, 78, 146], [102, 79, 146], [104, 79, 146],
    [106, 80, 147], [107, 81, 147], [109, 81, 147], [111, 82, 147], [113, 83, 148], [114, 83, 148],
    [116, 84, 148], [118, 85, 148], [120, 86, 149], [121, 86, 149], [123, 87, 149], [125, 88, 149],
    [127, 89, 150], [129, 89, 150], [131, 90, 150], [132, 91, 150], [134, 92, 151], [136, 92, 151],
    [138, 93, 151], [140, 94, 151], [141, 95, 152], [143, 95, 152], [145, 96, 152], [146, 97, 152],
    [148, 97, 152], [149, 98, 151], [150, 99, 151], [151, 99, 151], [153, 100, 151],
    [154, 101, 150], [155, 102, 150], [156, 102, 150], [158, 103, 150], [159, 104, 149],
    [160, 104, 149], [161, 105, 149], [163, 106, 149], [164, 106, 148], [165, 107, 148],
    [166, 108, 148], [167, 108, 147], [168, 109, 147], [169, 110, 147], [170, 110, 146],
    [171, 111, 146], [172, 112, 145], [173, 113, 145], [174, 113, 145], [175, 114, 144],
    [176, 115, 144], [177, 115, 144], [178, 116, 143], [179, 117, 143], [180, 117, 142],
    [181, 118, 142], [182, 119, 142], [183, 119, 141], [184, 120, 141], [185, 121, 141],
    [186, 121, 140], [187, 122, 140], [188, 122, 139], [189, 123, 139], [190, 124, 139],
    [191, 124, 138], [192, 125, 138], [193, 126, 138], [194, 126, 137], [195, 127, 137],
    [196, 127, 136], [197, 128, 136], [198, 130, 137], [199, 131, 137], [200, 133, 138],
    [201, 134, 139], [202, 136, 139], [203, 137, 140], [204, 139, 140], [206, 141, 141],
    [207, 142, 142], [208, 144, 142], [209, 145, 143], [210, 147, 144], [211, 148, 144],
    [212, 150, 145], [213, 151, 145], [214, 153, 146], [215, 155, 147], [216, 157, 149],
    [217, 160, 150], [218, 162, 152], [219, 164, 153], [220, 166, 155], [221, 168, 156],
    [222, 171, 158], [223, 173, 159], [224, 175, 160], [225, 177, 162], [226, 179, 163],
    [227, 181, 165], [228, 184, 166], [229, 186, 168], [230, 188, 169], [231, 190, 170],
    [232, 192, 172], [233, 194, 173], [234, 197, 175], [235, 199, 176], [236, 201, 177],
    [237, 203, 179], [238, 205, 180], [238, 207, 181], [239, 209, 183], [240, 211, 184],
    [241, 214, 186], [242, 216, 187], [243, 218, 188], [244, 220, 190], [245, 222, 191],
    [246, 225, 193], [248, 227, 194], [249, 230, 196], [250, 232, 198], [251, 235, 199],
    [253, 237, 201], [254, 240, 202], [255, 242, 204], [255, 242, 205], [255, 243, 206],
    [255, 243, 207], [255, 244, 208], [255, 244, 209], [255, 245, 210], [255, 245, 211],
    [255, 246, 212], [255, 246, 213], [255, 247, 214], [255, 247, 215], [255, 248, 217],
    [255, 248, 218], [255, 248, 219], [255, 249, 220], [255, 249, 221], [255, 250, 222],
    [255, 250, 223], [255, 251, 224], [255, 251, 225], [255, 251, 226], [255, 251, 227],
    [255, 251, 228], [255, 251, 229], [255, 251, 230], [255, 251, 231], [255, 251, 232],
    [255, 252, 232], [255, 252, 233], [255, 252, 234], [255, 252, 235], [255, 252, 236],
    [255, 252, 237], [255, 253, 237], [255, 253, 238], [255, 253, 239], [255, 253, 240],
    [255, 253, 241], [255, 253, 242], [255, 254, 242], [255, 254, 243], [255, 254, 244],
    [255, 254, 245], [255, 254, 246], [255, 254, 247], [255, 255, 247], [255, 255, 248],
    [255, 255, 249], [255, 255, 250], [255, 255, 251], [255, 255, 252], [255, 255, 253],
    [255, 255, 254], [255, 255, 255],
];

/// The background load or fetch of the launch's daily cloud mask.
#[derive(Resource)]
pub(super) struct DailyCloudsTask(Task<Result<GrayImage, String>>);

pub(super) fn start_daily_clouds(mut commands: Commands, epoch: Res<SimulationEpoch>) {
    let Some(date) = epoch.start_utc.date_naive().checked_sub_days(Days::new(1)) else {
        return;
    };
    let Some(dir) = cache_dir() else {
        warn!("Daily clouds: no cache directory on this system; keeping the static map");
        return;
    };
    let task = AsyncComputeTaskPool::get().spawn(async move { load_or_fetch(&dir, date) });
    commands.insert_resource(DailyCloudsTask(task));
}

/// Hands a finished mask to every `Weather` cloud shell (Earth's).
pub(super) fn apply_daily_clouds(
    mut commands: Commands,
    task: Option<ResMut<DailyCloudsTask>>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<CloudMaskMaterial>>,
    mut layers: Query<(&MeshMaterial3d<CloudMaskMaterial>, &mut Visibility)>,
) {
    let Some(mut task) = task else {
        return;
    };
    let Some(result) = future::block_on(future::poll_once(&mut task.0)) else {
        return;
    };
    commands.remove_resource::<DailyCloudsTask>();

    let mask = match result {
        Ok(mask) => mask,
        Err(err) => {
            warn!("Daily clouds: {err}; keeping the static map");
            return;
        }
    };
    let texture = images.add(mask_image(&mask));
    for (material, mut visibility) in &mut layers {
        if let Some(mut material) = materials.get_mut(&material.0) {
            material.base.base_color_texture = Some(texture.clone());
            *visibility = Visibility::Inherited;
        }
    }
}

/// `<OS cache dir>/solar-navigator/earth-clouds`.
fn cache_dir() -> Option<PathBuf> {
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        home().map(|home| home.join("Library/Caches"))
    } else {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| home().map(|home| home.join(".cache")))
    };
    Some(base?.join("solar-navigator").join("earth-clouds"))
}

fn load_or_fetch(dir: &Path, date: NaiveDate) -> Result<GrayImage, String> {
    let path = dir.join(format!("{date}.png"));
    if let Ok(cached) = image::open(&path) {
        info!("Daily clouds: {date} from the cache");
        return Ok(cached.to_luma8());
    }

    let client = reqwest::blocking::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .user_agent(concat!("solar-navigator/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|err| format!("could not build HTTP client: {err}"))?;
    let day = fetch_layer(&client, DAY_LAYER, date)?;
    let night = fetch_layer(&client, NIGHT_LAYER, date)?;
    let (mask, coverage) = cloud_mask(&day, &night);
    if coverage < MIN_COVERAGE {
        return Err(format!(
            "GIBS imagery for {date} covers only {:.0} % of the globe",
            coverage * 100.0
        ));
    }

    // Write under a temporary name and rename, so a crash or a second instance
    // never leaves a half-written file under the real name.
    std::fs::create_dir_all(dir).map_err(|err| format!("cache {}: {err}", dir.display()))?;
    let partial = dir.join(format!("{date}.png.partial"));
    mask.save_with_format(&partial, ImageFormat::Png)
        .and_then(|()| std::fs::rename(&partial, &path).map_err(Into::into))
        .map_err(|err| format!("could not cache {}: {err}", path.display()))?;
    prune_cache(dir);
    info!("Daily clouds: {date} fetched from NASA GIBS");
    Ok(mask)
}

fn fetch_layer(
    client: &reqwest::blocking::Client,
    layer: &str,
    date: NaiveDate,
) -> Result<RgbaImage, String> {
    let (width, height, time) = (WIDTH.to_string(), HEIGHT.to_string(), date.to_string());
    let bytes = client
        .get(GIBS_WMS)
        .query(&[
            ("SERVICE", "WMS"),
            ("REQUEST", "GetMap"),
            ("VERSION", "1.3.0"),
            ("LAYERS", layer),
            // WMS 1.3.0 orders EPSG:4326 as lat,lon: the whole globe, west
            // edge at -180, so longitude 0 is the centre like `earth.png`.
            ("CRS", "EPSG:4326"),
            ("BBOX", "-90,-180,90,180"),
            ("WIDTH", &width),
            ("HEIGHT", &height),
            ("FORMAT", "image/png"),
            ("TIME", &time),
        ])
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .and_then(reqwest::blocking::Response::bytes)
        .map_err(|err| format!("{layer}: {err}"))?;
    decode_layer(&bytes).map_err(|err| format!("{layer}: {err}"))
}

/// Decodes a GIBS reply. A WMS error is an XML document sent with HTTP 200, so
/// the message quotes the start of a text reply: it holds the real cause.
fn decode_layer(bytes: &[u8]) -> Result<RgbaImage, String> {
    image::load_from_memory_with_format(bytes, ImageFormat::Png)
        .map(|image| image.to_rgba8())
        .map_err(|err| {
            let text = std::str::from_utf8(bytes).unwrap_or("binary data");
            let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let reply: String = line
                .chars()
                .filter(|c| !c.is_control())
                .take(1000)
                .collect();
            format!("not a PNG ({err}); the server sent: {reply}")
        })
}

/// Cloud cover per texel from the day pass, or the night pass where the day
/// pass has no data (the polar night, gaps between swaths), with the share of
/// texels either covered.
fn cloud_mask(day: &RgbaImage, night: &RgbaImage) -> (GrayImage, f32) {
    let kelvin: HashMap<[u8; 3], f32> = PALETTE
        .iter()
        .enumerate()
        .map(|(i, &rgb)| {
            let t = PALETTE_MIN_KELVIN + (i as f32 + 0.5) * PALETTE_SPAN_KELVIN / 255.0;
            (rgb, t)
        })
        .collect();
    let temperature = |pixel: &image::Rgba<u8>| {
        let [r, g, b, a] = pixel.0;
        if a < 128 {
            None
        } else {
            kelvin.get(&[r, g, b]).copied()
        }
    };

    let mut covered = 0usize;
    let mask = GrayImage::from_fn(day.width(), day.height(), |x, y| {
        let t = temperature(day.get_pixel(x, y)).or_else(|| temperature(night.get_pixel(x, y)));
        covered += usize::from(t.is_some());
        Luma([(t.map_or(0.0, cover_at_kelvin) * 255.0).round() as u8])
    });
    let coverage = covered as f32 / (day.width() * day.height()).max(1) as f32;
    (mask, coverage)
}

/// Cloud cover 0..1 for a brightness temperature: a smoothstep from
/// `CLEAR_KELVIN` down to `OVERCAST_KELVIN`.
fn cover_at_kelvin(kelvin: f32) -> f32 {
    let t = ((CLEAR_KELVIN - kelvin) / (CLEAR_KELVIN - OVERCAST_KELVIN)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Keeps the newest `DAYS_KEPT` days (ISO dates sort by name).
fn prune_cache(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut days: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "png"))
        .collect();
    days.sort();
    let stale = days.len().saturating_sub(DAYS_KEPT);
    for path in &days[..stale] {
        let _ = std::fs::remove_file(path);
    }
}

/// A single-channel texture with a full box-filtered mip chain: Bevy makes no
/// mips for a runtime image, and without them the 4096-texel map would sparkle
/// on a globe a few hundred pixels across.
fn mask_image(mask: &GrayImage) -> Image {
    let mut data = mask.as_raw().clone();
    let mut level = mask.clone();
    let mut levels = 1;
    while level.width() > 1 || level.height() > 1 {
        let (w, h) = ((level.width() / 2).max(1), (level.height() / 2).max(1));
        level = GrayImage::from_fn(w, h, |x, y| {
            let at = |dx: u32, dy: u32| {
                let px = (x * 2 + dx).min(level.width() - 1);
                let py = (y * 2 + dy).min(level.height() - 1);
                u16::from(level.get_pixel(px, py)[0])
            };
            Luma([((at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1) + 2) / 4) as u8])
        });
        data.extend_from_slice(level.as_raw());
        levels += 1;
    }

    let size = Extent3d {
        width: mask.width(),
        height: mask.height(),
        depth_or_array_layers: 1,
    };
    let mut image = Image::new_uninit(
        size,
        TextureDimension::D2,
        TextureFormat::R8Unorm,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.data = Some(data);
    image.texture_descriptor.mip_level_count = levels;
    image.sampler = ImageSampler::linear();
    image
}

#[cfg(test)]
mod tests {
    use super::{PALETTE, cloud_mask, cover_at_kelvin, decode_layer, mask_image};
    use image::{GrayImage, Rgba, RgbaImage};

    #[test]
    fn cold_is_cloud_warm_is_clear_and_night_fills_day_gaps() {
        let coldest = PALETTE[0]; // ~180 K
        let warmest = PALETTE[254]; // ~340 K
        let opaque = |[r, g, b]: [u8; 3]| Rgba([r, g, b, 255]);
        let no_data = Rgba([0, 0, 0, 0]);
        let day = RgbaImage::from_vec(
            4,
            1,
            [opaque(coldest), opaque(warmest), no_data, no_data]
                .iter()
                .flat_map(|p| p.0)
                .collect(),
        )
        .unwrap();
        let night = RgbaImage::from_pixel(4, 1, opaque(coldest));
        let mut night_gap = night.clone();
        night_gap.put_pixel(3, 0, no_data);

        let (mask, coverage) = cloud_mask(&day, &night_gap);
        assert_eq!(mask.as_raw(), &[255, 0, 255, 0]);
        assert_eq!(coverage, 0.75);
        assert!(cover_at_kelvin(290.0) == 0.0 && cover_at_kelvin(220.0) == 1.0);
    }

    #[test]
    fn a_wms_error_reply_is_quoted() {
        let reply = b"<ServiceException>\nUnable to download block 11, 2.\n</ServiceException>";
        let err = decode_layer(reply).unwrap_err();
        assert!(err.contains("<ServiceException> Unable to download block 11, 2."));
    }

    #[test]
    fn mask_image_carries_a_full_mip_chain() {
        let image = mask_image(&GrayImage::from_pixel(8, 4, image::Luma([200])));
        // 8x4, 4x2, 2x1, 1x1
        assert_eq!(image.texture_descriptor.mip_level_count, 4);
        assert_eq!(image.data.as_ref().unwrap().len(), 32 + 8 + 2 + 1);
        assert!(image.data.unwrap().iter().all(|&v| v == 200));
    }
}
