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

After publication, download `dspr-0.1.0-macos-arm64.tar.gz` and `SHA256SUMS`
from the same [GitHub release](https://github.com/GVPproj/dspr/releases).
From their folder, run `shasum -a 256 -c SHA256SUMS` before extracting.
Proceed only if the sole result is `dspr-0.1.0-macos-arm64.tar.gz: OK`.

Extract the archive and run `./bin/dspr --help` from the resulting
`dspr-0.1.0-macos-arm64/` folder without sudo. The folder also contains
man pages and Bash/Zsh completions under `share/`, plus `LICENSE`,
`THIRD-PARTY-NOTICES` and `INSTALL.md`.

**Not notarized:** Gatekeeper may block the download even after checksum
verification. Keep macOS protections enabled. See the
[install guide](https://github.com/GVPproj/dspr/blob/main/docs/site/src/content/docs/guides/install.md)
for the trusted source build and removal instructions.
