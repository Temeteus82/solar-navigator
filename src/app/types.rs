use super::util::eclipj2000_to_scene;
use crate::ephemeris::SpiceEphemeris;
use bevy::math::DVec3;
use bevy::prelude::*;
use bevy::tasks::Task;
use chrono::{DateTime, NaiveDate, Utc};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub(super) const TRAIL_MAX_POINTS: usize = 512;
// Upper bound on rendered frames per second. Vsync alone would let a 240 Hz
// display drive the GPU at 240 fps; 60 divides the common 120/144/240 Hz rates
// evenly enough to avoid visible judder against vsync.
pub(super) const MAX_FRAME_RATE: f64 = 60.0;

pub(super) const AU_TO_SCENE_UNITS: f64 = 250.0;
pub(super) use crate::ephemeris::{KM_PER_AU, SECONDS_PER_DAY};
pub(super) const DEFAULT_SIMULATION_RATE_MULTIPLIER: f64 = 1.0;
pub(super) const MIN_SIMULATION_RATE_MULTIPLIER: f64 = 0.01;
pub(super) const MAX_SIMULATION_RATE_MULTIPLIER: f64 = 100_000.0;
pub(super) const SIDE_PANEL_WIDTH_PX: f32 = 300.0;
/// Orbit-camera distance at launch and after a Backspace reset: the whole
/// inner system in view.
pub(super) const DEFAULT_ORBIT_DISTANCE: f32 = 188.3;
/// Farthest the orbit camera zooms out from its target.
pub(super) const MAX_ORBIT_DISTANCE: f32 = 30_000.0;
/// Radius of the sky sphere, which hides anything farther from the camera. It is
/// centred on the camera, so its size doesn't show; it only has to exceed every
/// distance in the scene. Voyager reaches ~340 000 units from the Sun at the
/// date picker's far end.
pub(super) const STARFIELD_RADIUS: f32 = 1_000_000.0;

// Free-camera tuning. Movement speed auto-scales with the distance to the
// nearest body so the same controls work whether you're creeping up to a
// surface or crossing interplanetary gaps.
pub(super) const FREE_CAMERA_SPEED_FACTOR: f32 = 0.6; // fraction of nearest-body distance per second
// Scene units/s, so close-up never stalls. About one radius per second at Vesta,
// the smallest body drawn at true scale.
pub(super) const FREE_CAMERA_MIN_SPEED: f32 = 0.000_5;
pub(super) const FREE_CAMERA_MAX_SPEED: f32 = 6_000.0; // scene units/s ceiling on big hops
pub(super) const FREE_CAMERA_BOOST_MULTIPLIER: f32 = 5.0; // hold Shift to boost
pub(super) const FREE_CAMERA_LOOK_SENSITIVITY: f32 = 0.0026; // radians per pixel of mouse motion

// Keyboard orbit-camera tuning — a pointer-free path to the mouse drag/scroll
// controls (accessibility: full keyboard parity). Held keys rotate and zoom
// continuously, scaled by frame time.
pub(super) const ORBIT_KEY_ROTATE_SPEED: f32 = 1.2; // radians/s of yaw or pitch while a key is held
pub(super) const ORBIT_KEY_ZOOM_RATE: f32 = 1.5; // exponential zoom rate per second while Q/E is held

/// A ring system, laid in the body's equatorial plane: the disc's normal is
/// the body's IAU pole, so the rings and the planet's spin axis can
/// never disagree.
#[derive(Clone, Copy)]
pub(super) struct RingSpec {
    pub(super) inner_radius: f32,
    pub(super) outer_radius: f32,
}

/// What sort of body a `BodySpec` is; groups the target dropdown. Variant
/// order is the order the groups are listed in.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BodyKind {
    Star,
    Planet,
    Moon,
    /// Dwarf planets and large asteroids (Ceres, Pluto, Vesta).
    MinorBody,
    Spacecraft,
}

impl BodyKind {
    pub(super) const ALL: [BodyKind; 5] = [
        BodyKind::Star,
        BodyKind::Planet,
        BodyKind::Moon,
        BodyKind::MinorBody,
        BodyKind::Spacecraft,
    ];

    pub(super) fn group_label(self) -> &'static str {
        match self {
            BodyKind::Star => "Star",
            BodyKind::Planet => "Planets",
            BodyKind::Moon => "Moons",
            BodyKind::MinorBody => "Dwarf planets & asteroids",
            BodyKind::Spacecraft => "Spacecraft",
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct BodySpec {
    pub(super) display_name: &'static str,
    pub(super) kind: BodyKind,
    pub(super) spice_target: &'static str,
    pub(super) visual_radius: f32,
    pub(super) color: [f32; 4],
    pub(super) texture_file: &'static str,
    // Optional translucent cloud shell just above the surface (Venus, Earth).
    // `None` for bodies with no separate cloud layer.
    pub(super) clouds: Option<CloudSpec>,
    // glTF scene (relative to the assets root) rendered in place of the
    // textured sphere — used for spacecraft. When set, the sphere-only fields
    // (`texture_file`, `mesh_subdivisions`, PBR, atmosphere, clouds, rings)
    // are ignored. The model is authored in metres and scaled so that
    // `physical_radius_km` (its bounding radius) maps to `visual_radius`.
    pub(super) model_file: Option<&'static str>,
    // How the body turns; see `SpinModel`.
    pub(super) spin: SpinModel,
    pub(super) mesh_subdivisions: u32,
    pub(super) metallic: f32,
    pub(super) roughness: f32,
    pub(super) emissive: [f32; 3],
    pub(super) atmosphere_scale: f32,
    pub(super) atmosphere_emissive: [f32; 4],
    /// Air that scatters sunlight, drawn instead of the `atmosphere_scale` halo.
    pub(super) scattering: Option<ScatteringSpec>,
    // Physical info shown in the body details panel (not used for physics/rendering).
    pub(super) physical_radius_km: f64,
    pub(super) mass_kg: f64,
    // Orbital period and semi-major axis around the Sun. `None` for Sun itself
    // and for satellites (Moon, Charon), which orbit a primary rather than the Sun.
    pub(super) orbital_period_days: Option<f64>,
    pub(super) semi_major_axis_au: Option<f64>,
    pub(super) rings: Option<RingSpec>,
    // IAU north pole as J2000 equatorial right ascension and declination, from
    // `assets/spice/pck00011.tpc` (constant terms). `BodySpec::pole_scene` turns
    // it into scene space. Used for the mesh orientation, the plane of the rings,
    // and as the orbit normal of Charon, which orbits in Pluto's equatorial plane.
    pub(super) pole_ra_dec_deg: [f64; 2],
    // How the surface texture is laid out, so its longitudes land on the body's.
    pub(super) map: MapLayout,
}

/// The directional light's strength. Planets are lit alike at any distance from
/// the Sun (see `render::apply_lighting_preset`).
pub(super) const SUNLIGHT_LUX: f32 = 1_800.0;

/// How a body's air scatters sunlight: molecules (Rayleigh) and haze or
/// dust (Mie). Each thins by a factor e per scale height.
#[derive(Clone, Copy)]
pub(super) struct ScatteringSpec {
    /// Scattering at the surface for red, green and blue light.
    pub(super) rayleigh_per_km: [f32; 3],
    pub(super) rayleigh_scale_height_km: f32,
    pub(super) mie_per_km: [f32; 3],
    /// Scattering plus absorption.
    pub(super) mie_extinction_per_km: [f32; 3],
    pub(super) mie_scale_height_km: f32,
    /// Henyey-Greenstein `g`: 0 scatters evenly, 1 straight ahead.
    pub(super) mie_forward_bias: f32,
    /// Enough haze that light scattering more than once matters. Without it a
    /// hazy limb comes out dark.
    pub(super) thick_haze: bool,
}

/// A translucent cloud shell drawn just above a body's surface.
#[derive(Clone, Copy)]
pub(super) struct CloudSpec {
    pub(super) texture_file: &'static str,
    /// Shell radius as a multiple of the body's radius; keep it below the
    /// atmosphere-glow halo (`atmosphere_scale`).
    pub(super) shell_scale: f32,
    pub(super) kind: CloudKind,
}

#[derive(Clone, Copy)]
pub(super) enum CloudKind {
    /// A deck that covers the whole planet and drifts at its own rate about the
    /// pole (Venus's super-rotation). Drawn at one uniform opacity.
    Overcast { radians_per_second: f32 },
    /// A weather map in the surface's own longitudes (Earth): it turns with the
    /// ground, and its brightness is its opacity, so clear sky (black) shows
    /// the surface. `clouds.rs` swaps in NASA's daily imagery when it has it.
    Weather,
}

/// How a body's surface turns. Each variant gives the angle `W` from the node of
/// the body's equator on the J2000 equator to its prime meridian, right-handed
/// about its IAU pole (the convention of `pck00011.tpc`), as a function of the
/// absolute date, so the same date always shows the same face.
#[derive(Clone, Copy)]
pub(super) enum SpinModel {
    /// `W = w0 + rate x days from J2000`, the constant and linear terms of the
    /// kernel's `BODYnnn_PM`.
    Iau { w0_deg: f64, deg_per_day: f64 },
    /// Earth, from `ephemeris::earth_rotation_angle_radians`.
    EarthRotationAngle,
    /// Tidally locked: longitude 0 faces the body with this `spice_target`. It
    /// is geometric, not `BODYnnn_PM`, because these orbits can be reconstructed
    /// with an arbitrary phase (always for Charon and the Galilean moons, in
    /// portable mode for the Moon), which a real rotation model would not match.
    LockedTo(&'static str),
}

/// Where a surface texture's longitudes are. Published maps differ, so check a
/// new map against a known feature, or its GeoTIFF's `CenterLong` key.
#[derive(Clone, Copy)]
pub(super) struct MapLayout {
    /// East longitude at the map's horizontal centre (u = 0.5). East is to the
    /// right of the map, or to the left with `south_up`.
    pub(super) centre_longitude_deg: f64,
    /// The map is rotated half a turn, with the IAU south pole at its top.
    pub(super) south_up: bool,
}

/// Obliquity of the J2000 ecliptic, the tilt between the equatorial frame of the
/// IAU poles and `ECLIPJ2000` (84381.448 arcseconds, the value CSPICE uses).
const J2000_OBLIQUITY_DEG: f64 = 23.439_291_1;

/// Scene-space direction of a J2000 equatorial unit vector.
fn equatorial_to_scene(equatorial: DVec3) -> DVec3 {
    let (sin, cos) = J2000_OBLIQUITY_DEG.to_radians().sin_cos();
    eclipj2000_to_scene(
        [
            equatorial.x,
            equatorial.y * cos + equatorial.z * sin,
            -equatorial.y * sin + equatorial.z * cos,
        ],
        1.0,
    )
}

impl BodySpec {
    /// IAU north pole, as a scene-space unit vector.
    pub(super) fn pole_scene(&self) -> DVec3 {
        let [ra, dec] = self.pole_ra_dec_deg.map(f64::to_radians);
        equatorial_to_scene(DVec3::new(
            dec.cos() * ra.cos(),
            dec.cos() * ra.sin(),
            dec.sin(),
        ))
    }

    /// Node of the body's equator on the J2000 equator, the direction `W` is
    /// measured from, as a scene-space unit vector.
    pub(super) fn equator_node_scene(&self) -> DVec3 {
        let ra = self.pole_ra_dec_deg[0].to_radians();
        equatorial_to_scene(DVec3::new(-ra.sin(), ra.cos(), 0.0))
    }
}

const fn sidereal_spin_radians_per_second(sidereal_period_days: f64) -> f32 {
    (std::f64::consts::TAU / (sidereal_period_days * SECONDS_PER_DAY)) as f32
}

#[derive(Resource)]
pub(super) struct AppStatus {
    pub(super) spice_enabled: bool,
    pub(super) status_line: String,
}

pub(super) struct HorizonsTargetSample {
    pub(super) index: usize,
    pub(super) display_name: &'static str,
    pub(super) command: &'static str,
    pub(super) spice_au: [f64; 3],
}

pub(super) struct HorizonsSyncTaskInput {
    pub(super) utc_timestamp: String,
    pub(super) target_count: usize,
    pub(super) targets: Vec<HorizonsTargetSample>,
    pub(super) initial_failures: Vec<String>,
}

pub(super) struct HorizonsSyncResult {
    pub(super) enabled: bool,
    pub(super) status_line: String,
    pub(super) failures: Vec<String>,
    pub(super) per_body_au_offset: Vec<DVec3>,
}

#[derive(Resource)]
pub(super) struct HorizonsSyncState {
    pub(super) enabled: bool,
    pub(super) status_line: String,
    pub(super) failures: Vec<String>,
    pub(super) per_body_au_offset: Vec<DVec3>,
    pub(super) task: Option<Task<HorizonsSyncResult>>,
    pub(super) retry_requested: bool,
    pub(super) retry_attempt: u32,
    pub(super) next_retry_deadline_seconds: Option<f64>,
}

impl HorizonsSyncState {
    pub(super) fn new(body_count: usize) -> Self {
        Self {
            enabled: false,
            status_line: "Horizons sync idle".to_string(),
            failures: Vec::new(),
            per_body_au_offset: vec![DVec3::ZERO; body_count],
            task: None,
            retry_requested: false,
            retry_attempt: 0,
            next_retry_deadline_seconds: None,
        }
    }
}

#[derive(Resource, Default)]
pub(super) struct PlanetTextureRegistry {
    pub(super) entries: Vec<PlanetTextureEntry>,
}

pub(super) struct PlanetTextureEntry {
    pub(super) body_name: &'static str,
    pub(super) path: String,
    pub(super) handle: Handle<Image>,
}

#[derive(Resource, Default)]
pub(super) struct TextureStatus {
    pub(super) summary: String,
    pub(super) failed: Vec<String>,
}

#[derive(Resource)]
pub(super) struct AppPaths {
    pub(super) assets_root: PathBuf,
}

#[derive(Resource)]
pub(super) struct EphemerisResource {
    pub(super) ephemeris: SpiceEphemeris,
}

#[derive(Resource)]
pub(super) struct SimulationState {
    pub(super) elapsed_simulation_days: f64,
    pub(super) simulation_rate: f64,
    pub(super) paused: bool,
    pub(super) selected_body_index: Option<usize>,
    pub(super) jump_request: Option<usize>,
    pub(super) picker_year: i32,
    pub(super) picker_month: u32,
    pub(super) picker_day: u32,
}

impl Default for SimulationState {
    fn default() -> Self {
        Self {
            elapsed_simulation_days: 0.0,
            simulation_rate: DEFAULT_SIMULATION_RATE_MULTIPLIER,
            paused: true,
            selected_body_index: None,
            jump_request: None,
            picker_year: 2025,
            picker_month: 1,
            picker_day: 1,
        }
    }
}

#[derive(Resource)]
pub(super) struct RenderSettings {
    pub(super) stars_enabled: bool,
    pub(super) atmosphere_enabled: bool,
    pub(super) trails_enabled: bool,
    pub(super) rings_enabled: bool,
    pub(super) orbits_enabled: bool,
    pub(super) asteroids_enabled: bool,
    /// Draw bodies at their physical radius instead of the enlarged
    /// `visual_radius` (see `drawn_size_factor`).
    pub(super) true_scale: bool,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self {
            stars_enabled: true,
            atmosphere_enabled: false,
            trails_enabled: true,
            rings_enabled: true,
            orbits_enabled: false,
            asteroids_enabled: true,
            true_scale: true,
        }
    }
}

#[derive(Resource)]
pub(super) struct SimulationEpoch {
    pub(super) start_utc: DateTime<Utc>,
}

/// Widest span the date picker offers; the analytic orbits are checked
/// against Horizons over it (`ephemeris.rs`).
pub(super) const DATE_PICKER_MIN: NaiveDate = NaiveDate::from_ymd_opt(1600, 1, 1).unwrap();
pub(super) const DATE_PICKER_MAX: NaiveDate = NaiveDate::from_ymd_opt(2200, 12, 31).unwrap();

/// Dates the "Jump to date" picker accepts. In SPICE mode it is narrowed to
/// the loaded kernel's coverage, so a jump never lands where CSPICE has no
/// data; the ephemeris still falls back to analytic orbits if the running
/// simulation drifts past the edge.
#[derive(Resource, Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct DatePickerRange {
    pub(super) min: NaiveDate,
    pub(super) max: NaiveDate,
    /// The kernel's own span (whole UTC days safely inside it) when SPICE is
    /// active, for the panel to explain the narrower range.
    pub(super) kernel_coverage: Option<(NaiveDate, NaiveDate)>,
}

impl DatePickerRange {
    /// `coverage_unix_days` is the kernel's `[first, last]` span in days since
    /// the Unix epoch (`SpiceEphemeris::spice_coverage_unix_days`), or `None`
    /// without SPICE.
    pub(super) fn from_coverage(coverage_unix_days: Option<(f64, f64)>) -> Self {
        let full = Self {
            min: DATE_PICKER_MIN,
            max: DATE_PICKER_MAX,
            kernel_coverage: None,
        };
        let Some((first, last)) = coverage_unix_days else {
            return full;
        };
        // Keep a whole day clear of both edges: the kernel bounds are in TDB
        // and the picker lands on 00:00 UTC, about a minute apart.
        let date_at = |unix_days: f64| {
            DateTime::<Utc>::from_timestamp(unix_days as i64 * SECONDS_PER_DAY as i64, 0)
                .map(|date| date.date_naive())
        };
        let (Some(first), Some(last)) = (date_at(first.floor() + 1.0), date_at(last.ceil() - 1.0))
        else {
            return full;
        };
        if first > last {
            return full;
        }
        Self {
            min: first.max(DATE_PICKER_MIN),
            max: last.min(DATE_PICKER_MAX),
            kernel_coverage: Some((first, last)),
        }
    }
}

#[derive(Resource)]
pub(super) struct BodyTrails {
    /// World-space samples (f64, like `BodyRuntime::positions`); shifted
    /// into render space at draw time.
    pub(super) points: Vec<VecDeque<DVec3>>,
}

impl BodyTrails {
    pub(super) fn new(body_count: usize) -> Self {
        Self {
            points: (0..body_count).map(|_| VecDeque::new()).collect(),
        }
    }

    pub(super) fn clear(&mut self) {
        for trail in &mut self.points {
            trail.clear();
        }
    }
}

#[derive(Resource)]
pub(super) struct BodyRuntime {
    pub(super) positions: Vec<DVec3>,
}

/// Floating origin: the world-space point that renders at `(0, 0, 0)`.
///
/// World positions are kept in f64 (`BodyRuntime::positions`,
/// `WorldPosition`, the camera state) and only become f32 render-space
/// `Transform`s as offsets from this point. Without it, everything at
/// Voyager's ~42 000 scene units snaps to a 0.004-unit f32 grid — ~11 cm on
/// the probe model — crunching its thin geometry. `update_camera_transform`
/// sets it to the camera's world position each frame, so the camera sits at
/// the render origin and precision is greatest around the viewer. Under
/// `HoldRenderOrigin` it only stays near the camera.
#[derive(Resource, Default)]
pub(super) struct RenderOrigin(pub(super) DVec3);

/// While true, `RenderOrigin` keeps still relative to the nearest body instead
/// of following the camera (`camera::held_origin`). `raytracing.rs` sets it:
/// Solari compares this frame's render-space positions with last frame's.
#[derive(Resource, Default)]
pub(super) struct HoldRenderOrigin(pub(super) bool);

/// Absolute world-space position of an entity that follows the simulation.
/// `render::apply_render_origin` derives its `Transform::translation` from
/// this and `RenderOrigin` every frame — systems write this, never the
/// translation directly.
#[derive(Component, Clone, Copy, Default)]
pub(super) struct WorldPosition(pub(super) DVec3);

#[derive(Resource)]
pub(super) struct LightingRig {
    pub(super) solar_key: Entity,
    pub(super) sky_fill: Entity,
}

/// Which camera scheme is currently driving the view. Orbit is the default
/// inspection camera (tethered to a target); Free is an untethered fly-cam.
#[derive(Resource, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum CameraMode {
    #[default]
    Orbit,
    Free,
}

#[derive(Resource)]
pub(super) struct OrbitCameraState {
    pub(super) mode: CameraMode,
    pub(super) yaw: f32,
    pub(super) pitch: f32,
    pub(super) distance: f32,
    pub(super) target: DVec3,
    /// Where the user has panned the orbit pivot away from the tracked body,
    /// in world axes. `track_selected_body` follows the body plus this, so a
    /// shift-drag pan holds instead of being lerped back onto the body;
    /// jumping to or re-tethering on a body zeroes it.
    pub(super) pan_offset: DVec3,
    // Free-camera state: world-space position and look angles. Seeded from the
    // orbit camera on entering Free mode so the handoff is seamless.
    pub(super) free_position: DVec3,
    pub(super) free_yaw: f32,
    pub(super) free_pitch: f32,
}

#[derive(Component)]
pub(super) struct MainCamera;

#[derive(Component)]
pub(super) struct BodyEntity {
    pub(super) index: usize,
}

/// What a `BodyLayer` draws.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LayerKind {
    Atmosphere,
    /// The translucent shell just above the surface (Venus, Earth).
    Clouds,
    Rings,
}

/// An extra mesh that follows the body `BODIES[index]`.
#[derive(Component)]
pub(super) struct BodyLayer {
    pub(super) index: usize,
    pub(super) kind: LayerKind,
}

#[derive(Component)]
pub(super) struct StarsBackdrop;

/// Raised by the render world once the sky's environment map has been filtered
/// on the GPU (`setup.rs:detect_environment_map_filtered`). The flag is an `Arc`
/// because the main and render worlds each hold a clone of the resource and
/// cannot otherwise see each other's state.
#[derive(Resource, Clone, Default)]
pub(super) struct EnvironmentMapFiltered(pub(super) Arc<AtomicBool>);

/// What most `BODIES` entries share. The fields every body must set for itself are
/// blank here; `every_body_sets_its_own_facts` fails if one is left out.
const DEFAULT_BODY: BodySpec = BodySpec {
    display_name: "",
    kind: BodyKind::Planet,
    spice_target: "",
    visual_radius: 0.0,
    color: [0.0; 4],
    texture_file: "",
    clouds: None,
    model_file: None,
    spin: SpinModel::Iau {
        w0_deg: 0.0,
        deg_per_day: 0.0,
    },
    mesh_subdivisions: 0,
    metallic: 0.0,
    roughness: 0.0,
    emissive: [0.0; 3],
    atmosphere_scale: 0.0,
    atmosphere_emissive: [0.0; 4],
    scattering: None,
    physical_radius_km: 0.0,
    mass_kg: 0.0,
    orbital_period_days: None,
    semi_major_axis_au: None,
    rings: None,
    pole_ra_dec_deg: [0.0; 2],
    map: MapLayout {
        centre_longitude_deg: 0.0,
        south_up: false,
    },
};

pub(super) const BODIES: [BodySpec; 19] = [
    BodySpec {
        display_name: "Sun",
        kind: BodyKind::Star,
        spice_target: "SUN",
        visual_radius: 3.8,
        color: [1.0, 0.9, 0.55, 1.0],
        texture_file: "sun.png",
        spin: SpinModel::Iau {
            w0_deg: 84.176,
            deg_per_day: 14.1844,
        },
        mesh_subdivisions: 96,
        metallic: 0.0,
        roughness: 0.6,
        emissive: [2.4, 1.7, 0.9],
        atmosphere_scale: 1.12,
        atmosphere_emissive: [0.95, 0.66, 0.24, 0.12],
        physical_radius_km: 695_700.0,
        mass_kg: 1.989e30,
        pole_ra_dec_deg: [286.13, 63.87],
        ..DEFAULT_BODY
    },
    BodySpec {
        display_name: "Mercury",
        kind: BodyKind::Planet,
        spice_target: "MERCURY BARYCENTER",
        visual_radius: 0.06,
        color: [0.65, 0.62, 0.59, 1.0],
        texture_file: "mercury.png",
        spin: SpinModel::Iau {
            w0_deg: 329.5988,
            deg_per_day: 6.1385108,
        },
        mesh_subdivisions: 56,
        metallic: 0.03,
        roughness: 0.86,
        physical_radius_km: 2_439.7,
        mass_kg: 3.3011e23,
        orbital_period_days: Some(87.969),
        semi_major_axis_au: Some(0.387),
        pole_ra_dec_deg: [281.0103, 61.4155],
        ..DEFAULT_BODY
    },
    BodySpec {
        display_name: "Venus",
        kind: BodyKind::Planet,
        spice_target: "VENUS BARYCENTER",
        visual_radius: 0.15,
        color: [0.92, 0.76, 0.4, 1.0],
        texture_file: "venus.png",
        clouds: Some(CloudSpec {
            texture_file: "venus_clouds.png",
            // Close to the globe: the deck is translucent, so a gap would show
            // as a see-through band around the limb.
            shell_scale: 1.002,
            // Venus's upper atmosphere circles the planet in ~4 days
            // (retrograde), vastly faster than its 243-day surface spin.
            kind: CloudKind::Overcast {
                radians_per_second: sidereal_spin_radians_per_second(-4.2),
            },
        }),
        spin: SpinModel::Iau {
            w0_deg: 160.20,
            deg_per_day: -1.4813688,
        },
        mesh_subdivisions: 256,
        metallic: 0.02,
        roughness: 0.74,
        // Above the cloud deck: CO2 at ~40 mbar, and sulphuric-acid haze whose
        // scale height Venus Express measured at 2-5.5 km. The haze is kept
        // thinner than the real one, which the cloud map already shows.
        scattering: Some(ScatteringSpec {
            rayleigh_per_km: [0.00065, 0.0015, 0.0037],
            rayleigh_scale_height_km: 5.0,
            mie_per_km: [0.05, 0.049, 0.045],
            mie_extinction_per_km: [0.05; 3],
            mie_scale_height_km: 4.0,
            mie_forward_bias: 0.7,
            thick_haze: true,
        }),
        physical_radius_km: 6_051.8,
        mass_kg: 4.8675e24,
        orbital_period_days: Some(224.701),
        semi_major_axis_au: Some(0.723),
        pole_ra_dec_deg: [272.76, 67.16],
        map: MapLayout {
            centre_longitude_deg: 0.0,
            south_up: true,
        },
        ..DEFAULT_BODY
    },
    BodySpec {
        display_name: "Earth",
        kind: BodyKind::Planet,
        spice_target: "EARTH",
        // 15× physical size at 250 AU/unit; Moon orbit (0.642 scene units) leaves
        // a clear 0.44-unit gap between Earth and Moon surfaces.
        visual_radius: 0.16,
        color: [0.3, 0.5, 1.0, 1.0],
        texture_file: "earth.png",
        clouds: Some(CloudSpec {
            texture_file: "earth_clouds.png",
            // ~13 km, the top of the highest clouds. Both spheres share one
            // segment count, so the shell is a scaled copy of the globe's facets
            // and never cuts through them however thin the gap.
            shell_scale: 1.002,
            kind: CloudKind::Weather,
        }),
        spin: SpinModel::EarthRotationAngle,
        // Fine enough that the globe's flat facets do not show through the air
        // at its limb.
        mesh_subdivisions: 256,
        metallic: 0.05,
        roughness: 0.52,
        // Sea-level values from Hillaire 2020, table 1.
        scattering: Some(ScatteringSpec {
            rayleigh_per_km: [0.005802, 0.013558, 0.0331],
            rayleigh_scale_height_km: 8.0,
            mie_per_km: [0.003996; 3],
            mie_extinction_per_km: [0.0044; 3],
            mie_scale_height_km: 1.2,
            mie_forward_bias: 0.8,
            thick_haze: false,
        }),
        physical_radius_km: 6_371.0,
        mass_kg: 5.972e24,
        orbital_period_days: Some(365.256),
        semi_major_axis_au: Some(1.0),
        pole_ra_dec_deg: [0.0, 90.0],
        ..DEFAULT_BODY
    },
    BodySpec {
        display_name: "Moon",
        kind: BodyKind::Moon,
        spice_target: "MOON",
        // 15× physical size at 250 AU/unit; proportional to Earth (Earth/Moon ≈ 3.67).
        visual_radius: 0.044,
        color: [0.84, 0.84, 0.8, 1.0],
        texture_file: "moon.png",
        spin: SpinModel::LockedTo("EARTH"),
        mesh_subdivisions: 48,
        metallic: 0.01,
        roughness: 0.89,
        physical_radius_km: 1_737.4,
        mass_kg: 7.342e22,
        pole_ra_dec_deg: [269.9949, 66.5392],
        ..DEFAULT_BODY
    },
    BodySpec {
        display_name: "Mars",
        kind: BodyKind::Planet,
        spice_target: "MARS BARYCENTER",
        visual_radius: 0.085,
        color: [0.8, 0.35, 0.2, 1.0],
        texture_file: "mars.png",
        spin: SpinModel::Iau {
            w0_deg: 176.630,
            deg_per_day: 350.891982443297,
        },
        mesh_subdivisions: 256,
        metallic: 0.02,
        roughness: 0.7,
        // Coefficients from `ScatteringMedium::mars` in bevy_light. The dust
        // absorbs blue; it is taken to be as well mixed as the gas.
        scattering: Some(ScatteringSpec {
            rayleigh_per_km: [0.0000991, 0.000232, 0.000565],
            rayleigh_scale_height_km: 11.0,
            mie_per_km: [0.03067, 0.02539, 0.02093],
            mie_extinction_per_km: [0.03193, 0.03064, 0.03026],
            mie_scale_height_km: 11.0,
            mie_forward_bias: 0.65,
            thick_haze: true,
        }),
        physical_radius_km: 3_389.5,
        mass_kg: 6.4171e23,
        orbital_period_days: Some(686.98),
        semi_major_axis_au: Some(1.524),
        // The kernel's Mars model has terms of up to 1.6° that change over
        // centuries; these constants fold in their present values.
        pole_ra_dec_deg: [317.681, 52.887],
        ..DEFAULT_BODY
    },
    BodySpec {
        display_name: "Ceres",
        kind: BodyKind::MinorBody,
        spice_target: "CERES",
        visual_radius: 0.04,
        color: [0.74, 0.74, 0.72, 1.0],
        texture_file: "ceres.png",
        spin: SpinModel::Iau {
            w0_deg: 170.650,
            deg_per_day: 952.1532,
        },
        mesh_subdivisions: 40,
        metallic: 0.01,
        roughness: 0.9,
        physical_radius_km: 469.7,
        mass_kg: 9.393e20,
        orbital_period_days: Some(1680.0),
        semi_major_axis_au: Some(2.767),
        pole_ra_dec_deg: [291.418, 66.764],
        map: MapLayout {
            centre_longitude_deg: 180.0,
            south_up: false,
        },
        ..DEFAULT_BODY
    },
    BodySpec {
        display_name: "Vesta",
        kind: BodyKind::MinorBody,
        spice_target: "VESTA",
        visual_radius: 0.03,
        color: [0.7, 0.66, 0.62, 1.0],
        texture_file: "vesta.png",
        spin: SpinModel::Iau {
            w0_deg: 285.39,
            deg_per_day: 1617.3329428,
        },
        mesh_subdivisions: 40,
        metallic: 0.01,
        roughness: 0.9,
        physical_radius_km: 262.7,
        mass_kg: 2.59076e20,
        orbital_period_days: Some(1325.0),
        semi_major_axis_au: Some(2.361),
        pole_ra_dec_deg: [309.031, 42.235],
        map: MapLayout {
            // DLR centres the map on 180° of Dawn's "Claudia" longitudes; the IAU
            // system `spin` uses ("Claudia Double-Prime") reads 150° more.
            centre_longitude_deg: 330.0,
            south_up: false,
        },
        ..DEFAULT_BODY
    },
    BodySpec {
        display_name: "Jupiter",
        kind: BodyKind::Planet,
        spice_target: "JUPITER BARYCENTER",
        // Reduced from the default 15× to 4.6× so Galilean moons (innermost Io at
        // 0.704 scene units) orbit visibly outside the sphere.
        visual_radius: 0.55,
        color: [0.82, 0.66, 0.42, 1.0],
        texture_file: "jupiter.png",
        spin: SpinModel::Iau {
            w0_deg: 284.95,
            deg_per_day: 870.536,
        },
        mesh_subdivisions: 256,
        metallic: 0.0,
        roughness: 0.6,
        // The giants' air: hydrogen above the 0.1 bar level. Their maps show
        // them through the air below that, so adding it again would wash their
        // colours out. Its scattering is scaled from
        // Earth's by refractive index and density, with temperatures and scale
        // heights from NASA's fact sheets. The haze is set by eye.
        scattering: Some(ScatteringSpec {
            rayleigh_per_km: [0.00023, 0.00054, 0.00132],
            rayleigh_scale_height_km: 27.0,
            mie_per_km: [0.0012, 0.00116, 0.00106],
            mie_extinction_per_km: [0.0012; 3],
            mie_scale_height_km: 27.0,
            mie_forward_bias: 0.65,
            thick_haze: true,
        }),
        physical_radius_km: 69_911.0,
        mass_kg: 1.898e27,
        orbital_period_days: Some(4332.589),
        semi_major_axis_au: Some(5.204),
        pole_ra_dec_deg: [268.056595, 64.495303],
        ..DEFAULT_BODY
    },
    BodySpec {
        display_name: "Io",
        kind: BodyKind::Moon,
        spice_target: "IO",
        // 15× physical radius at 250 AU/unit; orbits Jupiter at 0.704 scene units.
        visual_radius: 0.046,
        color: [0.88, 0.65, 0.28, 1.0],
        texture_file: "io.png",
        spin: SpinModel::LockedTo("JUPITER BARYCENTER"),
        mesh_subdivisions: 48,
        metallic: 0.01,
        roughness: 0.85,
        physical_radius_km: 1_821.6,
        mass_kg: 8.932e22,
        pole_ra_dec_deg: [268.05, 64.5],
        ..DEFAULT_BODY
    },
    BodySpec {
        display_name: "Europa",
        kind: BodyKind::Moon,
        spice_target: "EUROPA",
        // 15× physical radius at 250 AU/unit; orbits Jupiter at 1.12 scene units.
        visual_radius: 0.039,
        color: [0.94, 0.91, 0.84, 1.0],
        texture_file: "europa.png",
        spin: SpinModel::LockedTo("JUPITER BARYCENTER"),
        mesh_subdivisions: 44,
        metallic: 0.02,
        roughness: 0.55,
        physical_radius_km: 1_560.8,
        mass_kg: 4.7998e22,
        pole_ra_dec_deg: [268.08, 64.51],
        map: MapLayout {
            centre_longitude_deg: 180.0,
            south_up: false,
        },
        ..DEFAULT_BODY
    },
    BodySpec {
        display_name: "Ganymede",
        kind: BodyKind::Moon,
        spice_target: "GANYMEDE",
        // 15× physical radius at 250 AU/unit; orbits Jupiter at 1.79 scene units.
        visual_radius: 0.066,
        color: [0.68, 0.65, 0.60, 1.0],
        texture_file: "ganymede.png",
        spin: SpinModel::LockedTo("JUPITER BARYCENTER"),
        mesh_subdivisions: 52,
        metallic: 0.01,
        roughness: 0.82,
        physical_radius_km: 2_634.1,
        mass_kg: 1.4819e23,
        pole_ra_dec_deg: [268.2, 64.57],
        map: MapLayout {
            centre_longitude_deg: 180.0,
            south_up: false,
        },
        ..DEFAULT_BODY
    },
    BodySpec {
        display_name: "Callisto",
        kind: BodyKind::Moon,
        spice_target: "CALLISTO",
        // 15× physical radius at 250 AU/unit; orbits Jupiter at 3.15 scene units.
        visual_radius: 0.060,
        color: [0.46, 0.44, 0.42, 1.0],
        texture_file: "callisto.png",
        spin: SpinModel::LockedTo("JUPITER BARYCENTER"),
        mesh_subdivisions: 48,
        metallic: 0.01,
        roughness: 0.9,
        physical_radius_km: 2_410.3,
        mass_kg: 1.0759e23,
        pole_ra_dec_deg: [268.72, 64.83],
        map: MapLayout {
            centre_longitude_deg: 180.0,
            south_up: false,
        },
        ..DEFAULT_BODY
    },
    BodySpec {
        display_name: "Saturn",
        kind: BodyKind::Planet,
        spice_target: "SATURN BARYCENTER",
        visual_radius: 1.5,
        color: [0.83, 0.77, 0.56, 1.0],
        texture_file: "saturn.png",
        spin: SpinModel::Iau {
            w0_deg: 38.90,
            deg_per_day: 810.7939024,
        },
        mesh_subdivisions: 256,
        metallic: 0.0,
        roughness: 0.62,
        scattering: Some(ScatteringSpec {
            rayleigh_per_km: [0.00028, 0.00066, 0.00162],
            rayleigh_scale_height_km: 59.5,
            mie_per_km: [0.0015, 0.00144, 0.00126],
            mie_extinction_per_km: [0.0015; 3],
            mie_scale_height_km: 59.5,
            mie_forward_bias: 0.65,
            thick_haze: true,
        }),
        physical_radius_km: 58_232.0,
        mass_kg: 5.683e26,
        orbital_period_days: Some(10_759.22),
        semi_major_axis_au: Some(9.582),
        rings: Some(RingSpec {
            inner_radius: 1.72,
            outer_radius: 3.53,
        }),
        pole_ra_dec_deg: [40.589, 83.537],
        ..DEFAULT_BODY
    },
    BodySpec {
        display_name: "Uranus",
        kind: BodyKind::Planet,
        spice_target: "URANUS BARYCENTER",
        visual_radius: 0.64,
        color: [0.57, 0.82, 0.92, 1.0],
        texture_file: "uranus.png",
        spin: SpinModel::Iau {
            w0_deg: 203.81,
            deg_per_day: -501.1600928,
        },
        mesh_subdivisions: 256,
        metallic: 0.0,
        roughness: 0.45,
        scattering: Some(ScatteringSpec {
            rayleigh_per_km: [0.0005, 0.00117, 0.00284],
            rayleigh_scale_height_km: 27.7,
            mie_per_km: [0.0006; 3],
            mie_extinction_per_km: [0.0006; 3],
            mie_scale_height_km: 27.7,
            mie_forward_bias: 0.65,
            thick_haze: true,
        }),
        physical_radius_km: 25_362.0,
        mass_kg: 8.681e25,
        orbital_period_days: Some(30_688.5),
        semi_major_axis_au: Some(19.201),
        pole_ra_dec_deg: [257.311, -15.175],
        ..DEFAULT_BODY
    },
    BodySpec {
        display_name: "Neptune",
        kind: BodyKind::Planet,
        spice_target: "NEPTUNE BARYCENTER",
        visual_radius: 0.62,
        color: [0.35, 0.45, 0.95, 1.0],
        texture_file: "neptune.png",
        spin: SpinModel::Iau {
            w0_deg: 249.978,
            deg_per_day: 541.1397757,
        },
        mesh_subdivisions: 256,
        metallic: 0.0,
        roughness: 0.5,
        scattering: Some(ScatteringSpec {
            rayleigh_per_km: [0.00053, 0.00123, 0.00302],
            rayleigh_scale_height_km: 19.7,
            mie_per_km: [0.0008; 3],
            mie_extinction_per_km: [0.0008; 3],
            mie_scale_height_km: 19.7,
            mie_forward_bias: 0.65,
            thick_haze: true,
        }),
        physical_radius_km: 24_622.0,
        mass_kg: 1.024e26,
        orbital_period_days: Some(60_182.0),
        semi_major_axis_au: Some(30.047),
        pole_ra_dec_deg: [299.36, 43.46],
        ..DEFAULT_BODY
    },
    BodySpec {
        display_name: "Pluto",
        kind: BodyKind::MinorBody,
        spice_target: "PLUTO BARYCENTER",
        // Capped below 15× physical to keep Charon visibly separate
        // (Pluto–Charon orbit is only 0.033 scene units at 250 AU/unit).
        visual_radius: 0.018,
        color: [0.82, 0.76, 0.68, 1.0],
        texture_file: "pluto.png",
        spin: SpinModel::LockedTo("CHARON"),
        mesh_subdivisions: 48,
        metallic: 0.0,
        roughness: 0.86,
        physical_radius_km: 1_188.3,
        mass_kg: 1.303e22,
        orbital_period_days: Some(90_560.0),
        semi_major_axis_au: Some(39.482),
        pole_ra_dec_deg: [132.993, -6.163],
        map: MapLayout {
            centre_longitude_deg: 180.0,
            south_up: false,
        },
        ..DEFAULT_BODY
    },
    BodySpec {
        display_name: "Charon",
        kind: BodyKind::Moon,
        spice_target: "CHARON",
        // Capped below 15× physical to keep separation from Pluto.
        visual_radius: 0.009,
        color: [0.74, 0.74, 0.72, 1.0],
        texture_file: "charon.png",
        spin: SpinModel::LockedTo("PLUTO BARYCENTER"),
        mesh_subdivisions: 36,
        metallic: 0.0,
        roughness: 0.9,
        physical_radius_km: 606.0,
        mass_kg: 1.586e21,
        pole_ra_dec_deg: [132.993, -6.163],
        ..DEFAULT_BODY
    },
    BodySpec {
        display_name: "Voyager 1",
        kind: BodyKind::Spacecraft,
        spice_target: "VOYAGER 1",
        // Bounding radius in scene units — ~10⁷× real size so the probe is
        // findable at all. Rendering precision this far out comes from the
        // floating origin (`RenderOrigin`), not from this size.
        visual_radius: 0.5,
        color: [0.85, 0.82, 0.7, 1.0],
        model_file: Some("models/spacecraft/voyager_probe.glb"),
        // Attitude is held dish-to-Earth by `update_body_positions`, not spun.
        spin: SpinModel::Iau {
            w0_deg: 0.0,
            deg_per_day: 0.0,
        },
        // Half the ~13 m magnetometer boom span plus the bus — the model's
        // bounding radius in metres, which also sets its render scale.
        physical_radius_km: 0.014,
        // Launch mass, including ~104 kg of hydrazine.
        mass_kg: 825.5,
        // On a hyperbolic escape trajectory, so no period or semi-major axis.
        pole_ra_dec_deg: [270.0, 66.56],
        ..DEFAULT_BODY
    },
];

/// Scale that maps a metre-unit glTF model onto its body's `visual_radius`,
/// taking `physical_radius_km` as the model's bounding radius.
pub(super) fn model_scale(spec: &BodySpec) -> f32 {
    spec.visual_radius / (spec.physical_radius_km * 1_000.0) as f32
}

/// Factor from a body's `visual_radius` (the size its meshes are built at) to
/// the radius it is drawn at. In true scale that is its physical radius, which
/// puts its moons at their real distance in planet radii; spacecraft keep their
/// display size, since Voyager's 14 m is ~2e-8 scene units, far inside the
/// smallest near plane (`render.rs:near_plane_for_focus`).
pub(super) fn drawn_size_factor(spec: &BodySpec, true_scale: bool) -> f32 {
    if !true_scale || spec.model_file.is_some() {
        return 1.0;
    }
    (spec.physical_radius_km / KM_PER_AU * AU_TO_SCENE_UNITS) as f32 / spec.visual_radius
}

/// Rotation that stands a mesh's local +Z on the body's pole with local +X on
/// its equator's node, so a further rotation by `W` about +Z puts +X on the prime
/// meridian. Orients the body, its cloud shell and its ring disc, whose normal is
/// also +Z.
pub(super) fn pole_rotation(spec: &BodySpec) -> Quat {
    let pole = spec.pole_scene();
    let node = spec.equator_node_scene();
    Quat::from_mat3(&Mat3::from_cols(
        node.as_vec3(),
        pole.cross(node).as_vec3(),
        pole.as_vec3(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_body_sets_its_own_facts() {
        for body in &BODIES {
            let name = body.display_name;
            assert!(!name.is_empty() && !body.spice_target.is_empty(), "{name}");
            assert!(body.visual_radius > 0.0 && body.color[3] > 0.0, "{name}");
            assert!(
                body.physical_radius_km > 0.0 && body.mass_kg > 0.0,
                "{name}"
            );
            assert_ne!(body.pole_ra_dec_deg, [0.0; 2], "{name}");
            if body.model_file.is_none() {
                assert!(!body.texture_file.is_empty(), "{name}");
                assert!(body.mesh_subdivisions > 0 && body.roughness > 0.0, "{name}");
                assert!(
                    !matches!(body.spin, SpinModel::Iau { deg_per_day, .. } if deg_per_day == 0.0),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn au_to_scene_units_is_realistic_scale() {
        assert_eq!(AU_TO_SCENE_UNITS, 250.0);
    }

    #[test]
    fn true_scale_puts_the_moon_sixty_earth_radii_out() {
        let earth = BODIES.iter().find(|b| b.display_name == "Earth").unwrap();
        let earth_radius = earth.visual_radius * drawn_size_factor(earth, true);
        let moon_distance = (384_400.0 / KM_PER_AU * AU_TO_SCENE_UNITS) as f32;
        assert!((moon_distance / earth_radius - 60.34).abs() < 0.01);
    }

    #[test]
    fn drawn_size_factor_is_one_unless_true_scale_applies() {
        for body in &BODIES {
            assert_eq!(drawn_size_factor(body, false), 1.0);
        }
        let voyager = BODIES.iter().find(|b| b.model_file.is_some()).unwrap();
        assert_eq!(drawn_size_factor(voyager, true), 1.0);
    }

    #[test]
    fn sidereal_spin_radians_per_second_preserves_retrograde_sign() {
        assert!(sidereal_spin_radians_per_second(1.0) > 0.0);
        assert!(sidereal_spin_radians_per_second(-1.0) < 0.0);
    }

    #[test]
    fn body_poles_are_unit_vectors_and_saturn_matches_its_obliquity() {
        for body in BODIES {
            let pole = body.pole_scene();
            assert!(
                (pole.length() - 1.0).abs() < 1e-4,
                "{} pole",
                body.display_name
            );
        }
        let saturn = BODIES
            .iter()
            .find(|b| b.display_name == "Saturn")
            .unwrap()
            .pole_scene()
            .as_vec3();
        let tilt_deg = saturn.dot(Vec3::Y).acos().to_degrees();
        assert!(
            (tilt_deg - 28.05).abs() < 0.05,
            "Saturn pole tilt {tilt_deg}"
        );
    }

    #[test]
    fn pole_rotation_puts_the_ring_normal_on_the_pole() {
        let saturn = BODIES.iter().find(|b| b.display_name == "Saturn").unwrap();
        let pole = saturn.pole_scene().as_vec3();
        assert!(((pole_rotation(saturn) * Vec3::Z) - pole).length() < 1e-5);
    }

    fn unix_days(year: i32, month: u32, day: u32) -> f64 {
        let date = NaiveDate::from_ymd_opt(year, month, day).unwrap();
        date.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp() as f64 / SECONDS_PER_DAY
    }

    #[test]
    fn date_picker_range_without_spice_spans_the_full_picker() {
        let range = DatePickerRange::from_coverage(None);
        assert_eq!(range.min, DATE_PICKER_MIN);
        assert_eq!(range.max, DATE_PICKER_MAX);
        assert_eq!(range.kernel_coverage, None);
    }

    #[test]
    fn date_picker_range_keeps_a_day_inside_the_kernel_coverage() {
        // de440s: 1849-12-26 to 2150-01-22. Jumping to the first or last day
        // itself would land ~1 minute outside (TDB vs UTC), so both ends
        // move one whole day inward.
        let range =
            DatePickerRange::from_coverage(Some((unix_days(1849, 12, 26), unix_days(2150, 1, 22))));
        let first = NaiveDate::from_ymd_opt(1849, 12, 27).unwrap();
        let last = NaiveDate::from_ymd_opt(2150, 1, 21).unwrap();
        assert_eq!(range.min, first);
        assert_eq!(range.max, last);
        assert_eq!(range.kernel_coverage, Some((first, last)));
    }

    #[test]
    fn date_picker_range_never_exceeds_the_full_picker() {
        // A long-span kernel (de441 reaches 13200 BC to 17191 AD) must not
        // widen the picker past the analytic orbits' validated range.
        let range =
            DatePickerRange::from_coverage(Some((unix_days(1000, 1, 1), unix_days(3000, 1, 1))));
        assert_eq!(range.min, DATE_PICKER_MIN);
        assert_eq!(range.max, DATE_PICKER_MAX);
    }

    #[test]
    fn date_picker_range_rejects_an_inverted_coverage() {
        let range =
            DatePickerRange::from_coverage(Some((unix_days(2150, 1, 22), unix_days(1849, 12, 26))));
        assert_eq!(range, DatePickerRange::from_coverage(None));
    }

    #[test]
    fn sky_sphere_is_behind_every_body() {
        use crate::app::simulation::position_is_reconstructed;
        use chrono::Datelike;

        // No kernels in ".", so this is the analytic ephemeris in both builds.
        let ephemeris = SpiceEphemeris::new(std::path::Path::new("."));
        for date in [
            DATE_PICKER_MIN,
            NaiveDate::from_ymd_opt(2026, 12, 22).unwrap(),
            DATE_PICKER_MAX,
        ] {
            let elapsed =
                unix_days(date.year(), date.month(), date.day()) - ephemeris.unix_days_at(0.0);
            let from_sun = BODIES
                .iter()
                // The ephemeris does not place these; they sit beside their primary.
                .filter(|spec| !position_is_reconstructed(spec.spice_target))
                .map(|spec| DVec3::from(ephemeris.position_au(spec.spice_target, elapsed)).length())
                .fold(0.0, f64::max)
                * AU_TO_SCENE_UNITS;
            // Zoomed all the way out from the outermost body, looking at one
            // equally far out on the Sun's other side.
            let farthest = f64::from(MAX_ORBIT_DISTANCE) + 2.0 * from_sun;
            assert!(
                farthest < f64::from(STARFIELD_RADIUS),
                "on {date} a body can be {farthest:.0} units away, behind the sky"
            );
        }
    }
}
