# Track pitch shifts, tremolo, autopan and vibrato

Does a sustained note change level, pitch or both? Send one steady sine
through the effect. `modulation` follows the carrier through the render;
it doesn’t need level plateaus or a modulation rate that lands on an FFT bin.

[Build the example plugins](gain.md#try-the-example-plugins), then run from
the repository root:

```sh
out=$(mktemp -d)
for mode in tremolo autopan vibrato; do
  plugin="target/fixtures/$mode/plughost-test-delay.vst3"
  dspr measure "$plugin" modulation --frequency-hz 1000 --level-dbfs-peak -18 \
    --measure-ms 8000 --artifacts "$out/$mode" --pitch --json > "$out/$mode.json"
  jq '.modulation | {stereo, outputs: [.outputs[] |
    {channel, first: .points[0], pitch, amplitude, frequency, phase}]}' "$out/$mode.json"
done
open "$out"/*/case-1-modulation.svg
```

Each plot and its readings use the same capture. Without `--artifacts`
there’s no SVG or settings file. Check `error` before trusting a trace:
modulation checks every editable control at block boundaries, even ones you
didn’t set. A change that reverts still rejects the capture (exit 2).
Compare the two channels:

| Example | What moves? | Right minus left |
| --- | --- | --- |
| `tremolo` | Peak amplitude at 0.5 Hz, about 50% depth | 0 rad |
| `autopan` | Peak amplitude at 2 Hz, about 75% depth | ±π rad: one peaks as the other dips |
| `vibrato` | Phase swings ±1 rad at 5 Hz; frequency moves about ±5 Hz around 1 kHz | 0 rad for both; no stable amplitude cycle |

The tremolo multiplies the input by a gain varying from 0.25 to 0.75.
Depth is `100 × (high − low) / (high + low)`, not a dB change. Frequency
and phase depth are half the peak-to-peak swing, in Hz and radians. For
the vibrato fixture the phase is `sin(2π × 5t)` radians on a **1 kHz**
carrier. Its derivative divided by 2π is `5 cos(2π × 5t)` Hz. The two
rates being equal doesn’t mean the depth units are interchangeable.

## How much did the pitch shift?

```sh
dspr measure target/fixtures/delay37/plughost-test-delay.vst3 modulation \
  --frequency-hz 1000 --measure-ms 8000
```

Expect a **stable shift of 0 Hz**, with 3,993 valid deviations from 3,995
windows per channel. A steady 1,005 Hz output instead would give +5 Hz
(+8.63 cents); 995 Hz would give −5 Hz (−8.68 cents). None needs a cycle.

Use `--json --pitch` to include the summary alongside the original trace,
or `--json --compact` for just the summary and cycle fits. In
`modulation.outputs[].pitch`, `median_hz` and `median_cents` describe
all supported deviations. Convert each deviation with
`1200 × log2((carrier_hz + deviation_hz) / carrier_hz)` before taking the
median. `mad_hz` is the median absolute deviation from `median_hz`.
`valid_fraction` divides `valid_points` by `total_points`, including both
missing endpoints of each run in the denominator. Gaps never count as zero.

Use `stable.hz` and `stable.cents` for fixed detuning. These are the same
medians, but **only** when at least 95% of windows have a reading, one run
spans at least 100 ms between centers (`longest_run_points` counts centers),
and the full `range_hz` is at most 0.1 Hz. Even one large excursion rules
out stability. This describes just the measured interval, not the plugin's
behavior beyond it. Vibrato can have a median near zero while `stable` is
null (`unavailable: excess_variation`). Other reasons are `low_coverage`,
`short_run`, `no_deviation` and `non_finite_output`. The last two have no
medians; non-finite audio has no windows or fraction either.

To check the stable shift, run this suite:

```yaml
{{#include ../../examples/pitch.yaml}}
```

`dspr test examples/pitch.yaml` passes. Change the left target to 5 for a failure
(exit 1), or run `dspr test examples/pitch.yaml --plugin target/fixtures/vibrato/plughost-test-delay.vst3`
for unavailable offsets (exit 2). Use a [scalar grid](grid.md#find-pitch-plateaus)
to check several control positions.

## Read a trace

The carrier runs through settling and measurement. Keep it at least 800 Hz
from DC and Nyquist, above −100 and at most 0 dBFS peak. At 48 kHz the
example measures frames `[24000, 408000)`. Each `modulation.outputs[].points[]`
entry covers a complete 481-frame window, with centers 96 frames (2 ms)
apart. The first `frame` is 24240 in **input time**. The declared 37 frames
on `tremolo` and `vibrato` are already removed. Divide by `settings.sample_rate_hz`
for seconds, or subtract `measurement.start` first to match the plot.

- `amplitude_peak` is the linear peak of the output carrier, not the raw
  sample peak or the gain. The detector projects input and output onto
  the carrier over ±5 ms. It averages three Gaussian weights (0.85 ms
  standard deviation) half a hop apart in a 1:2:1 ratio. This suppresses
  fast motion near the point rate that could otherwise look like a slow
  cycle. Small frequency offsets are corrected; fast changes are smoothed.
- `phase_rad` is output phase relative to input. Each valid run starts
  wrapped to ±π, then follows the nearest turn. The carrier must dominate
  the local power and remain above −100 dBFS peak. Each half-hop on either
  side of the center needs an audible sample. Silence, estimated offsets of
  125 Hz or more and visible jumps of at least π/2 per hop break the track.
  Faster motion can hide whole turns. **Never infer absolute delay from one
  carrier** or join runs across a gap.
- `deviation_hz` is the centered change in unwrapped phase over two hops,
  divided by elapsed seconds and 2π. It’s null at both ends of a run.
  Missing phase doesn’t erase amplitude. Non-finite audio invalidates the
  affected output, including samples outside the measured window.

## Is it periodic?

Look at `amplitude`, `frequency` and `phase` separately. Allow **more than
three cycles** in the measurement; settling doesn’t count. For the 0.5 Hz
example the point centers span 3.994 cycles. The default 500 ms isn’t enough.
An unmodulated carrier, irregular motion or a short capture can give useful
points and a null fit. That’s a completed observation, not a rate of zero.

The fit targets slow, repeating motion up to 20 Hz with one clear rising
midpoint crossing per cycle. It fits a line to interpolated crossing times.
At the 20 Hz boundary the fit allows up to 0.003 hop of accumulated
crossing-time error from interpolation and reports at most 20 Hz.
Intervals must agree within 5% of the fitted period and the trace must span
at least three periods. The minimum peak-to-peak spans are 0.002 rad,
0.02 Hz or, for amplitude, 0.00002 linear and 0.1% depth. Phase and
frequency fits require an uninterrupted track. Fades through silence can
still support an amplitude fit. An estimated offset of 125 Hz or more rules
it out: the detector losing the carrier can look like a drop in gain.

`shape` averages complete cycles at 32 equally spaced phases from the first
valid point, in the **point’s units**. Depth uses the mean highs and lows of
complete cycles, not just those 32 values. `periodicity` is the fraction of
variation explained by the repeating shape across the entire trace, including
partial cycles; a fit needs at least 0.95. Sharp edges, multiple peaks or
changing rates can defeat this test. Inspect the plot before naming a waveform.

`modulation.stereo` compares the **modulation**, not carrier phase. It reports
the right minus left angle of the cycle’s fundamental in radians, wrapped
to ±π. It’s null for mono, a weak fundamental, a missing fit or more than
0.02 cycle of accumulated rate difference.

## Catch a rate or depth change

```yaml
{{#include ../../examples/modulation.yaml}}
```

```sh
dspr test examples/modulation.yaml
# Keep the same limits but substitute the faster, deeper autopan.
dspr test examples/modulation.yaml --plugin target/fixtures/autopan/plughost-test-delay.vst3
```

The first passes. The second exits 1: both channels are 1.5 Hz faster and
about 25 percentage points deeper. Assertions compare unrounded values.
A missing fit makes a rate or depth check unavailable (exit 2), even for
an upper bound. For pitch or phase use `frequency_rate_hz`, `frequency_depth_hz`,
`phase_rate_hz` and `phase_depth_rad` under `expect`.
