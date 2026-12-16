# dspr (DSP Runner)

dspr is an MIT-licensed Rust CLI for measuring VST3 and Audio Unit (AU) effects and catching DSP regressions without a DAW. It targets Apple Silicon Macs running macOS 15 or later.

**v0.1.0 is unreleased.** [Build locally](docs/site/src/content/docs/build.md) or see the [direct install guide](docs/site/src/content/docs/guides/install.md) and [draft release notes](CHANGELOG.md) for the planned GitHub Releases download.

Run [`cargo run --example reference_tone`](examples/reference_tone.rs) to [check peak, RMS, and gain](docs/site/src/content/docs/guides/peak-rms-gain.md) without a plugin or audio device.

[Find and inspect effects](docs/site/src/content/docs/guides/scan-inspect.md), [measure a tone](docs/site/src/content/docs/guides/measure.md), [check response and transfer curves](docs/site/src/content/docs/guides/curves.md), or [run a regression suite](docs/site/src/content/docs/guides/test.md).
