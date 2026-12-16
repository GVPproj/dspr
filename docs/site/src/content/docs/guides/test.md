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
"$dspr" test "$tmp/wrong.yaml" --plugin target/fixtures/plughost-test-delay.vst3 \
  --artifacts "$tmp/evidence" --json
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

To keep the suite fixed and change the DSP instead, [catch and fix a gain
regression](/guides/regression/) on VST3 and Audio Unit builds.

## Find the failure evidence

Open `$tmp/evidence/report.json`. It matches JSON stdout, even on failure.
Resolve each link in `artifacts` relative to the directory you supplied:

- [`settings.json`](/settings-v1.schema.json) records the plugin, parameters,
  stimulus, windows and latency for each point with host readback. Check
  `rendered`: a rejected edit can leave settings but no audio.
- `case-1-point-1-input.wav` and `case-1-point-1-output.wav` contain **both**
  channels, left then right, as 48 kHz float32. The input includes settling
  (48,000 frames total). The raw output includes 480 more frames for latency.
  Compare input **[24000, 48000)** with output **[24480, 48480)**. Don't shift
  the already compensated JSON readings.
- Case and point indices start at **1** in suite and stimulus order, not
  failure order. Each failed assertion or non-finite output keeps one pair
  per completed point. There is no WAV for the passing silence case.

Use a new or empty directory for each run. A crash can leave an error and
no resolved points; never infer silence from absent audio. If saving fails,
`artifacts.error` reports `artifact_io` and the command exits 3. Check the
original assertions and diagnostics too. Only linked files belong to the run.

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
  has `id` and `probe`. Use `expect` for `tone` or `silence`, and
  `expect_points` for `response` or `transfer`. Set `settle_ms` and `measure_ms`
  per test. Defaults match [measure](/guides/measure/); tones always measure
  at least ten cycles. Silence takes no frequency or level.
- Assert output `peak`, `rms` or signed `dc_offset` in linear sample units,
  `peak_dbfs` or `rms_dbfs` in dBFS, or `gain_db` in dB for tones. Use
  `{ target: -6.0206, tolerance: 0.01 }` or inclusive `min` and/or `max`.
  Tolerances are absolute in the metric's units. Checks use unrounded values.
  `signed_error` is actual minus target, or the distance with sign from the
  violated bound (zero inside the bounds).
- Each rule checks all channels unless scoped, e.g.
  `peak: { channel: right, max: 0.1 }`. Use `left`/`right` for stereo or
  `mono` for mono. Invalid samples on **any** channel still fail the case.

## Pin curve landmarks

Run the [response suite](https://github.com/GVPproj/dspr/blob/main/examples/response.yaml)
and [transfer suite](https://github.com/GVPproj/dspr/blob/main/examples/transfer.yaml)
against the [known filter and compressor](/guides/curves/):

```sh
"$dspr" test examples/response.yaml
"$dspr" test examples/transfer.yaml --json
```

Both pass. The filter case measures three tones at −24 dBFS peak, but only
checks two. At 100 Hz its **fundamental gain** is about −0.009 dB. At 10 kHz
it is −12.739 dB, below the −12.6 dB maximum.

```yaml
- id: lowpass-landmarks
  probe: response
  frequencies_hz: [100, 1000, 10000]
  level_dbfs_peak: -24
  expect_points:
    - frequency_hz: 100
      gain_db: { target: 0, tolerance: 0.1 }
    - frequency_hz: 10000
      gain_db: { max: -12.6 }
```

For `transfer`, fix `frequency_hz` and list `levels_dbfs_peak`. Each rule
selects one `level_dbfs_peak` and checks **RMS gain**. For example, the 4:1
compressor should give −4.5 ± 0.2 dB at −12 dBFS peak after 1500 ms of settling.
Change `4:1` to `2:1` in the transfer suite: only −12 and −6 dBFS peak fail,
with errors of **+1.5 and +3 dB** respectively (exit 1).

Use 1–256 distinct grid values and at least one `gain_db` rule. Select each
point at most once, using the exact listed value. There's no interpolation or
nearest match. All points run in grid order, even those without a rule. A
missing gain, including a fit below the [response floor](/guides/curves/#response-a-digital-low-pass),
can't pass. A host error or changed settings stops that curve.

## Trace a failed marker

Save [SVGs](/guides/curves/#save-an-svg) from the passing fixtures, then change
only the ratio in a temporary copy. Keep the original limits:

```sh
out=$(mktemp -d)
"$dspr" test examples/response.yaml --artifacts "$out/response"
"$dspr" test examples/transfer.yaml --artifacts "$out/transfer"
sed 's/4:1/2:1/' examples/transfer.yaml > "$out/ratio.yaml"
"$dspr" test "$out/ratio.yaml" --plugin target/fixtures/compressor/plughost-test-delay.vst3 \
  --artifacts "$out/failed" --json
echo "$?"  # 1
```

In `response/case-1-response.svg`, green dots mark passing checks. The
1 kHz point is measured but **not asserted**. Each gold bar shows the
allowed range only at that stimulus. A one-sided bound extends to the edge
of the panel on the allowed side. There is no tolerance between bars.

In `failed/case-1-transfer.svg`, red **#3** and **#4** mark failures on both
channels. For #4 on the right, open `failed/report.json`, find
`results[0].points[3]` and select the `right` assertion. At −6 dBFS peak
the actual RMS gain is about −6 dB against −9 ± 0.2 dB: **+3 dB** signed
error. Check the point's `observation.parameters` for the effective 2:1
ratio. The same indices identify `case-1-point-4-output.wav`. Use the JSON
for exact comparisons, especially when markers overlap or readings are
unavailable.

## Use the result in CI

Read one [v1 JSON report](/test-v1.schema.json) on stdout. A malformed suite
has a top-level `error`. Otherwise, `results` follows suite order. Look at
`test_id`, `status`, `window_frames`, `assertions` and the nested
[measurement](/measure-v1.schema.json) in `observation`. For a curve, read
`window_frames`, `assertions` and `observation` inside each `points[]` entry.
An empty `assertions` array means no rule selected that point. For `response`,
compare `actual` with `fundamental[].fundamental_gain_db`, **not** the RMS
gain in `observation.channels`. `worst_error` identifies the channel and
stimulus with the largest absolute `signed_error` across measured checks,
retaining its sign. It's null if no check could be evaluated.

The highest exit code across cases wins:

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
