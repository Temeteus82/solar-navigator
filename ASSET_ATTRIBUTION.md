# Asset Attribution

Last updated: 2026-12-30

This project can use external planetary textures and SPICE data files that are
not authored by Solar Navigator contributors.

## Texture Sources

### Solar System Scope

- Website: <https://www.solarsystemscope.com/textures/>
- Download script: `scripts/download_textures_solar_system_scope.sh`
- Notes: The Solar System Scope texture page lists CC BY 4.0 at time of
  writing. Verify current terms before redistribution.

Suggested attribution text:

`Contains Solar System Scope textures (solarsystemscope.com), used under terms listed by Solar System Scope.`

### DLR Dawn GIS

- Ceres mosaics: <https://dawngis.dlr.de/data/Ceres/mosaic_ceres.php>
- Vesta mosaics: <https://dawngis.dlr.de/data/Vesta/mosaic_vesta.php>
- Download script: `scripts/download_textures_minor_bodies_science.sh`

### USGS Astrogeology / New Horizons

- Pluto mosaic:
  <https://astrogeology.usgs.gov/search/map/pluto_new_horizons_lorri_mvic_global_mosaic_300m>
- Charon mosaic:
  <https://astrogeology.usgs.gov/search/map/charon_new_horizons_lorri_mvic_global_mosaic_300m>
- Download script: `scripts/download_textures_minor_bodies_science.sh`

## Fonts

### Inter

- Website: <https://rsms.me/inter/>, release 4.1
- Files: `assets/fonts/InterVariable.ttf`, embedded in the app, with its
  licence (SIL Open Font License 1.1) in `assets/fonts/Inter-LICENSE.txt`
- Changes: trimmed to Latin, punctuation, currency, arrows and maths, which also
  drops the private-use glyphs that clash with the panel's icon font:
  `python3 -m fontTools.subset InterVariable.ttf --unicodes='U+0020-024F,U+2000-206F,U+20A0-20CF,U+2190-22FF'`

## SPICE Data Sources

### NAIF/JPL

- Generic kernels index: <https://naif.jpl.nasa.gov/pub/naif/generic_kernels/>
- Download script: `scripts/download_spice_kernels.sh`

These kernels are third-party data and are not covered by this repository's
MIT license.

## Redistribution Checklist

Before publishing binaries or asset bundles:

1. Confirm source license/terms are still current.
2. Include required attribution text in release notes or docs.
3. Keep links to original data sources.
4. Do not imply endorsement by original data providers.
