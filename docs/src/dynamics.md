# Measure settling and compressor timing

Two builds can have the same [transfer curve](curves.md) but react differently
when the level jumps. Use `envelope` to measure **gain over time**. To see
what happens to a constant input instead, use a [DC step](#measure-a-dc-step).
[Build the example plugins](gain.md#try-the-example-plugins) and run from the
repository root.

## Follow one gain change

```sh
out=$(mktemp -d)
plugin=target/fixtures/timing/plughost-test-delay.vst3
dspr measure "$plugin" envelope --settle-ms 50 --measure-ms 450 \
  --window-frames 48 --artifacts "$out/run" --json > "$out/report.json"
jq '.envelope.outputs[] | {channel, transitions}' "$out/report.json"
open "$out/run/case-1-envelope.svg"
```

One 1 kHz sine starts at phase zero. It runs for 50 ms at −36 dBFS peak
before measurement, then **−36 → −12 → −36 dBFS peak** for 150 ms each.
The level switches instantly at input frames 9600 and 16800. Neither phase
nor the effect resets. The measurement is `[2400, 24000)` at 48 kHz;
output times already exclude declared latency.

![Gain dips from zero to −10 dB, then recovers. Shading marks plateau windows and circles mark the 10% and 90% crossings.](recipes/timing/case-2-envelope.svg)

The rising input edge is `attack: true`; the falling edge is release.
On each channel the gain falls from 0 to −10 dB. It reaches −1 dB about
5 ms after the step and −9 dB about 45 ms after it. The **10–90% attack
interval is 40 ms**. On release the two thresholds reverse and the interval
is **80 ms**. These are measured intervals, not knob values or time constants.

### What the detector can resolve

- Divide the measurement into `1 + 2 × repetitions` segments (1–32 high/low
  pairs). Boundaries round down to whole frames. For each segment, compare
  output and input RMS in matched, non-overlapping rectangular windows.
  Only complete windows count; timestamps are centers in input frames.
  Choose a whole number of carrier cycles where possible. Each window must
  cover at least one cycle and each segment must fit at least five windows.
- At 48 kHz, 48 frames give **1 ms** resolution. Try 96 for a smoother
  reading at 2 ms. Changing the window also changes the stability check.
  Long traces retain representative points and extrema for plotting;
  timing uses all windows, not the reduced plot.
- Each plateau is the mean gain in dB over the last five complete windows,
  with at most 0.1 dB between the largest and smallest. If all five readings
  move in one direction (ties allowed), the limit is 0.01 dB instead: a slow
  ramp can otherwise look settled. The two means must differ by at least
  1 dB. From the step to the last complete window, find
  the last crossing in the direction of travel for each threshold. Interpolate
  in dB between window centers, starting at the old gain at the step.
  `overshoot_db` is the largest excursion beyond the new plateau in that
  direction, not the difference between the two plateaus.
- Timing needs at least two window readings strictly between 10% and 90%
  after the last 10% crossing. One window can straddle an instantaneous
  jump and look like a ramp. Missing plateaus, gaps or insufficient
  resolution leave timing `unavailable`. Check the reason before drawing conclusions.
  To see two bursts separated by silence, add `--burst --repetitions 2`.
  Phase advances through the gaps. Input below −120 dBFS RMS or silent
  output gives no finite gain, not 0 dB. The same floor applies to the
  whole-capture RMS gain. Use nonzero levels for timing.

## Catch a slower attack

```yaml
{{#include ../../examples/timing.yaml}}
```

```sh
out=$(mktemp -d)
dspr test examples/timing.yaml --artifacts "$out/base"
dspr test examples/timing.yaml --plugin target/fixtures/slow/plughost-test-delay.vst3 \
  --artifacts "$out/slow" --json > "$out/slow.json"
jq '.results[1].assertions[] | select(.status != "pass")' "$out/slow.json"
```

The first run passes (exit 0). The second **should fail** (exit 1): both
channels take 80 ms instead of 40 ms on attack, a signed error of +40 ms.
Release and overshoot still pass, as do both steady gains. Compare the
[static plot](recipes/timing/case-1-transfer.svg),
[report](recipes/timing/report.json) and [settings](recipes/timing/settings.json)
from the passing run with the new evidence.

The example effect holds detection for 48 frames after each input magnitude
of at least 0.08. While active it ramps down 10 dB in 50 ms (slow build:
100 ms); otherwise it ramps back in 100 ms. These linear dB ramps put 80%
of the full travel between the crossings. Allow one detector interval for
timing and 0.01 dB for gain and overshoot on these monotonic ramps. Don’t
copy those limits to an unknown compressor. Compare controls, segments and
detector settings, then [repeat the same test](agent.md#ask-for-a-timing-regression).

## Measure a DC step

[Silence](measure.md#check-for-noise) reveals bias but doesn’t tell you how
much of an input offset survives. Switch once from +0.25 to −0.25:

```sh
out=$(mktemp -d)
plugin=target/fixtures/delay37/plughost-test-delay.vst3
dspr measure "$plugin" step --from 0.25 --to -0.25 --offset-frames 511 \
  --settle-ms 0 --measure-ms 20 --artifacts "$out/run" --json > "$out/report.json"
jq '.step' "$out/report.json"
open "$out/run/case-1-step.svg"
```

Levels, band and overshoot are linear sample values. Settling pre-roll
holds `from`; the offset adds 511 frames **inside** the capture. The
baseline averages up to `hold_frames` immediately before the step. Each
of those samples must be within `band` of that mean. If startup transients
cause `unstable_baseline`, increase pre-roll in a separate run. Only
`steady`, the final hold mean including any bias, can still be measured.
With both plateaus stable, `change` subtracts the baseline from `steady`.
Here the change is −0.5, the same as the input change: `residual_ratio`
is 1 and rejection (−20 log₁₀ of the absolute ratio) is 0 dB.

Settling counts frames from the step to the start of the **final** run
within `steady ± band`, inclusive. It must last at least `hold_frames`;
a brief visit doesn’t count. An insufficient final plateau is unavailable.
Overshoot measures excess past steady in the direction of the output change.
With zero output change, overshoot is undefined and perfect rejection has
no finite dB value. For a constant input set `--from` equal to `--to`:
compare the two means for drift; there’s no step ratio or settling time.

```yaml
{{#include ../../examples/step.yaml}}
```

```sh
dspr test examples/step.yaml
dspr test examples/step.yaml --plugin target/fixtures/hidden37/plughost-test-delay.vst3
```

The declared 37-frame delay settles immediately after compensation (exit 0).
The undeclared delay takes **37 frames** (0.771 ms), failing only the
settling limit (exit 1). Don’t shift the output to make the traces agree.
