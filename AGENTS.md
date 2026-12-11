# AGENTS.md

This file provides guidance to Codex (Codex.ai/code) when working with code in this repository.

## Project Identity

Solar Navigator is an **AI agent coding experiment**. Every feature is co-created with AI
coding agents; the human author's role is to direct, review, and iterate — not to write code
manually. When making changes, favour clean, idiomatic Rust that a future agent can read and
extend with minimal context.

## Commands

### Build and run

```bash
# Portable build (no SPICE dependency — always works)
cargo run --release --no-default-features

# SPICE build (requires vendor/cspice set up first)
cargo run --release
```

### Quality checks (run both feature flag variants before committing)

```bash
cargo fmt --check
cargo check --locked --all-targets
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets

cargo check --locked --all-targets --no-default-features
cargo clippy --locked --all-targets --no-default-features -- -D warnings
cargo test --locked --all-targets --no-default-features
```

`--locked` makes cargo fail instead of silently re-resolving `Cargo.lock` when it
doesn't exactly match `Cargo.toml`. If a command fails with a `--locked` error, that
means a dependency change is genuinely needed — run the same command without
`--locked` once, review the `Cargo.lock` diff, and commit it deliberately.

### Run a single test

```bash
cargo test <test_name>
cargo test <test_name> --no-default-features
```

### Build cache and disk management

[sccache](https://github.com/mozilla/sccache) is **not** configured as the compiler
wrapper. With sccache 0.19.0 and Cargo 1.100.1, every fresh build on Windows failed under
it at `bevy_egui` with `The filename or extension is too long. (os error 206)` (verified
2026-12-09: debug, release, `dist` and clippy, both feature sets). Cargo gives every
dependency its own `-L dependency=...\build\<crate>\<hash>\out` entry, which pushes that
crate's `rustc` command past Windows' 32 767-character limit; cargo without a wrapper
copes, sccache does not. On macOS or Linux you can opt in per shell with
`RUSTC_WRAPPER=sccache`; don't put it back in `.cargo/config.toml` without a fresh
Windows build passing under it.

[cargo-sweep](https://github.com/holmgr/cargo-sweep) prunes stale build artefacts without
a full `cargo clean`. Install once, then run periodically:

```bash
cargo install cargo-sweep

# Remove artefacts older than 7 days (default)
./scripts/sweep.sh

# Remove artefacts older than N days
./scripts/sweep.sh 14

# Stamp the current build as "in use" (run before a long break)
./scripts/sweep.sh stamp

# Keep only what the installed toolchains built — the cleanup that pays after a
# Rust upgrade, which the day-based modes can never catch
./scripts/sweep.sh installed

# Nuke everything (like cargo clean)
./scripts/sweep.sh all
```

`scripts/sweep.ps1` is the PowerShell sibling and takes the same five modes
(`./scripts/sweep.ps1 installed`), so Windows needs no bash. Prefer it there: `.sh`
is associated with `git-bash.exe`, which runs the script in a detached window where
you see neither its output nor its exit code.

### First-time setup

```bash
# Linux — install system deps first (clang, libasound2-dev, libudev-dev,
# libwayland-dev, libx11-dev, libxcursor-dev, libxkbcommon-dev, libxi-dev,
# libxrandr-dev, pkg-config), then:
./scripts/setup_cspice_linux_x86_64.sh
./scripts/download_spice_kernels.sh
./scripts/download_textures_solar_system_scope.sh
./scripts/download_textures_minor_bodies_science.sh

# macOS (arm64)
./scripts/setup_cspice_macos_arm64.sh
./scripts/download_spice_kernels.sh
./scripts/download_textures_solar_system_scope.sh
./scripts/download_textures_minor_bodies_science.sh
```

```powershell
# Windows (x86_64) — native PowerShell, no bash required
./scripts/setup_cspice_windows_x86_64.ps1
./scripts/download_spice_kernels.ps1
./scripts/download_textures_solar_system_scope.ps1
./scripts/download_textures_minor_bodies_science.ps1
```

## Architecture

### Module layout

```
src/
  main.rs            — calls app::run()
  ephemeris.rs       — SpiceEphemeris + Horizons HTTP client (no Bevy)
  app/
    mod.rs           — Bevy App construction; registers all systems and resources
    types.rs         — every Resource, Component, and the BODIES constant array
    setup.rs         — Startup systems: scene spawn, texture loading, Horizons sync task
    simulation.rs    — Update systems: keyboard input, time advance, body positions
    camera.rs        — Update systems: orbit + free-fly cameras, mode toggle (F), jump/fly-to, tracking
    render.rs        — Update systems: lighting presets, visibility, window title
    asteroids.rs     — Procedural asteroid belt: Keplerian swarm spawn + per-frame update
    clouds.rs        — Earth's daily cloud mask from NASA GIBS (SPICE only): fetch, disk cache
    materials.rs     — PlanetAtmosphereMaterial, PlanetRingMaterial, CloudMaskMaterial (WESL)
    ui.rs            — egui side panel (EguiPrimaryContextPass schedule)
    theme.rs         — egui panel styling
    raytracing.rs    — experimental Solari lighting (`--features raytracing`; see docs/raytracing-notes.md)
    util.rs          — asset resolution, image/starfield helpers, format_simulation_speed
```

### Two build modes

The `spice` Cargo feature (on by default) gates all CSPICE integration with `#[cfg(feature = "spice")]`. Both code paths must compile and be correct:

- **SPICE mode**: loads NAIF kernels from `assets/spice/`, uses `rust-spice` for accurate ephemerides. Bodies not covered by the loaded kernels fall back: Ceres and Vesta to real Keplerian elements, Charon and the Galilean moons to reconstructed orbits around their primary. Dates outside the kernel's 1849-2150 coverage use the analytic orbits.
- **Fallback/portable mode**: analytic positions on real dates (`ephemeris.rs:planet_mean_elements`, `minor_body_elements`, entered through `fallback_position_au`); moons orbit their primary on circles with arbitrary phase. No native library needed.

`SpiceEphemeris` is stored as `NonSend` (`EphemerisResource`) because the SPICE lock (`Mutex<SpiceLock>`) must not be sent across threads.

### BODIES array and BodySpec

`types.rs:BODIES` is the canonical static array of all 19 rendered bodies (18 natural bodies plus the Voyager 1 probe). Every body's display name, SPICE target string, visual radius, texture filename, PBR parameters, rotation, and atmosphere config live here. Body index is the stable identifier used everywhere (queries, positions vec, camera targeting).

Globes are oriented from the absolute date by `simulation.rs:body_rotation`, from each body's IAU pole (`pole_ra_dec_deg`), `SpinModel` (`Iau` values from `assets/spice/pck00011.tpc`, `EarthRotationAngle`, or `LockedTo` a primary) and `MapLayout`. Published maps differ in centre longitude and orientation, so check each new map; see `assets/textures/README.md`.

### Coordinate remapping

SPICE uses the `ECLIPJ2000` frame (Z = ecliptic north, right-handed). Bevy uses Y-up. The remap in `simulation.rs:update_body_positions` is:

```
scene_x =  au_x  * scale
scene_y =  au_z  * scale   ← SPICE Z → Bevy Y
scene_z = -au_y  * scale   ← negate to preserve right-handedness
```

The same sign convention applies to the Horizons sync offset stored in `HorizonsSyncState::per_body_au_offset`.

### Earth's daily clouds

Earth's cloud shell (`CloudKind::Weather` in `BODIES`) shows the static `earth_clouds.png`
until `clouds.rs` delivers a real one: in SPICE mode a background task loads the mask for
the UTC day before launch from `<OS cache dir>/solar-navigator/earth-clouds/YYYY-MM-DD.png`,
or else fetches it from NASA GIBS. Two WMS requests, one after the other: the VIIRS NOAA-20
band I5 brightness temperature, day and night passes, whole globe at 4096x2048. The
palette-coloured PNG is turned back into kelvin (`clouds.rs:PALETTE`) and a ramp from
280 K (clear) to 235 K (overcast) gives the cover. The servers are shared, so keep it
cheap: one date per launch, never a simulated date (the clock and the date picker
must never trigger a fetch), at most one fetch per day per machine, no retries, seven days
kept. `CloudMaskMaterial` (`materials.rs`, `assets/shaders/cloud_mask.wesl`) draws the
map's brightness as opacity, and the shell takes Earth's rotation each frame.

### Camera modes

`OrbitCameraState::mode` (`CameraMode::Orbit | Free`) selects between two cameras; `F`
toggles, and the egui panel exposes a button. **Orbit** (default) is the target-tethered
inspection camera (drag to orbit, shift-drag to pan, scroll to zoom, click a body to
fly-to and track). **Free** is an untethered fly-cam: WASD to move, Q/E down/up, drag to
look, Shift to boost. Free-cam speed auto-scales with distance to the nearest body
(`FREE_CAMERA_*` constants in `types.rs`). Mode-switches hand off seamlessly between the
two poses.

### Horizons sync

On startup (SPICE mode only), `setup::start_horizons_sync` spawns an async task that calls NASA JPL Horizons for each body's current heliocentric position and computes per-body AU offsets relative to what SPICE reports (`per_body_au_offset`). These offsets are added each frame in `update_body_positions` to correct for any kernel/reference-frame drift. The task retries up to 5 times with exponential backoff (1 s, 2 s, 4 s … capped at 30 s). Manual retry is available via the UI button.

### Lighting and AU scale

`AU_TO_SCENE_UNITS = 250.0` is the fixed scale constant in `types.rs`.
`render.rs:apply_lighting_preset` runs every frame and is the source of truth for lighting.
Planet shading is driven by a **DirectionalLight** (`sky_fill`, 1800 lux, `shadows_enabled =
true`) so every body receives equal sunlight regardless of its distance from the Sun. Each
frame its direction is re-aimed from the Sun toward the camera's focus target, keeping the
lit hemisphere of the inspected body facing the viewer. The solar **PointLight**
(`solar_key`) is dimmed to 80 MW with shadows disabled — it only adds inner-system specular
highlights and bloom near the Sun. A low ambient (0.25) lifts the night side. The
`MainCamera` carries post-processing (`AutoExposure`, `Bloom`, SSAO) that shapes the final
image. Bodies are drawn at their physical radius by default; the panel's **True-scale bodies**
toggle (`RenderSettings::true_scale`) switches to `visual_radius`, ~15× physical size, so they
read at solar-system scale. Anything sized off a body's radius must go through
`types.rs:drawn_size_factor`.

### Asset resolution order

At runtime `util::resolve_assets_root` checks in order:
1. `SOLAR_NAVIGATOR_ASSETS` environment variable
2. Paths relative to the executable (`./assets`, `../assets`, `../../assets`, `../share/solar-navigator/assets`)
3. macOS app bundle (`Contents/Resources/assets`)
4. Compile-time source-tree fallback (`CARGO_MANIFEST_DIR/assets`)

The planet/body textures are **not stored in git** — `assets/textures/` is gitignored apart
from its `README.md`, and a fresh clone starts empty. Fetch them with
`scripts/download_textures_solar_system_scope.*` and
`scripts/download_textures_minor_bodies_science.*`; the generated GPU-compressed
`.ktx2` files (`cargo run --release --example compress_textures --features compress_textures`, BC7 on Windows/Linux, ASTC 4×4 on
Apple Silicon) are ignored by the same rule. The SPICE kernels under `assets/spice/` **are**
committed; `scripts/download_spice_kernels.*` only refreshes them. Missing textures degrade
gracefully to the body's fallback color. See `docs/gpu-profiling.md` to verify compressed
textures upload correctly and to profile the render pipeline.

### Custom shaders

`PlanetAtmosphereMaterial` (`materials.rs`) uses `assets/shaders/planet_atmosphere.wesl`. It is rendered front-face-culled with additive blending and no depth write, creating a limb-glow halo. The `params` uniform encodes `(density, rim_power, forward_phase_power, brightness)`.

`PlanetRingMaterial` (`materials.rs`) uses `assets/shaders/planet_ring.wesl` for Saturn's rings; its `planet_position` uniform is refreshed every frame (`simulation.rs:sync_ring_material_uniforms`) so the shader can cast the planet's cylindrical shadow across the ring disc.

### CSPICE build wiring

`.cargo/config.toml` sets `CSPICE_DIR = vendor/cspice/cspice` and uses `scripts/linker-wrapper.sh` on macOS arm64. The setup scripts download and unpack the pre-built CSPICE toolkit into `vendor/cspice/`.

## Key conventions

- All internal `app/` types are `pub(super)` — nothing leaks out of the `app` module.
- Bevy resources are defined in `types.rs`; systems live in the module that owns them.
- Adding a new solar-system body requires only a new `BodySpec` entry in `BODIES` (take its pole and `W` from `pck00011.tpc`, and check the map's layout) and, for SPICE, a mapping in `ephemeris.rs:horizons_command_for_target` and `spice_supports_target`.
- Both feature flag variants (`--features spice` and `--no-default-features`) must pass `cargo check`, `clippy -D warnings`, and `cargo test` cleanly — CI enforces this on every push.
