---
title: Check a local effect
sidebar:
  order: 2
---

The [reference tone](/guides/peak-rms-gain/) checks the math without a plugin. The
`host_smoke` example sends that same tone through a compiled effect. It knows
the test fixtures’ gain mappings, not those of arbitrary plugins.

## Build and render

Use Apple Silicon running macOS 15 or later, native Rust and the Xcode Command
Line Tools. From the repository root:

```sh
scripts/build-fixtures.sh
cargo run --locked --features hosting --example host_smoke -- target/fixtures/plughost-test-delay.vst3
```

The script downloads and verifies the [plughost 0.4.2 source](https://github.com/emulette/plughost/tree/v0.4.2/test-plugins),
applies `scripts/fixtures.patch` for the controls below, builds with locked
dependencies and signs the local fixtures ad hoc under
`target/fixtures/`. The fixtures are MIT or Apache-2.0; keep the accompanying
`LICENSE-MIT` when redistributing under MIT. Nothing is installed. Inspection
and rendering run in helpers (plughost and plughost-helper 0.4.2), with no
directory scan, device, input file or DAW. A helper isolates crashes; it is **not
a sandbox**. Only run trusted code.

Each setting gets a fresh stereo instance, 48 kHz, blocks of up to 512 frames.
Both inputs receive one second of 1 kHz at −18 dBFS peak. The VST3 reports 480
frames of latency, already removed by the host. Over frames `[0, 48000)`, the
parameter readback and each channel’s measured RMS gain should all be **0.00 dB**
then **−6.00 dB** (±0.01 dB). The second pass rules out a silent bypass of the
control. Don’t use the displayed parameter number as a dB value: this VST3 uses
its normalized value as a linear multiplier. For a bundle with multiple effects,
[inspect its classes and pass `--class-id`](/guides/scan-inspect/#select-an-effect).

## Verify the Audio Unit build

```sh
cargo run --locked --features hosting --example host_smoke -- --json target/fixtures/plughost-test-au.component
```

This uninstalled AUv2 uses a **linear** gain control ranging from 0 to 2. It
reports zero latency and matches the VST3 within 0.01 dB on both channels.
Each helper loads the supplied bundle directly; dspr does not look up a
registered replacement. Check `bundle` for the resolved path. `class_id` alone
cannot distinguish builds.

As a negative check, change the path to
`target/fixtures/half/plughost-test-au.component`. This second build has the
same identity and control readback but halves the samples again. Expect exit
1 and gains of −6.02 and −12.02 dB, not the first build’s gains.

## Check timing across a block boundary

```sh
cargo run --locked --features hosting --example host_smoke -- --transition target/fixtures/delay37/plughost-test-delay.vst3
```

The input steps from zero to 0.25 at frame 511, the last frame of the first
block. The effect delays audio by 37 frames and declares 37. The host removes
37, so the first nonzero sample is at **511** in both channels. Trimming again
would put it at 474. The `zero` build also gives 511. The `hidden37` build
declares zero but delays by 37: expect **548** and exit 1. No correlation or
extra alignment hides that error.

Each step render runs continuously through startup and measurement. Gain is
measured only on `[1024, 48000)` in both input and output, excluding startup
and tail. All intervals are zero-based, start inclusive and end exclusive.

## Read the result

`--json` emits one [version 1 smoke document](/host-smoke-v1.schema.json) on
stdout. A completed check includes `passed` and two `renders`, first 0 dB
then −6 dB. `gain_db` and step-only `transition_frames` are `[left, right]`.
`latency_frames` is declared; `removed_frames` is the host’s compensation.
`window` is the measured range in the input timebase. For example, requesting
an unsupported format returns:

```json
{"version":1,"error":{"kind":"unsupported_format","message":"expected a .vst3 or .component bundle"}}
```

- **0**: both checks pass.
- **1**: gain or transition mismatch (`passed: false`), or non-finite output
  (`error.kind: non_finite_output` instead of a completed report).
- **2**: invalid or unsupported request, unavailable readback or incomplete window. This includes running without the native host.
- **3**: execution failure. `helper_crashed` and `helper_timeout` are distinct.
  A crash during shutdown fails the check even if the audio was correct.

Inspection, load, control and each processing call have a two-second stall
budget. After inspection, both renders together have five seconds of wall time,
including loading and shutdown. This also stops a responsive effect that reports
so much latency that flushing it would take millions of blocks. Neither limit
depends on the audio duration. There is no automatic retry.

Plugin stdout is discarded. Plugin stderr and available diagnostics stay on
stderr, separate from the JSON. If a call fails, the host collects diagnostics
from the helper if it is still responsive.

## Run all native checks

After building the fixtures, use Python 3.10+ for the integration tests. The
schema validator is only needed by these tests, not by Cargo or the site.

```sh
cargo build --locked --features hosting --bin dspr --example host_smoke
cargo test --locked --features hosting --test native_cli -- --ignored
python3 -m venv target/host-check
target/host-check/bin/python -m pip install fastjsonschema==2.22.3
target/host-check/bin/python scripts/check-host.py
```

The Rust CLI tests require the built fixtures, so they’re ignored in ordinary
`cargo test` runs. They check that scanning does not load either of two builds,
that inspection does, and that class selection changes the rendered latency.
The Python checks validate the JSON schemas and reject a thin Intel-only
binary, malformed reports and non-finite audio. They exercise crashes during processing and shutdown, a
rejected process call, a stall, excessive latency and a simulated blocking
prompt during inspection. They check termination and a healthy subsequent
run. The portable Rust checks never load a plugin.
