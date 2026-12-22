# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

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

### Platform support

Windows (x86_64), Linux (x86_64), and **macOS on Apple Silicon (aarch64) only**.
Intel/x86_64 macOS is intentionally unsupported — `src/main.rs` has a
`compile_error!` guard that fails the build on that target (Apple no longer
ships Intel Macs, CSPICE is vendored for arm64, and the GPU texture path assumes
Apple Silicon's Metal feature set).

Every platform is capped at `types.rs:MAX_FRAME_RATE` (60 fps) by
`render.rs:cap_frame_rate`; vsync alone let a 240 Hz display drive 240 fps. Under
that uncapped load the app once hard-froze a Windows/AMD system (Vulkan) while a
browser was decoding video on the same GPU.

**DX12 works only with bevy_egui's bindless mode off** (`app/mod.rs` builds
`EguiPlugin` with `bindless_mode_array_size: None`). With it on, the DX12 device
on the AMD dev machine (RX 6900 XT, driver 26.9.2) was removed (`0x887A0005`)
within seconds of startup. A Radeon GPU Detective capture on 2026-10-16 showed a
GPU page fault in egui's `fs_main`, at the sampler-array lookup wgpu's DX12
backend uses for `binding_array<sampler>`; the earlier bisect never touched the
UI, and the D3D12 debug layer and GPU-based validation reported nothing.
Retested on 2026-10-17 after the Bevy 0.20 upgrade (wgpu 30, bevy_egui 0.43.1,
same driver): with bindless back on, two DX12 runs (~1 and ~2.7 min) ran clean,
although neither crate's bindless or DX12 sampler code changed in substance, so
the cause of the change is unknown. Bindless stays off anyway — the panel draws
only a couple of textures. Do not re-enable it without a longer DX12 test. wgpu's default pick on Windows is still
Vulkan; force DX12 with `WGPU_BACKEND=dx12` (see `docs/gpu-profiling.md` for the
RGD workflow). Two test launches made while a video was playing hard-froze
Windows, so stop any video playback before launching a GPU test build.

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
doesn't exactly match `Cargo.toml`. Without it, an agent or contributor on a
different machine can trigger an incidental re-resolution (e.g. after touching
`Cargo.toml`, or running `cargo update`) and the resulting lockfile churn gets
committed by accident. If a command fails with a `--locked` error, that means a
dependency change is genuinely needed — run the same command without `--locked`
once, review the `Cargo.lock` diff, and commit it deliberately.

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

# macOS (arm64) — install the Xcode Command Line Tools first for libclang
# (`xcode-select --install`), then:
./scripts/setup_cspice_macos_arm64.sh
./scripts/download_spice_kernels.sh
./scripts/download_textures_solar_system_scope.sh
./scripts/download_textures_minor_bodies_science.sh
```

`download_textures_minor_bodies_science.sh` needs an image resizer: ImageMagick
(`magick`, or the older `convert`) on Linux, or nothing extra on macOS, where it falls back
to the built-in `sips`. All three download scripts skip files that already exist — pass
`--force` to re-fetch.

```powershell
# Windows (x86_64) — native PowerShell, no bash required. Install the MSVC
# linker and libclang first (both one-time, and both needed by the SPICE
# build):
#   winget install Microsoft.VisualStudio.2022.BuildTools --override `
#     "--wait --quiet --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
#   winget install LLVM.LLVM
./scripts/setup_cspice_windows_x86_64.ps1
./scripts/download_spice_kernels.ps1
./scripts/download_textures_solar_system_scope.ps1
./scripts/download_textures_minor_bodies_science.ps1
```

### libclang is required by the SPICE build on every platform

`cspice-sys` generates its FFI bindings with `bindgen` at build time, and bindgen
loads `libclang` dynamically. Without it the SPICE build fails in the dependency's
build script, long before any project code is compiled:

```
error: failed to run custom build command for `cspice-sys v1.0.4`
  Unable to find libclang: "couldn't find any valid shared libraries matching:
  ['clang.dll', 'libclang.dll'] ..."
```

Where it comes from per platform: `clang` from the distro package manager on Linux,
the Xcode Command Line Tools on macOS, and either `winget install LLVM.LLVM` or the
`Microsoft.VisualStudio.Component.VC.Llvm.Clang` component on Windows. If bindgen
still can't find it, point it there explicitly — `LIBCLANG_PATH=C:\Program Files\LLVM\bin`
on Windows, or the equivalent directory holding `libclang.so`/`libclang.dylib`.

The portable build (`--no-default-features`) needs none of this: it has no
`cspice-sys` dependency, so it builds with only a Rust toolchain and a linker.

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
    camera.rs        — Update systems: orbit + free-fly cameras, mode toggle (F), jump-to, tracking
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

- **SPICE mode**: loads NAIF kernels from `assets/spice/`, uses `rust-spice` for accurate ephemerides. Bodies not covered by the loaded kernels fall back: Ceres and Vesta to real Keplerian elements from the JPL Small-Body Database (`ephemeris.rs:CERES_ELEMENTS`/`VESTA_ELEMENTS`, propagated on absolute dates), Charon and the Galilean moons to reconstructed orbits around their primary. `de440s.bsp` covers only 1849-12-26 to 2150-01-22, so `SpiceEphemeris` reads that window with `spkcov` at startup and answers dates outside it from the portable-mode analytic orbits, each turned and scaled about its primary to meet the kernel's at the nearer edge (`ephemeris.rs:OrbitJoin`), so nothing jumps when the clock crosses it; the date picker is clamped to the window (`types.rs:DatePickerRange`) and the panel says when the running simulation has left it. CSPICE's default error action is ABORT (print a traceback, exit the process), so the lock is switched to RETURN with `quiet()` and every call is followed by `check()` — keep that pairing for any new SPICE call, or a bad input terminates the app.
- **Fallback/portable mode**: every analytic position is on a real date. Planets use JPL's "Approximate Positions of the Planets" mean elements (`ephemeris.rs:planet_mean_elements`, Table 2a/2b, within ~0.3° of Horizons over 1600–2200); Ceres, Vesta and Pluto use JPL Small-Body Database osculating elements (`minor_body_elements`; two-body Pluto drifts to ~2° by 1600/2200); Voyager 1 its fitted line. Moons orbit their primary on circles with arbitrary phase. No Horizons sync runs in this mode, so `reqwest` is a `spice`-only dependency and `ephemeris.rs:HorizonsClient` is an empty stand-in. No native library needed.

`SpiceEphemeris` is stored as `NonSend` (`EphemerisResource`) because the SPICE lock (`Mutex<SpiceLock>`) must not be sent across threads.

There is one launch instant: `SpiceEphemeris::start_utc()`, read once at construction. The SPICE epoch (`base_et`), every analytic position (`unix_days_at`), the panel's date label (`SimulationEpoch`) and the date picker's initial value all derive from it, so "simulation day 0" is the same date everywhere. Don't read `Utc::now()` for anything that means launch time; the Horizons sync's own timestamp is the one legitimate separate "now".

### BODIES array and BodySpec

`types.rs:BODIES` is the canonical static array of all 19 rendered bodies (18 natural bodies plus the Voyager 1 probe). Every body's display name, SPICE target string, visual radius, texture filename, PBR parameters, rotation (pole, spin model, map layout), and atmosphere config live here. Body index is the stable identifier used everywhere (queries, positions vec, camera targeting).

Every globe's orientation is a function of the absolute date (`simulation.rs:body_rotation`), never of time since launch, so a date always shows the same face and a date jump turns the globe with the clock. Three fields drive it, with values from `assets/spice/pck00011.tpc`:

- `pole_ra_dec_deg`: the IAU north pole, J2000 equatorial. `BodySpec::pole_scene` converts it; `types.rs:pole_rotation` stands the mesh's +Z on it with +X on the equator's node, and Saturn's rings lie in its equatorial plane (`types.rs:ring_rotation`). Venus and Uranus spin left-handed about their IAU pole (negative rate); Pluto's and Charon's pole is the right-hand-rule one, so Charon's orbit runs the same way about it.
- `spin` (`SpinModel`), giving the prime-meridian angle `W`: `Iau` is the kernel's `w0 + rate x d` in TDB days; `EarthRotationAngle` is `ephemeris.rs:earth_rotation_angle_radians`, so Earth's subsolar point is the real one for the displayed UTC; `LockedTo` turns longitude 0 to a primary geometrically, for the Moon, the Galilean moons, Pluto and Charon. Locking is deliberately not the kernel's `W`: those orbits can have an arbitrary phase (always for the reconstructed moons, in portable mode for the Moon), which a real rotation model wouldn't face. The cost is no lunar libration.
- `map` (`MapLayout`): where the texture's longitudes are. Published maps differ, so **check every new map**: Moon, Mars, Mercury, Io and Charon are centred on 0°; Ceres, Pluto, Europa, Ganymede and Callisto on 180° (their GeoTIFFs' `CenterLong` key confirms it); Solar System Scope's Venus is rotated half a turn with south up. Vesta's is centred on 330°: DLR's label says 180°, but in Dawn's "Claudia" longitudes, and the IAU system ("Claudia Double-Prime", which the kernel's `W` uses) reads 150° more. See `assets/textures/README.md`.

`SpinModel::Iau` uses only constant and linear terms, not the kernel's periodic ones. The largest of those, Mars's, change over centuries and are folded into its constants at their present values. `simulation.rs:body_frames_match_cspice` holds the frames CSPICE's `pxform` returns (within 1°: Neptune's pole is the worst, at 0.5°), stored as data because CSPICE allows one lock per process, and the tests there check both spin senses against the actual `Transform` maths, so don't add a sign flip to "fix" a visual impression without updating them. Earth's pole and the other poles ignore precession, so accuracy falls slowly away from J2000. `simulation.rs:spin_angle_radians` remains for what has no surface longitudes: Venus's cloud shell and the asteroid swarm.

Charon and the Galilean moons are *reconstructed*: `update_body_positions` skips them in the ephemeris pass and `apply_*` places them from their primary's scene position with `ephemeris::satellite_offset_au`, the one satellite rule (also used for the Moon in portable mode), phased on absolute Unix days. The ephemeris reports the origin for them, and the Horizons sync skips them (`simulation.rs:RECONSTRUCTED_TARGETS`).

A body with `model_file: Some(..)` (currently only Voyager 1) is spawned from a glTF scene
under `assets/models/` instead of a textured sphere; the model is authored in metres and
scaled so `physical_radius_km` (its bounding radius) maps to `visual_radius`. Voyager is in
no loaded kernel, so `ephemeris.rs` places it on a linear escape trajectory fitted to JPL
Horizons (target `-31`) state vectors, anchored to wall-clock time; the Horizons sync
corrects the residual. It flies ~170 AU (~42 000 scene units) out, and several times that at
the ends of the date picker's range; `STARFIELD_RADIUS` has to exceed the camera's distance to it, or
the sky sphere hides it. Spawning glTF scenes needs Bevy's `reflect_auto_register`
feature (enabled in `Cargo.toml`); without it the scene spawner panics on unregistered
types.

### Coordinate remapping

SPICE uses the `ECLIPJ2000` frame (Z = ecliptic north, right-handed). Bevy uses Y-up. The remap in `simulation.rs:update_body_positions` is:

```
scene_x =  au_x  * scale
scene_y =  au_z  * scale   ← SPICE Z → Bevy Y
scene_z = -au_y  * scale   ← negate to preserve right-handedness
```

The same sign convention applies to the Horizons sync offset stored in `HorizonsSyncState::per_body_au_offset`.

### Floating origin

World (scene-space) positions live in **f64** — `BodyRuntime::positions`, the
`WorldPosition` component, and `OrbitCameraState::target`/`free_position`. Only offsets from
the `RenderOrigin` resource are ever rounded to f32. `camera.rs:update_camera_transform`
sets the origin to the camera's world position each frame (so the camera `Transform` has
zero translation), and `render.rs:apply_render_origin` (in `PostUpdate`, before transform
propagation) writes `Transform::translation = WorldPosition - RenderOrigin` for every
follower entity. Without this, f32 world coordinates at Voyager's ~42 000 units snap to a
0.004-unit grid (~11 cm on the probe model), which shredded its dish and lattice boom.

Rules that follow from it:

- Systems that move something with the simulation write its `WorldPosition`, never
  `Transform::translation` directly (rotation/scale stay on `Transform`).
- Anything drawn or computed in render space must subtract `RenderOrigin` in f64 first:
  the trail/orbit gizmos do, and run `.after(update_camera_transform)` so they use this
  frame's origin.
- Anything that reads `BodyRuntime::positions` runs `.after(update_body_positions)` (see
  the `Update` schedule in `mod.rs`). That system is NonSend and waits for the main thread,
  so an unordered reader can run first on a worker thread and use last frame's positions —
  at the 100 000× speed cap an atmosphere halo would trail its planet by half a radius.
- Systems that move the camera go in the camera chain in `mod.rs:add_update_systems`, and
  anything in `Update` that reads `OrbitCameraState` runs `.after(update_camera_transform)`.
  A test there fails on any unordered pair sharing the clock, bodies, camera or origin.
- **The Sun is not at the render origin.** The custom WESL shaders receive its render-space
  position in a `sun_position` uniform (`render.rs:sync_shader_sun_positions`) rather
  than assuming `(0, 0, 0)`.
- The sky sphere deliberately has no `WorldPosition`: left at the render origin, it is
  always centred on the camera.
- With `--features raytracing` and Solari on, the origin is *not* the camera's position
  (`HoldRenderOrigin`, `camera.rs:held_origin`): it keeps a fixed offset from the nearest body,
  because Solari reuses last frame's samples by render-space position. So never assume the
  camera is at `(0, 0, 0)` in render space; use its `Transform`, or `view.world_position` in
  shaders.

### Horizons sync

On startup (SPICE mode only), `setup::start_horizons_sync` spawns an async task that calls NASA JPL Horizons for each body's current heliocentric position and computes per-body AU offsets relative to what SPICE reports (`per_body_au_offset`). These offsets are added each frame in `update_body_positions` to correct for any kernel/reference-frame drift. The task retries up to 5 times with exponential backoff (1 s, 2 s, 4 s … capped at 30 s). Manual retry is available via the UI button.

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
inspection camera (drag to orbit, shift-drag to pan, scroll to zoom; picking a body in the
panel's target list jumps to it and tracks it). A pan is kept in `OrbitCameraState::pan_offset`, so tracking follows
the body plus the pan exactly, with no easing (easing trailed a fast body off screen); jumping to or
re-tethering on a body zeroes it. **Free** is an untethered fly-cam: WASD to move, Q/E down/up, drag to
look, Shift to boost. Free-cam speed auto-scales with the distance to the nearest body
(`FREE_CAMERA_*` constants in `types.rs`) so the same controls work for close inspection
and interplanetary travel. Mode-switches hand off seamlessly — entering Free seeds the
fly-cam from the orbit pose; leaving re-tethers to the selected (or nearest) body without
snapping the view. The orbit-only systems (`orbit_camera_input`, `track_selected_body`) early-return when in Free mode, and `free_camera_input` is inert in
Orbit mode. `update_camera_transform` branches on the mode to build the final transform.

The main camera renders only the window area right of the side panel
(`render.rs:fit_viewport_beside_panel`), so its subject is centred in the visible view.
Solari ignores a viewport's offset, so while it is on (`--features raytracing`) the camera takes
the whole window with a shifted projection instead (`raytracing.rs:fit_view_under_panel`).

### Lighting and AU scale

`AU_TO_SCENE_UNITS = 250.0` is the fixed scale constant in `types.rs`.
`render.rs:apply_lighting_preset` runs every frame and is the source of truth for lighting
— the values spawned in `setup.rs:setup_scene` are immediately overwritten by it. Planet
shading is driven by a **DirectionalLight** (`sky_fill`, 1800 lux, `shadows_enabled = true`)
so every body receives equal sunlight regardless of its distance from the Sun. Each frame
its direction is re-aimed from the Sun toward the camera's focus target, keeping the lit
hemisphere of the inspected body facing the viewer. The solar **PointLight** (`solar_key`)
is dimmed to 80 MW with shadows disabled — it only adds inner-system specular highlights and
bloom near the Sun. A low ambient (0.25) lifts the night side.

The `MainCamera` carries post-processing that shapes the final image: `AutoExposure` (range
kept to ±2 stops, well inside Bevy's ±8 default: planet shading has no inverse-square dimming
to compensate for, and a wider range over-brightens a frame of mostly black sky), `Bloom`, and
SSAO (fed by depth/normal prepasses), plus `ContactShadows`. Bodies are drawn at their physical
radius by default: the panel's **True-scale bodies** toggle (`RenderSettings::true_scale`) starts
on. Turning it off draws them at `visual_radius`, ~15× their physical size, so they read at
solar-system scale. Meshes are always built at `visual_radius`, and
`simulation.rs:apply_body_scale` rescales `Transform::scale` by `types.rs:drawn_size_factor`; its
"last applied" state starts at `false`, so the true-scale default is applied on the first
`Update`. That covers only entities spawned in `Startup`, so anything spawned later with a
body-sized mesh must apply the factor itself. Anything sized off a body's radius (camera framing
and zoom floor, the ring umbra) must go through that factor, not read `visual_radius` directly.
Moon distances are real in both modes; Voyager keeps its display size.

Bevy's world-unit defaults for the sun's shadow cascades and depth bias, SSAO radius and
thickness, and contact shadows are tuned for a ~10-unit view, but views here run from Voyager close-ups
(~0.036 units per metre) to the whole system. `render.rs:scale_view_dependent_effects`
therefore rescales that whole default set uniformly with the camera's focus distance
(`camera.rs:view_focus_distance`) every frame — set new effects up the same way rather than
hard-coding world-unit values.

`render.rs:fit_shadow_cascades` then rebuilds Bevy's cascades for the main camera. Bevy rounds a
cascade's width up to a whole unit (~600 000 km) and fixes its texel grid to the render origin,
i.e. to the moving camera; the refit has no minimum width and fixes the grid relative to the Sun.
It must stay between Bevy's `UpdateDirectionalLightCascades` and `UpdateLightFrusta` sets.

The sky's image-based light is filtered once, not every frame.
`setup.rs:sync_environment_lighting_from_sky` gives the camera a `GeneratedEnvironmentMapLight`,
which Bevy re-filters on the GPU every frame for as long as the component exists (~3.6 ms on the
RX 6900 XT, more than the rest of the frame). The render-world system
`setup.rs:detect_environment_map_filtered` flags the first frame the filter actually ran (its
pipelines compile asynchronously, so frame counting is unsafe), and
`setup.rs:freeze_filtered_environment_map` then removes the component, leaving the filtered
`EnvironmentMapLight` in place. Changing the sky at runtime would therefore need the component
re-added and the flag cleared.

### Asset resolution order

At runtime `util::resolve_assets_root` checks in order:
1. `SOLAR_NAVIGATOR_ASSETS` environment variable
2. Paths relative to the executable (`./assets`, `../assets`, `../../assets`, `../share/solar-navigator/assets`)
3. macOS app bundle (`Contents/Resources/assets`)
4. Compile-time source-tree fallback (`CARGO_MANIFEST_DIR/assets`)

The planet/body **textures are not stored in git**. `assets/textures/` is gitignored apart
from its `README.md`, so a fresh clone has no maps at all — fetch them with
`scripts/download_textures_solar_system_scope.*` and
`scripts/download_textures_minor_bodies_science.*`. Both skip files already on disk; pass
`--force` / `-Force` to re-fetch. The locally generated GPU-compressed `.ktx2`
containers fall under the same ignore rule. **The SPICE kernels in `assets/spice/` are
committed** (`de440s.bsp`, `naif0012.tls`, `pck00011.tpc`, `gm_de440.tpc`), so
`scripts/download_spice_kernels.*` is only needed to refresh them — re-running it reproduces
the committed files byte for byte (verified 2026-08-01). Missing textures degrade gracefully
to the body's fallback color, and a missing Milky Way backdrop additionally logs a warning
from `setup.rs:setup_scene`.

Because the scripts are now the only source, every filename the app looks for has to be
obtainable from them — adding a texture to `BODIES` means adding it to the download scripts
in the same change. Two entries are not one-to-one with a body name: `venus_clouds.png`
comes from Solar System Scope's `4k_venus_atmosphere.jpg` (there is no 8K product), and
`vesta.png` is fetched only in `FULL_RES=1` / `-FullRes` mode, because the only
equirectangular Vesta mosaic published anywhere is a 357 MB DLR product — in fast mode Vesta
renders in its fallback colour. The Solar System Scope endpoint **is reachable from curl**
(verified 2026-08-23, no User-Agent spoofing needed) — but not from every client; see the
traps below.

Three traps live in that endpoint, all already handled by the scripts — do not "simplify"
them back out:

- The **`8k_` prefix is a product name, not a resolution.** `8k_sun`, `8k_jupiter` and
  `8k_saturn` are served at 4096×2048, not 8192×4096. The per-body comments in the scripts
  record the resolution each URL actually returns — keep them accurate, since nothing in
  git can be diffed against any more.
- **Unknown texture names soft-404**: the site answers HTTP 200 with an HTML error page
  instead of a 404, so `curl -f` never fires and the HTML would be written into a `.jpg`.
  `8k_uranus.jpg` and `8k_neptune.jpg` do exactly this — there is no 8k product for those
  two, which is why they stay on `2k_`. Both scripts download to a temp file and verify the
  magic bytes before moving it into place.
- **`Invoke-WebRequest` is refused, `curl` is not.** The site 403s PowerShell's HTTP client
  whatever User-Agent it sends (a browser string buys one request, then the block returns),
  while the identical curl request succeeds every time. So the `.ps1` shells out to
  `curl.exe` (in System32 since Windows 10 1803) rather than trying to disguise
  `Invoke-WebRequest`. The minor-bodies hosts (USGS, DLR) have no such filter, so that
  script still uses `Invoke-WebRequest`.

The shell scripts have one non-obvious guard of their own: under Git Bash on Windows,
`convert` resolves to Windows' own filesystem-conversion tool, so the ImageMagick probe
checks the `-version` banner before accepting that candidate.

Body surface textures are loaded through `util::resolve_texture_load_path`, which prefers a same-stem GPU-compressed container (`.ktx2` → `.dds` → the configured `.jpg`/`.png`) when present. `examples/compress_textures.rs` (`cargo run --release --example compress_textures --features compress_textures`) encodes the downloaded maps into block-compressed, mipmapped, zstd-supercompressed KTX2 tagged sRGB; the `ktx2` and `dds` Bevy loaders read raw BCn/ASTC (no Basis transcoder), so the `zstd_rust` backend keeps the app builds free of native deps. The 8K Milky Way backdrop stays uncompressed because its pixels are read CPU-side to build the environment cubemap. The block format is chosen at compile time: **BC7 on Windows/Linux desktop GPUs, ASTC 4×4 on macOS (Metal supports ASTC, not BC7)**. The encoder is [`ctt`](https://github.com/cwfitzgerald/ctt), the library behind Bevy 0.20's `CompressedImageSaver`, called directly. It compiles C++ encoders (astcenc, Compressonator, etcpak) with the system C++ compiler, which is why it sits behind the opt-in `compress_textures` feature, which neither app build enables. Bevy's own asset-processor route (`compressed_image_saver` + `asset_processor`, evaluated 2026-10-17) was rejected: it switches the whole app to `AssetMode::Processed` (every asset served from `imported_assets/`, the packaging scripts would ship that tree), puts the C++ build into every app build, compresses all PNG/JPG by default (the backdrop would need a `.meta` opt-out), and processes at app launch. It also hangs headless, because the real `ImageLoader` is registered only by `bevy_render` once a GPU device exists. Because these compressed containers are generated locally per machine and never committed (nothing under `assets/textures/` is), each platform only ever holds its own format and the format-blind loader needs no platform logic. A single cross-platform asset set would instead need Basis Universal (UASTC), which the project avoids for its C++ build dependency.

To verify the compressed textures actually upload as block-compressed + mipmapped on the GPU, and to profile the render pipeline, see `docs/gpu-profiling.md` (RenderDoc, AMD RGP/RMV, NVIDIA Nsight, Xcode on macOS, and how to force a capturable `WGPU_BACKEND`).

### Custom shaders

Custom shaders are **WESL** (`.wesl`): since Bevy 0.20 a `.wgsl` file goes to wgpu raw, so
`#import` and `#{MATERIAL_BIND_GROUP}` fail to parse and the material's pipeline silently never
builds (one `failed to create shader module` error in the log). Write
`import bevy_pbr::render::forward_io::VertexOutput;` and `@group(constants::MATERIAL_BIND_GROUP)`.

`PlanetAtmosphereMaterial` (`materials.rs`) uses `assets/shaders/planet_atmosphere.wesl`. It is rendered front-face-culled with additive blending and no depth write, creating a limb-glow halo. The `params` uniform encodes `(density, rim_power, forward_phase_power, brightness)`. Because only back faces are drawn, every visible normal points away from the viewer; the `shell` uniform carries the grazing-ray value the shader needs to fade the glow from the planet's limb out to the shell's edge.

The orbit rings (`render.rs:draw_orbit_paths`) are the ellipses `ephemeris::heliocentric_orbit`
returns for each body on the current date, turned and scaled slightly (`orbit_ring`) to pass through
the body where it is drawn, since the kernel's position differs from the analytic one; the
`semi_major_axis_au`/`orbital_period_days` fields in `BODIES` are display facts for the panel
only and drive no geometry.

`PlanetRingMaterial` (`materials.rs`) uses `assets/shaders/planet_ring.wesl` for Saturn's rings. Its `planet_position` uniform (render space, like `sun_position`) is refreshed every frame by `simulation.rs:sync_ring_material_uniforms` so the shader can cast the planet's cylindrical shadow (umbra) across the ring disc.

### CSPICE build wiring

`.cargo/config.toml` sets `CSPICE_DIR = vendor/cspice/cspice` and uses `scripts/linker-wrapper.sh` on macOS arm64. The setup scripts download and unpack the pre-built CSPICE toolkit into `vendor/cspice/`.

## Key conventions

- All internal `app/` types are `pub(super)` — nothing leaks out of the `app` module.
- Bevy resources are defined in `types.rs`; systems live in the module that owns them.
- Adding a new solar-system body requires only a new `BodySpec` entry in `BODIES` (take its pole and `W` from `pck00011.tpc`, and check the map's layout) and, for SPICE, a mapping in `ephemeris.rs:horizons_command_for_target` and `spice_supports_target`.
- Both feature flag variants (`--features spice` and `--no-default-features`) must pass `cargo check`, `clippy -D warnings`, and `cargo test` cleanly — CI enforces this on every push.
