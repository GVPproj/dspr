---
title: Catch and fix a gain regression
---

A control can read back **−6 dB** while the audio measures **−5 dB**. Rebuild
both a VST3 and an Audio Unit at the same paths, then use one unchanged
[suite](https://github.com/GVPproj/dspr/blob/main/examples/regression.yaml)
to distinguish a processing error from a bad setting or the wrong binary.

## Inspect the known-good builds

Run these commands in one shell at the repository root on Apple Silicon macOS
15+ with native Rust, Xcode Command Line Tools and `jq`. The script verifies
and builds the [plughost test plugins](/guides/native-fixtures/) under
`target/regression/`, separate from the other fixtures. Nothing is installed.
No DAW, audio device or other plugins are needed. Only inspect trusted code:
the helper isn't a sandbox.

```sh
cargo build --locked --features hosting --bin dspr
scripts/build-fixtures.sh --regression good
dspr=target/debug/dspr
suite=examples/regression.yaml
vst=target/regression/plughost-test-delay.vst3
au=target/regression/plughost-test-au.component
evidence=$(mktemp -d)
"$dspr" inspect "$vst"
"$dspr" inspect "$au"
```

Check the resolved paths, stereo support and editable `Gain` control. The
suite selects **by title**, not by ID. These particular fixtures both use a
linear multiplier from 0 to 1, initially unity. The ordinary AU under
`target/fixtures/` uses 0 to 2 instead. Don't copy a normalized setting
between formats without checking the mapping.

## Establish the baseline

The suite requests `Gain: { normalized: 0.5011872336272722 }`, or
`10^(-6/20)`. Case `minus-six` sends a 1 kHz sine at −18 dBFS peak to both
channels. At 48 kHz with 512-frame blocks it settles for 500 ms, then checks
RMS gain over frames **[24000, 48000)**. The allowed range on **each** channel
is **−6.01 to −5.99 dB**. A fresh instance must also return zero linear RMS
for the `silence` case.

```sh
run_pair() {
  shasum -a 256 "$suite"
  for plugin in "$vst" "$au"; do
    shasum -a 256 "$plugin"/Contents/MacOS/*
    rc=0
    "$dspr" test "$suite" --plugin "$plugin" \
      --artifacts "$evidence/$1-${plugin##*.}" || rc=$?
    echo "$plugin: exit $rc"
  done
}
run_pair baseline
```

Expect two exits of **0**. `--plugin` selects the local bundle directly.
Match each printed `sha256` to the executable hash immediately above that
run. Keep a separate artifact directory per phase and format.

## Change the processing, not the expectation

```sh
scripts/build-fixtures.sh --regression faulty
run_pair faulty
jq '.results[0] | .observation.plugin,
    (.observation.parameters[] | select(.title == "Gain") |
      {setting, effective_normalized, display,
       readback_db: (20 * (.effective_normalized | log10))}),
    .assertions' "$evidence"/faulty-*/report.json
```

The faulty build compiles an extra `10^(1/20)` multiplier into the sample
calculation in `scripts/regression.patch`. It's not a runtime switch. Expect
**exit 1** twice. Check the evidence in this order:

1. The suite hash is unchanged. Within each format, `bundle` and `class_id`
   stay the same but `binary_sha256` changes and matches the rebuilt file.
   A class ID alone can't distinguish two builds.
2. `settings.json` and the report show the same request and effective gain
   as before: about 0.50118723 on VST3 and 0.50118721 on AU, both **−6 dB**.
   The VST3 display `25.119 units` isn't dB. The AU has no display string.
3. Both `gain_db` assertions fail. Input RMS is about −21.01 dBFS, output
   RMS −26.01 dBFS. That's **−5 dB** of gain, not −6. `signed_error` is
   actual minus target: `−5 − (−6) = +1 dB`. The output is **louder** than
   intended. The silence case still passes.

In each `faulty-*` directory, `report.json` links to `settings.json` and the
stereo float32 files `case-1-point-1-input.wav` and `case-1-point-1-output.wav`.
Compare input **[24000, 48000)** with raw VST3 output **[24480, 48480)**
(480 frames of latency), or AU output **[24000, 48000)** (zero latency).
The JSON measurements already compensate for latency.

## Restore the gain and repeat

```sh
scripts/build-fixtures.sh --regression good
run_pair restored
```

Here are the measured gains from this run, rounded to six decimals. Left
and right agreed in each format.

| Build | VST3 gain (dB) | AU gain (dB) | Exit per format |
| --- | ---: | ---: | ---: |
| Baseline | −6.000000 | −6.000001 | 0 |
| Faulty | −5.000000 | −5.000001 | 1 |
| Restored | −6.000000 | −6.000001 | 0 |

Both hashes must now differ from the faulty binaries. A rebuild needn't be
byte-identical to the baseline. Confirm both cases pass with the **original
suite hash**. Don't update the baseline or widen the tolerance.

## Check failure isolation

Two additional VST3 builds fault only on a nonzero signal. Run the same suite:

```sh
for fault in invalid stall; do
  rc=0
  "$dspr" test "$suite" --plugin "target/regression/$fault/plughost-test-delay.vst3" \
    --artifacts "$evidence/$fault" || rc=$?
  echo "$fault: exit $rc"
done
```

- `invalid` exits **1** (`invalid_audio`). One right-channel infinity at raw
  frame 481, input frame 1, invalidates the reading even during settling.
  The right gain is null, not zero. Never play non-finite audio.
- `stall` exits **3** (`execution_error`, `helper_timeout`). There is no
  completed tone recording. In **both** runs the next `silence` case passes.

## Automate the experiment

On any platform, `cargo test --locked --test regression` checks the suite
schema and gain mapping with synthetic samples. It doesn't load a plugin.
On a compatible Mac, run the full rebuilds, hash comparisons, WAV checks and
bounded failure runs in a temporary directory:

```sh
cargo test --locked --features hosting --test native_cli regression:: -- --ignored
```
