# Solar Navigator — An AI Agent Coding Experiment

> **This project exists to test and demonstrate the capabilities of AI coding agents.**
> Every line of code, every architectural decision, and every feature in this repository
> has been written collaboratively with AI agents — no manual coding by the human author.
> The goal is to discover how far a non-trivial, real-world Rust application can be taken
> when the developer's role is purely to direct, review, and iterate with AI tools.

This is a 3D solar-system navigator written in Rust + Bevy. It is both a genuinely useful
application and a live benchmark of what AI agents can build, maintain, and improve in a
complex systems-programming project.

---

## Application Features

- 3D scene with interactive orbit camera (`bevy` + `bevy_egui`)
- SPICE-based planet/moon ephemerides (`rust-spice` + NAIF kernels)
- Globes turned to the real date: IAU poles and rotation, Earth's day side matching UTC, and tidally locked moons facing their primary
- Side-panel target selector with smooth camera fly-to
- Texture-driven PBR rendering with atmosphere halos and Milky Way starfield
- Even sunlight on every body: a directional light aimed from the Sun at the camera's focus, so distant planets stay visible
- Sun shadows, contact shadows and screen-space ambient occlusion (SSAO)
- Analytic fallback orbits when SPICE kernels are absent

---

## Quick Start (Portable Build)

```bash
cd /path/to/solar-navigator
./scripts/download_spice_kernels.sh
./scripts/download_textures_solar_system_scope.sh
./scripts/download_textures_minor_bodies_science.sh
cargo run --release --no-default-features
```

Textures are **not stored in git**, so the two `download_textures_*` steps are required,
not optional — without them every body renders in a flat fallback colour. They only need
running once per checkout; both scripts skip files already on disk.

## SPICE Build Prerequisites

The portable build above needs only a Rust toolchain. The SPICE builds additionally
need **libclang** on every platform — `cspice-sys` generates its FFI bindings with
`bindgen`, which loads libclang at build time. Install it once:

| Platform | libclang comes from |
|----------|---------------------|
| Linux | `clang` (plus the system deps listed in `CLAUDE.md`) |
| macOS | Xcode Command Line Tools — `xcode-select --install` |
| Windows | `winget install LLVM.LLVM`, or the `VC.Llvm.Clang` VS component |

Windows also needs the MSVC linker from the Visual Studio Build Tools C++ workload
(`winget install Microsoft.VisualStudio.2022.BuildTools`, C++ build tools selected).
If bindgen still can't find libclang after installing, set `LIBCLANG_PATH` to the
directory holding `libclang.dll` / `libclang.so` / `libclang.dylib`.

## Quick Start (macOS SPICE Build)

```bash
cd /path/to/solar-navigator
./scripts/setup_cspice_macos_arm64.sh
./scripts/download_spice_kernels.sh
./scripts/download_textures_solar_system_scope.sh
./scripts/download_textures_minor_bodies_science.sh
./scripts/generate_app_icon.sh
cargo run --release
```

## Quick Start (Linux x86_64 SPICE Build)

```bash
cd /path/to/solar-navigator
./scripts/setup_cspice_linux_x86_64.sh
./scripts/download_spice_kernels.sh
./scripts/download_textures_solar_system_scope.sh
./scripts/download_textures_minor_bodies_science.sh
cargo run --release --features spice
```

## Quick Start (Windows x86_64 SPICE Build)

```powershell
Set-Location C:\path\to\solar-navigator
.\scripts\setup_cspice_windows_x86_64.ps1
.\scripts\download_spice_kernels.ps1
.\scripts\download_textures_solar_system_scope.ps1
.\scripts\download_textures_minor_bodies_science.ps1
cargo run --release --features spice
```

The Windows setup is fully native PowerShell — no bash, Git Bash, or WSL required. Each
download script accepts `-Force` to re-download files that are already present.

---

## Controls

| Input | Action |
|-------|--------|
| Left / right drag / scroll | Orbit and zoom camera |
| Shift + left drag | Pan camera |
| Click a body | Select it and fly the camera to it |
| `F` | Toggle Orbit camera ↔ Free-fly camera |
| `W`/`A`/`S`/`D`, `Q`/`E` (Orbit mode) | Orbit and zoom camera |
| `W`/`A`/`S`/`D`, `Q`/`E` (Free mode) | Fly forward/left/back/right, down/up |
| Drag (Free mode) | Look around |
| Shift (Free mode) | Boost movement speed |
| `Space` | Pause / unpause simulation (the app starts paused) |
| `Up` / `Down` | Increase / decrease simulation speed |
| `Backspace` | Reset simulation state and camera |
| Side panel | Select a target, jump camera, set date and display options |

## Modes

- **SPICE mode** — used when required kernels exist under `assets/spice/`.
- **Fallback mode** — analytic Keplerian orbits; used automatically when kernels are absent
  or when built with `--no-default-features`.

The window title shows the current mode and selected body.

---

## Quality Checks

```bash
cargo fmt --check
cargo check --locked --all-targets
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets

# Also validate the portable (non-SPICE) build profile:
cargo check --locked --all-targets --no-default-features
cargo clippy --locked --all-targets --no-default-features -- -D warnings
cargo test --locked --all-targets --no-default-features
```

---

## GPU Profiling & Debugging

For inspecting the render pipeline (e.g. verifying the BC7/ASTC compressed
textures upload with mipmaps) and profiling GPU cost, see
[`docs/gpu-profiling.md`](docs/gpu-profiling.md). It covers RenderDoc, AMD
RGP/RMV, NVIDIA Nsight, and Xcode (macOS), plus how to force a capturable wgpu
backend.

For whether the asteroid belt should move to GPU compute, and why native
CUDA/ROCm are the wrong fit next to the wgpu device Bevy already owns, see
[`docs/gpu-compute-asteroid-belt.md`](docs/gpu-compute-asteroid-belt.md).

---

## Asset Resolution

At runtime, assets are resolved in this order:

1. `SOLAR_NAVIGATOR_ASSETS` environment variable (if it points to a directory)
2. Path relative to executable (`./assets`, `../assets`, `../../assets`, `../share/solar-navigator/assets`)
3. macOS app bundle path (`Solar Navigator.app/Contents/Resources/assets`)
4. Source-tree fallback (`<repo>/assets`)

---

## Bundle / Package Builds

```bash
# macOS
./scripts/package_macos_arm64.sh           # → dist/Solar Navigator.app
FEATURES=raytracing ./scripts/package_macos_arm64.sh   # with the Solari experiment

# Linux
./scripts/package_linux.sh                 # → dist/linux/ (.tar.gz, .deb, .AppImage)
WITH_SPICE=0 ./scripts/package_linux.sh    # portable build (no CSPICE needed)

# Windows (PowerShell)
.\scripts\package_windows.ps1              # → dist/windows/ (.zip)
.\scripts\package_windows.ps1 -Portable    # portable build (no CSPICE needed)

# Windows installer (requires NSIS — `winget install NSIS.NSIS`)
# Builds both SPICE and fallback binaries; the installer asks the
# user which one to install, then downloads textures in the background.
.\scripts\package_windows_installer.ps1    # → dist/windows/solar-navigator-<ver>-win64-setup.exe
```

## Linux Distro Coverage

CI validates native builds on:

- Ubuntu 24.04 · Debian 12 · Fedora 42 · Arch Linux

Each distro is tested in both portable (`--no-default-features`) and SPICE modes.

---

## Asset Notes

- Textures from Solar System Scope — check their terms before redistributing.
- Textures are not tracked in git (`assets/textures/` is ignored apart from its README);
  the `scripts/download_textures_*` scripts are the only way to obtain them, and the
  packaging scripts above simply copy whatever `assets/` holds — so run the downloads
  before building a bundle.
- SPICE kernels *are* committed under `assets/spice/`; `scripts/download_spice_kernels.*`
  only refreshes them.
- Texture filenames expected by the app are documented in `assets/textures/README.md`.
- `scripts/generate_app_icon.sh` creates `assets/icon/AppIcon.icns` for macOS packaging.

---

## Project Policies

| Document | Purpose |
|----------|---------|
| `LICENSE` | MIT |
| `THIRD_PARTY_NOTICES.md` | Third-party dependency notices |
| `ASSET_ATTRIBUTION.md` | Texture / asset attributions |
| `CONTRIBUTING.md` | Contribution guide |
| `.github/SECURITY.md` | Security policy |
