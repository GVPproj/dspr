# Turn a measurement into a test

Should your effect leave a 1 kHz tone unchanged at its default settings?
Save this as `gain.yaml` in your plugin project. Replace the plugin path.
If you expect a different gain, set `target` to your design value in dB.

```yaml
version: 1
plugin: ./build/MyPlugin.vst3
tests:
  - id: unity
    probe: tone
    frequency_hz: 1000
    level_dbfs_peak: -18
    expect:
      gain_db: { target: 0, tolerance: 0.01 }
```

Only run trusted suites: they select executable plugins. The helper isn’t a sandbox.

```sh
dspr test gain.yaml
```

Both channels must measure between −0.01 and +0.01 dB, inclusive. dspr checks
unrounded readings. Use `min` or `max` for a one-sided limit. Keep the suite
unchanged when you rebuild.

Relative plugin paths start at the YAML file. To try another build, use
`--plugin` with a path relative to your working directory. For a multi-effect
bundle, add the [inspected](measure.md) `class_id` alongside `plugin`.

## Try a known result

[Prepare the example plugins](gain.md#try-the-example-plugins), then run
this suite from the dspr repository root:

```sh
dspr test examples/gain.yaml
```

```yaml
{{#include ../../examples/gain.yaml}}
```

Both cases pass. On this delay, `25 units` halves the amplitude:
`20 log10(0.5)` is **−6.0206 dB**. The silence check uses linear RMS because
exact silence has no finite dBFS value.

## Make it fail

Change only the target in a temporary copy. Override the plugin path because
the copy lives elsewhere.

```sh
tmp=$(mktemp -d)
sed 's/target: -6.0206/target: -7.0206/' examples/gain.yaml > "$tmp/wrong.yaml"
dspr test "$tmp/wrong.yaml" --plugin target/fixtures/plughost-test-delay.vst3 \
  --artifacts "$tmp/evidence" --json
```

Both channels still measure −6.0206 dB. `signed_error` is actual minus target:
**+1 dB**, louder than expected. `quiet-output` still passes. Here the
expectation changed, not the audio.

Open `$tmp/evidence/report.json` and `settings.json`. Only the failed point
has WAVs. Compare input frames `[24000, 48000)` with raw output frames
`[24480, 48480)` for this delay’s 480-frame latency. Don’t shift JSON readings.

## Share a render

Use either a named `probe` or a `signal` with a nonempty `analyze` list
in each v1 test. The [noise suite](noise.md#assert-two-bins-without-replaying-the-filter)
shows how to combine four analyzers. Specify the signal explicitly:

- `{type: silence}`
- [Step or envelope](dynamics.md) with all fields specified as in the example suites
- `{type: impulse, offset_frames: 511, amplitude: 0.5, threshold: 0.001, hold_frames: 16}`
- `{type: tone, frequency_hz: 1000, level_dbfs_peak: -18}`
- `{type: noise, color: pink, seed: 42, from_hz: 20, to_hz: 20000, level_dbfs_rms: -18}`

Choose each analyzer at most once. Only request metrics from that list:

| Analyzer | Signals | Where to check | Output metrics |
| --- | --- | --- | --- |
| `rms` | all | `expect` | `rms` or `rms_dbfs` |
| `peak` | all | `expect` | `peak` or `peak_dbfs` |
| `dc` | all | `expect` | `dc_offset` (signed sample mean) |
| [`step`](dynamics.md) | step | `expect` | `steady`, `change`, `overshoot` (linear), `settling_frames` |
| [`envelope`](dynamics.md) | envelope | `expect_transitions` | `duration_ms`, `overshoot_db` |
| `response` | noise | `expect_bins` | `response_gain_db`, `coherence` |
| [`impulse`](impulse.md#test-for-a-one-sample-response) | impulse | `expect` | `residual_delay_frames`, `tail_duration_frames` (completed tails only) |

Each test needs at least one assertion. By default each applies to all
channels. Add e.g. `channel: left` inside the rule to narrow it.

Only `expect_transitions` requires `burst: false`; gaps have no gain reference.
Specify a 1-based `repetition` and a `transition`
(`attack` or `release`). List each pair once with one or both checks.
Unselected repetitions are not tested. A missing plateau is unavailable.

Only `response` takes `fft`. Supply `fft_length`, `window` and `overlap_frames`;
optionally limit `band_from_hz` and `band_to_hz`. List each selected
`frequency_hz` once. It must equal **bin × sample rate / FFT length** and be
inside both source and analysis bands. At 48 kHz with length 4800, 10,001 Hz
is invalid, not rounded to 10,000 Hz. A valid selector with no reliable
reading is `unavailable` (exit 2), never a pass.

For [distortion](distortion.md), use the named `probe: distortion` with
`expect_points`. Select the exact drive and, for harmonic levels, the order.
THD and THD+N use the same output fundamental and measurement window.

Next, [test a curve](curves.md) or [run the suite in CI](automation.md).
