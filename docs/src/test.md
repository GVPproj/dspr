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

Next, [test a curve](curves.md) or [run the suite in CI](automation.md).
