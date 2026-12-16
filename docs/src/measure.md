# Measure your effect

Does your plugin make a tone louder or quieter? From your plugin project,
replace the path below with your own trusted build. The helper isolates
crashes but **isn’t a sandbox**.

```sh
dspr measure ./build/MyPlugin.vst3 tone
```

Read **gain** for each channel. Zero means no level change. A reading
of −6.02 dB means the amplitude halved. Gain compares [RMS levels](gain.md),
not the output RMS with the input peak.

The default tone is 1 kHz at −18 dBFS peak. To check a different note, try `--frequency-hz 440`.

## Change one control

```sh
dspr inspect ./build/MyPlugin.vst3 --json
```

If you’re still looking for the bundle, `dspr scan ./build` lists candidates
without loading them. Inspection runs plugin code. Check `effects` for the
layout and editable controls. For multiple effects, pass the chosen
`--class-id` on every measurement.

Use an exact title and the plugin’s units. For example, on the
[example delay](gain.md#try-the-example-plugins):

```sh
dspr measure target/fixtures/plughost-test-delay.vst3 tone --set 'Gain=25 units' --json
```

Gain displays `25.000 units`, but `setting.resolved_normalized` and
`effective_normalized` both read **0.5**. Both channels measure −6.02 dB
(±0.01 dB). Here `--set-normalized id:0=0.5` gives the same result.
Don’t guess positions from labels or reuse IDs across formats. Set programs
before individual controls.

Check `error` and `first_mismatch` even if final readback looks right.
A control can drift and return. Readings from a rejected edit are diagnostic only.

## Check for noise

```sh
dspr measure ./build/MyPlugin.vst3 silence --json
```

This sends zeros through a fresh instance. Exact silence has zero linear
`rms` and `peak`, but **null** dBFS readings. A steady bias shows up in
`dc_offset`, the signed sample mean. There’s no input level for calculating gain.

Even one NaN or infinity during settling invalidates that channel. Check
`first_non_finite`. Never play back invalid audio.

## What gets measured?

By default, both channels get the same signal at 48 kHz in blocks of up to
512 frames. After 500 ms of settling, dspr measures frames `[24000, 48000)`
(end excluded). Low tones get at least ten cycles. The readings already
account for declared latency.

Next, [test a limit](test.md) or [plot a curve](curves.md).
