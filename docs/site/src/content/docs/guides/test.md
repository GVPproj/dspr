---
title: Turn a measurement into a regression test
---

Use `dspr test` to run the same checks against a rebuilt effect. Start with a
known [gain measurement](/guides/measure/#set-and-verify-controls). On Apple
Silicon macOS 15+, run from the dspr repository root:

```sh
scripts/build-fixtures.sh
cargo build --locked --features hosting
dspr=target/debug/dspr
"$dspr" test examples/gain.yaml
"$dspr" test examples/gain.yaml --json
```

Only run trusted suites and plugins. A suite selects executable code and the
helper process isn't a sandbox. `test` writes no files by default.

## Read the checks

The runnable [gain suite](https://github.com/GVPproj/dspr/blob/main/examples/gain.yaml)
sets `Gain: { text: "25 units" }` on the test delay. This fixture displays
25 units at normalized **0.5**. It multiplies the samples by 0.5, so the
expected gain is `20 log10(0.5)` or about **−6.0206 dB**, not −6 dB exactly.

- `known-gain` sends a 1 kHz sine at −18 dBFS peak. Each channel must be
  within **0.01 dB** of −6.0206 dB RMS gain.
- `quiet-output` sends zeros through a fresh instance. Both channels must
  have zero linear RMS and DC offset between −0.00001 and +0.00001.

On this fixture both checks pass (exit **0**). At 48 kHz stereo with 512-frame
blocks, each case settles for 500 ms and measures frames **[24000, 48000)**.
The output already accounts for 480 frames of latency. The report's
`observation.parameters` shows the actual settings for each case.

## See a failure without changing the plugin

Make a temporary copy that deliberately expects **−7.0206 dB**. The copy's
relative plugin path no longer works, so override it:

```sh
tmp=$(mktemp -d)
sed 's/target: -6.0206/target: -7.0206/' examples/gain.yaml > "$tmp/wrong.yaml"
"$dspr" test "$tmp/wrong.yaml" --plugin target/fixtures/plughost-test-delay.vst3 --json
echo "$?"  # 1
```

The first case fails on **left** and **right**. Both still measure −6.0206 dB,
so `signed_error` is about **+1.0000 dB**: the output is louder than expected.
The silence case still runs and passes. This demonstrates a wrong expectation,
not a defect in the binary. Compare the captured [pass](https://github.com/GVPproj/dspr/blob/main/examples/gain-pass.json)
and [failure](https://github.com/GVPproj/dspr/blob/main/examples/gain-fail.json);
absolute bundle paths were shortened. Your fingerprint can differ. Check the
resolved `observation.plugin.bundle`, class ID, fingerprint and effective
settings before attributing a difference to processing.

## Write a suite for your build

Use the [v1 YAML schema](/suite-v1.schema.json) and the example above. The
whole suite is checked before loading the first effect, including unique
nonempty test IDs, supported metrics, valid bounds and stimulus windows.

- `version: 1`, `plugin` and a nonempty `tests` list are required. Relative
  `plugin` paths start at the YAML file's directory. CLI paths, including
  `--plugin`, start at the working directory. The override replaces the path
  before lookup, even if the original build doesn't exist here.
- [Inspect the build](/guides/scan-inspect/) first. Set `class_id` for a
  multi-effect bundle. Each entry in `parameters` uses an exact title or
  ID, for example `'id:0': { normalized: 0.5 }` **instead of** the text edit.
  Edits apply in declaration order; put program changes first. The same
  [conversion and readback checks](/guides/measure/#set-and-verify-controls)
  as `measure` apply. Don't assume another format uses the same IDs or scale.
- `sample_rate_hz`, `block_frames` and `layout` apply to the suite. Each test
  has `id`, `probe` (`tone` or `silence`) and a nonempty `expect` mapping.
  Use `settle_ms` and `measure_ms` per test. Only `tone` takes `frequency_hz`
  and `level_dbfs_peak`. Defaults match [measure](/guides/measure/); tones
  always measure at least ten cycles.
- Assert output `peak`, `rms` or signed `dc_offset` in linear sample units,
  `peak_dbfs` or `rms_dbfs` in dBFS, or `gain_db` in dB for tones. Use
  `{ target: -6.0206, tolerance: 0.01 }` or inclusive `min` and/or `max`.
  Tolerances are absolute in the metric's units. Checks use unrounded values.
  `signed_error` is actual minus target, or the distance with sign from the
  violated bound (zero inside the bounds).
- Each rule checks all channels unless scoped, e.g.
  `peak: { channel: right, max: 0.1 }`. Use `left`/`right` for stereo or
  `mono` for mono. Invalid samples on **any** channel still fail the case.

## Use the result in CI

Read one [v1 JSON report](/test-v1.schema.json) on stdout. A malformed suite
has a top-level `error`. Otherwise, `results` follows suite order. Look at
`test_id`, `status`, `window_frames`, `assertions` and the nested
[measurement](/measure-v1.schema.json) in `observation`. The highest exit
code across cases wins:

| Exit | Case status | Meaning |
| --- | --- | --- |
| 0 | `pass` | Every requested assertion passed. |
| 1 | `fail`, `invalid_audio` | An assertion missed its range or the plugin produced a non-finite sample. |
| 2 | `unavailable`, `environment_error` | A metric was unavailable, or the request, host or settings were unsuitable. |
| 3 | `execution_error` | Execution failed, for example a helper crashed. |

Check `observation.error` before using audio evidence. A rejected parameter
can leave diagnostic readings but assertions are `not_run`. Never substitute
zero for a null `actual`: exact silence has no finite dBFS level. Assert
linear `rms` or `peak` instead of a logarithmic bound for that case.
