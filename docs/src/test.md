# Turn a measurement into a test

Should your effect leave a 1 kHz tone unchanged at its default settings?
Save this as `gain.yaml` in your plugin project. Replace the plugin path.
If you expect a different gain, set `target` to your design value in dB.

```yaml
{{#include ../../examples/starter.yaml}}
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

Choose a named `probe` or combine analyzers on one explicit `signal`, as in
the [noise suite](noise.md#assert-two-bins-without-replaying-the-filter).
List each analyzer once in `analyze`. Include at least one check. By default
it applies to all channels; add `channel: left` inside a rule to narrow it.

{{#include ../../target/doc-input/analyzers.md}}

- [Impulse](impulse.md#did-the-tail-end): duration checks require a completed
  hold. If the capture ends between possible repeats, the observed duration
  can fail a maximum or satisfy a minimum-only check, not prove an upper bound.
  [Repeat spacing, signed gain and decay](impulse.md#catch-a-delay-regression)
  require a fit on the asserted channel.
- [Stereo delay](delay.md#catch-a-routing-or-colour-change) uses
  `probe: delay` and `expect_delay`. Check the route, spacing and low/high
  band changes per repeat. Here `channel` selects the excited **input**.
- [Step and envelope](dynamics.md): step levels are linear. For timing, use
  `burst: false` and select each 1-based `repetition` and `transition`
  (`attack` or `release`) pair once. Silent gaps have no gain reference.
- [Modulation](modulation.md#catch-a-rate-or-depth-change): allow more than
  three cycles. Rate and depth checks need a stable fit on the selected output.
- [Motion](motion.md#catch-a-depth-or-rate-change): check delay center, excursion
  or rate for a single periodic return, or range and rate for one periodic notch.
- [Noise response](noise.md): specify `fft_length`, `window` and `overlap_frames`
  in `fft`. Select exact bin centers inside both bands. At 48 kHz with length
  4800, 10,001 Hz is invalid, not rounded to 10,000 Hz.
- [Distortion](distortion.md) uses `probe: distortion` and `expect_points`,
  not a shared render. Select the exact drive and, for harmonics, the order.

Next, [test a curve](curves.md) or [run the suite in CI](automation.md).
