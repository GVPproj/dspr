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

For a waveshaper, [compare harmonics across drive](distortion.md).
RMS gain alone can’t distinguish a stronger third harmonic from added noise.
To investigate a line missing from the input, [check two-tone products or
repeat a suspected alias at another rate](lines.md).

## Read a spectrum

What frequencies are in the output? [Prepare the example plugins](gain.md#try-the-example-plugins)
and send the [reference tone](gain.md) through a flat delay. Each command
measures input and output together and plots that same render.

```sh
out=$(mktemp -d)
plugin=target/fixtures/plughost-test-delay.vst3
for n in 4800 9600; do
  dspr measure "$plugin" spectrum --settle-ms 0 --measure-ms 1000 \
    --fft-length "$n" --window rectangular --artifacts "$out/$n"
done
open "$out/4800/case-1-spectrum.svg"
```

At 48 kHz, doubling the FFT length halves the bin spacing. Compare these
readings on the input and both outputs (±0.01 dB):

| FFT length | Segments | Spacing | 1 kHz bin | Sine peak | Power density there | Full-band RMS |
| --- | --- | --- | --- | --- | --- | --- |
| 4800 | 10 | 10 Hz | 100 | −18 dBFS | −31.01 dBFS/Hz | −21.01 dBFS |
| 9600 | 5 | 5 Hz | 200 | −18 dBFS | −28.00 dBFS/Hz | −21.01 dBFS |

The same power occupies a narrower bin. In `report.json`, find the bin by
`bin` in `spectrum.input.bins` or `spectrum.outputs[].spectrum.bins`.
`peak_dbfs` estimates the peak of a **bin-centered sinusoid**. Try
`--frequency-hz 1005` at length 4800: the energy spreads across bins.
A periodic `--window hann` reduces distant leakage but widens the main peak.
A spectrum shows levels, **not** the gain of a [filter](curves.md).

Full scale is sample magnitude 1. dspr averages squared FFT magnitudes
over complete segments before converting to dB. It corrects amplitude for
window gain (rectangular 1, Hann 0.5) and power for noise bandwidth
(1 or 1.5 bins respectively). One-sided spectra double amplitude or
power, respectively, except at DC and Nyquist. Exact zero reads as `null` in dB.

For `band_rms_dbfs`, sum linear densities times the bin spacing and take
10 log₁₀ of that power. `--band-from-hz` and `--band-to-hz` include both
edges by bin center, without splitting bins. Check `fft.frames`: incomplete
final segments don't contribute, and `--overlap-frames` reuses samples.

## Replay the same noise

White, pink and brown noise have power densities proportional to 1, 1/f
and 1/f² respectively. To check the actual input, start with unity gain on
the [example delay](gain.md#try-the-example-plugins):

```sh
dspr measure target/fixtures/plughost-test-delay.vst3 noise --color pink \
  --seed 42 --from-hz 20 --to-hz 20000 --level-dbfs-rms -18 \
  --settle-ms 0 --measure-ms 10000 --json > pink.json
jq '{probe, stimulus, gains: [.channels[].gain_db]}' pink.json
```

At 48 kHz the 480,000-frame input measures **−18.00 dBFS RMS**, not
−18 dBFS peak. Its peak is **−2.99 dBFS** (crest factor 15.01 dB),
and both gains are 0 dB. Peaks above full scale stop the run rather than
clipping or turning the signal down.

The generator assigns seeded phases to Fourier pairs within the source
band, excluding DC and Nyquist. It normalizes **all** frames, including
settling. Changing the total duration can change every sample.
`stimulus.sample_sha256` fingerprints those samples in frame order as
little-endian float32, interleaved left then right for stereo, without
latency flush. Check this hash, not just the seed (default 42).

Unlike the centered sine, broadband power spreads across many bins.
Halving bin width roughly halves the average white-noise power **per bin**
without changing the total. Compare density in dBFS/Hz or integrate the
same band. Pink noise already has less energy at high frequencies: a
quiet output bin alone doesn't show attenuation. [Check gain and coherence](noise.md)
from that same noise render.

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

Next, [check the delay](impulse.md), [measure settling and compressor timing](dynamics.md),
[test a limit](test.md) or [plot a curve](curves.md).
