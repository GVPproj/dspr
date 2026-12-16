---
title: Introduction
---

dspr (DSP Runner) measures VST3 and Audio Unit (AU) effects without a DAW
on Apple Silicon Macs running macOS 15 or later.

**v0.1.0 is unreleased.** The [direct install guide](/guides/install/) explains
how to verify and run the planned GitHub Releases download.

To try dspr from source, start with a sine wave at a known amplitude:

1. [Build locally](/build/) with Rust and Cargo.
2. [Check peak, RMS, and gain](/guides/peak-rms-gain/) before and after turning the sine down by 6 dB.

The example works entirely in memory. It checks tone generation, level measurement,
and constant gain without a plugin or audio device. It doesn't tell you how a
particular plugin processes audio.

With hosting enabled, [find and inspect a VST3 or Audio Unit](/guides/scan-inspect/),
[measure a plugin](/guides/measure/) or [verify the same measurement through a local fixture](/guides/native-fixtures/).

Next, [measure a response or transfer curve](/guides/curves/), [run a YAML regression suite](/guides/test/)
or [use the analysis skill in your plugin project](/guides/analyze/).

Look up defaults and options in the [CLI reference](/reference/dspr/) or
[use versioned reports and exit codes in automation](/integration/).
