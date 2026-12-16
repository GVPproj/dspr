# Changelog

## [v0.1.0](https://github.com/GVPproj/dspr/releases/tag/v0.1.0) — 2026-12-16

dspr is an MIT-licensed command-line tool for measuring audio effects and
catching DSP regressions without a DAW. The first release targets **Apple
Silicon Macs running macOS 15 or later**.

- Find VST3 and Audio Unit (AU) bundles without loading them. Inspect trusted
  effects to check channel layouts and parameters.
- Measure tone gain, silence, frequency response and transfer curves.
- Run YAML regression suites and use versioned JSON reports and exit codes
  in automation.

The download is **not notarized**. See the [install guide](docs/src/install.md)
for source builds and checksum verification.
