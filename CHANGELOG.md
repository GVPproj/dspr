# Changelog

## v0.1.0 — Unreleased (draft release notes)

dspr is an MIT-licensed command-line tool for measuring audio effects and
catching DSP regressions without a DAW. The first release targets **Apple
Silicon Macs running macOS 15 or later**.

- Find VST3 and Audio Unit (AU) bundles without loading them. Inspect trusted
  effects to check channel layouts and parameters.
- Measure tone gain, silence, frequency response and transfer curves.
- Run YAML regression suites and use versioned JSON reports and exit codes
  in automation.

### Planned direct download

The [GitHub release](https://github.com/GVPproj/dspr/releases) will include the
CLI, offline help and shell completions. Follow the
[install guide](https://github.com/GVPproj/dspr/blob/main/docs/src/install.md)
to verify the checksum before extraction. The archive is **not notarized**.
If Gatekeeper blocks it, keep macOS protections enabled and build from source.
