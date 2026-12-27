# Over-engineering audit, 2026-12-27

Repo-wide audit at `edee72f` (v0.2.0). Scope: complexity only, not bugs, security or
performance. Line counts are estimates. Tick items off
as they land, and delete this file when the list is done.

**Possible total: about -1,535 lines, 0 direct dependencies, -25 transitive crates.**

Tags: `delete` (remove it), `yagni` (unneeded flexibility), `shrink` (same logic, fewer
lines), `native` / `stdlib` (Bevy or a library already does it).

## Start here

- [x] **21. `delete`: the `download` feature on `rust-spice`** (`Cargo.toml`).
  It never runs, because `.cargo/config.toml` always sets `CSPICE_DIR`, yet it builds a
  second `reqwest` (0.11) plus OpenSSL. Use
  `rust-spice = { version = "1.0.1", features = ["lock"], optional = true }`
  (default features on). In a scratch copy this removed 25 crates from the Linux build tree
  and 37 `Cargo.lock` entries. Applied 2026-12-27: clippy and tests
  pass for both feature sets on Linux; macOS and Windows not built yet.

## Large cuts

- [x] **1. `delete`: `.clinerules`, `.windsurfrules`, `.cursor/rules/`,
  `.github/copilot-instructions.md`** (236 lines).
  Hand-copied summaries that have drifted: three still say Bevy 0.18.1, wgpu 27 and WGSL.
  `AGENTS.md` replaces them. First confirm in each tool's current docs that it reads
  `AGENTS.md`.
- [x] **2. `shrink`: `AGENTS.md` and `CLAUDE.md`** (~243 lines).
  Two diverging copies of one guide. Move the full text to `AGENTS.md` and make `CLAUDE.md`
  the single line `@AGENTS.md`.
- [x] **3. `yagni`: the procedural starfield** (~175 lines; `src/app/util.rs:85`,
  `src/app/setup.rs`). **Needs a decision.**
  It only runs when the Milky Way texture is missing. Cutting it means a fresh clone without
  textures gets a plain dark sky and no sky lighting; keep the existing warning. If it
  stays, still merge its sky-sphere spawn with the near-identical one in `setup.rs`.
- [x] **4. `shrink`: `BODIES`** (~145 lines net; `src/app/types.rs:562`).
  157 lines only restate a default (`clouds: None`, `rings: None`, zero emissive, the
  standard map layout). Add `const DEFAULT_BODY: BodySpec` and end entries with
  `..DEFAULT_BODY`.
- [x] **5. `delete`: `docs/reviews/2026-10-09-full-repo-review.md`** (125 lines).
  Nothing links to it, and git history keeps it.
- [x] **6. `delete`: `scripts/sweep.sh` and `scripts/sweep.ps1`** (122 lines).
  Wrappers around one-line commands. Document `cargo sweep --time 7`, `--installed` and
  `--stamp` instead.
- [x] **7. `delete`: the procedural asteroid mesh and its two tests** (~115 lines;
  `src/app/asteroids.rs:290`).
  The four rock models are committed to git, so the fallback only covers a broken install.

## Medium cuts

- [x] **8. `shrink`: `scripts/linker-wrapper.sh`** (~45 of 58 lines). **Keep the wrapper.**
  Corrected: this first said to delete it because mold doesn't support macOS. mold 3.1.0
  (2026-12-24) does, on ARM64, as a beta, through the `-fuse-ld=mold` flag the wrapper
  already passes. What can go is the compile probe and its cache: on macOS `clang` looks for
  `ld64.mold`, so `command -v ld64.mold` should be enough. The cache is also a trap now: it is
  keyed on the compiler only, so a "not supported" result from an older mold survives an
  upgrade until `$TMPDIR/solar-navigator-linker` is deleted. Test on a Mac, including that
  the installed mold package provides `ld64.mold`.
- [x] **9. `shrink`: paired marker components** (~55 lines; `src/app/types.rs`,
  `src/app/simulation.rs:282`).
  `AtmosphereLayer`/`AtmosphereOf`, `CloudLayer`/`CloudOf` and `PlanetRing`/`RingOf` are
  always spawned together. Drop the markers, and let one shared "follows body" component
  replace three position-copying loops.
- [x] **10. `delete`: both versions of `position_au_at_utc_timestamp`** (~50 lines;
  `src/ephemeris.rs:719`).
  They format the current time as text and have CSPICE parse it back. Use
  `position_au(target, days since start_utc)`, with Horizons and SPICE both asked for the
  same whole-second time.
- [x] **11. `yagni`: the Horizons HTTP client plumbing** (~45 lines; `src/ephemeris.rs`,
  `src/app/mod.rs`, `src/app/setup.rs`).
  Drop `HorizonsHttpClient`, both `build_horizons_client` versions, and the client passed
  through four functions. Build the client inside the sync task, as `clouds.rs` does.
- [x] **12. `native`: `ring_mesh`** (~35 lines; `src/app/util.rs:26`).
  Use Bevy's `Annulus::new(inner, outer).mesh()`. Its UV axes are swapped and it faces +Z,
  so change `in.uv.y` to `in.uv.x` in `planet_ring.wesl`, rotate from `Vec3::Z` in
  `ring_rotation`, and set the resolution to 128.
- [x] **13. `shrink`: visibility toggles** (~35 lines; `src/app/render.rs:257`,
  `src/app/asteroids.rs:255`).
  Three queries with mutual `Without` filters plus a separate asteroid system. Use one query
  with `Has<...>`.
- [x] **14. `shrink`: CI** (~35 lines; `.github/workflows/ci.yml`).
  Drop the separate `cargo check` steps where clippy already runs on the same targets, and
  `run_tests`, which is always `"true"`. Keep the SPICE check in `linux-distro-compat`: no
  clippy step covers it there.

## Small cuts

- [x] **15. `yagni`: the `AsteroidBelt` resource and index lookup**
  (`src/app/asteroids.rs:93`). Make `AsteroidOrbit` the component.
- [x] **16. `shrink`: repeated yaw/pitch maths** (`src/app/camera.rs`). The pan code,
  `orbit_camera_world_position` and `set_orbit_angles` can call
  `direction_from_look_angles` / `look_angles_from_direction`.
- [x] **17. `native`: `white_pixel_image`** (`src/app/util.rs:69`). `Image::default()` is
  already a 1x1 white texture.
- [x] **18. `stdlib`: `days_in_month`** (`src/app/ui.rs:401`). The locked chrono (0.4.46)
  has `Datelike::num_days_in_month`.
- [x] **19. `yagni`: `min_distance` / `max_distance` on `OrbitCameraState`**
  (`src/app/types.rs:496`). The app never changes them; use constants.
- [x] **20. `delete`: unreachable ephemeris cases** (`src/ephemeris.rs:905`,
  `src/ephemeris.rs:367`). Horizons codes for bodies the sync skips or that aren't in
  `BODIES`, and the `e >= 0.8` branch in `solve_kepler` (the highest eccentricity here is
  0.252).

## Left alone

The raytracing experiment (`src/app/raytracing.rs`, `HoldRenderOrigin`), kept by choice.

## When applying

Run the quality checks for both feature sets, and update the guide where it mentions what
was removed (items 6, 8 and 9 to 12 touch documented names).
