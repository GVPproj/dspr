# Find a delay with an impulse

A steady tone can hide a delay. Send one sample instead, and look for the
first sample that comes back. [Build the example plugins](gain.md#try-the-example-plugins),
then run from the repository root:

```sh
out=$(mktemp -d)
plugin=target/fixtures/delay37/plughost-test-delay.vst3
dspr measure "$plugin" impulse --settle-ms 0 --offset-frames 511 \
  --amplitude 0.5 --measure-ms 20 --artifacts "$out/run" --json > "$out/report.json"
jq '{latency_frames, measurement, impulse}' "$out/report.json"
open "$out/run/case-1-impulse.svg"
```

At 48 kHz the impulse lands on **frame 511**, the last sample in the first
512-frame block. Both channels receive zeros everywhere else. The delay
returns +0.5 at raw frame 548. It declares 37 frames of latency, so dspr
reports the arrival and peak at frame **511**: **0 frames** of residual
delay. Don’t subtract `impulse.removed_frames` again.

Change `delay37` to `hidden37` and use a fresh directory. The same delay
now declares zero frames. Both markers move to frame 548, **+37 frames**
(+0.771 ms). Changing `--block-frames` to 127 doesn’t change either result.

## Read the trace

- `--settle-ms` sends zeros before the capture. `--offset-frames` adds
  zeros **inside** it. Their sum in frames is `impulse.stimulus_frame`.
  Here `--measure-ms 20` covers `[0, 960)`, including the offset.
- `arrival` is the first sample anywhere in that window with absolute
  magnitude at least `--threshold` (default 0.00001, or −100 dBFS).
  `peak` is the largest magnitude, earliest on a tie. Both retain the
  sample’s sign. Delays in frames and ms are relative to the stimulus.
- The dashed lines mark the positive and negative thresholds. At the default
  threshold they can look like one line at zero. Read the value above the plot.
- A larger second tap can put the peak after the arrival. An early arrival
  can be background noise: compare with [silence](measure.md#check-for-noise).
  No crossing means `below_threshold`, not zero delay. Invalid audio
  invalidates timing for that channel, even during settling.

The signed plot uses the same capture as the JSON. One impulse fully
describes only a **linear, time-invariant** system with a sufficiently
long capture. For a compressor, the response can depend on level and history.

## Separate echoes from ringing

A dry path can be louder than every echo. The next loudest sample can be
ringing. Look at the **signed taps** in the same capture instead:

```sh
out=$(mktemp -d)
plugin=target/fixtures/echo/plughost-test-delay.vst3
dspr measure "$plugin" impulse --settle-ms 0 --offset-frames 511 \
  --measure-ms 1600 --threshold 0.001 --artifacts "$out/run" --json > "$out/report.json"
jq '.impulse.outputs[] | {channel, echoes}' "$out/report.json"
open "$out/run/case-1-impulse.svg"
```

At 48 kHz, the fixture declares 37 frames of latency. After that correction,
both channels have a **prompt** +0.5 at lag zero and six **returns**.
The first arrives 12,000 frames (250 ms) later with amplitude +0.25.
Its `gain` is +0.25 / +0.5 = **+0.5** relative to the stimulus. The next
is +0.15: the **repeat gain** is +0.6, not +0.5. The fitted slope is
20 log₁₀(0.6) ≈ **−4.437 dB per repeat**. The dots show observed gain
magnitudes and the line shows the fit. Use the signed stems above to
distinguish alternating polarity from an ordinary decay. With more than
720 events, each pixel shows the strongest tap of each polarity. The JSON
still lists every event.

### When to trust the fit

- Set `--threshold` above the output noise floor measured with silence.
  The threshold is absolute and inclusive. There’s no automatic noise
  subtraction. Too low can merge echoes; too high can lose quiet returns.
- A new tap needs at least **1 ms of consecutive quiet samples** since
  the last crossing (rounded up, `tap_separation_frames`). Within a
  cluster, keep the strongest sample, earliest on ties. Two or more
  samples at or above threshold mark it `ambiguous`. The first crossing
  determines the kind: before the stimulus is `early`, at it is `prompt`,
  later is `return`. Early activity or an ambiguous **return** prevents a
  fit. Ringing confined to the prompt stays marked but does not disqualify
  later, isolated returns. The low-pass filter below makes only one cluster.
- Fit **all** delayed returns, never the prompt. Require at least three,
  a quiet separation after the last, decreasing magnitudes and a consistent
  polarity pattern (always same or always alternating). Fit lag in frames
  and gain magnitude in dB separately against return number by least squares.
  The slopes give spacing and decay. Maximum absolute residuals must be
  ≤0.5 frame and ≤0.25 dB. Inspect `fit.observations`, `max_error_frames`
  and `max_error_db`. A regular train is **consistent with feedback**;
  a programmed set of taps could produce the same samples.
- `capture_limited` means the final cluster lacks its quiet separation or
  the remaining silence is shorter than the last return interval (the lag
  for a single return). The six resolved returns above support a fit, but
  the window ends before a seventh could arrive. Try `--measure-ms 600`:
  only two returns fit. `events` remains available, `fit` is null and
  `unavailable` is `insufficient_repeats`. Even a completed threshold hold
  does **not** prove there are no later echoes.

For filtered returns or a path that alternates between outputs, use
[stereo delay](delay.md). It excites one input at a time and measures
isolated packets instead of fitting the peaks on each output separately.

### Catch a delay regression

```yaml
{{#include ../../examples/echo.yaml}}
```

```sh
dspr test examples/echo.yaml
dspr test examples/echo.yaml --plugin target/fixtures/echo-shifted/plughost-test-delay.vst3
dspr test examples/echo.yaml --plugin target/fixtures/echo-inverted/plughost-test-delay.vst3
dspr test examples/echo.yaml --plugin target/fixtures/multitap/plughost-test-delay.vst3
```

The original passes (exit 0). The shifted build spaces returns **12,001**
frames apart. The inverted build alternates polarity (**−0.6**) without
changing the dB slope. Each fails one metric on both channels (exit 1).
The multitap returns at 100, 230 and 410 ms: `irregular_spacing` leaves
all three checks unavailable (exit 2), not zero or a pass.

## Did the tail end?

Keep the stimulus, threshold and hold fixed. Give the example low-pass
filter progressively more time to decay:

```sh
out=$(mktemp -d)
plugin=target/fixtures/lowpass/plughost-test-delay.vst3
for ms in 11 11.25 12; do
  dspr measure "$plugin" impulse --settle-ms 0 --offset-frames 511 \
    --amplitude 0.5 --threshold 0.001 --hold-frames 16 --measure-ms "$ms" \
    --artifacts "$out/$ms" --json > "$out/$ms.json"
  jq '.impulse.outputs[0].tail' "$out/$ms.json"
done
```

Count from **arrival** through the last sample with magnitude at least
0.001 (−60 dBFS), inclusive. Even a single tap lasts one frame. The tail
is complete only after 16 consecutive samples below threshold at the
end of the capture. A later echo at or above threshold restarts the hold,
even after a longer quiet gap. A capture can’t rule out echoes beyond its end.

| Budget | End frame (exclusive) | Final quiet frames | Tail on each channel |
| --- | --- | --- | --- |
| 11 ms | 528 | 0 | truncated, ≥17 frames |
| 11.25 ms | 540 | 12 | truncated, ≥17 frames |
| 12 ms | 576 | 48 | complete, 17 frames |

On this filter the output is 0.125 × 0.75ⁿ, starting at *n* = 0 on frame
511. The strongest nonzero sample after the peak (`post_peak`) is +0.09375
on frame 512. Frame 527 is still active; frame 528 is the first below
threshold. `decay_db` compares the **last active magnitude** with the peak:
20 log₁₀(0.75¹⁶) = −39.98 dB, not a decay rate. Open each
`case-1-impulse.svg` to compare the signed traces and observation limits.

### Check a tail between echoes

For a single cluster, `tail_duration_frames` uses the completed hold as
before. With multiple events and `capture_limited: true`, a completed hold
only establishes a lower bound for assertions. It can already exceed a
maximum or satisfy a minimum-only check. Otherwise the check is unavailable
(exit 2). A truncated hold remains unavailable for all duration checks.

For example, with the echo fixture above, a 600 ms capture sees two
returns. The observed duration is 24,001 frames, but a maximum of 25,000
cannot pass: another echo could arrive. At 1,600 ms the observed duration
is 72,001 frames, enough to fail that same maximum (exit 1).

## Test for a one-sample response

```yaml
{{#include ../../examples/impulse.yaml}}
```

```sh
dspr test examples/impulse.yaml
dspr test examples/impulse.yaml --plugin target/fixtures/lowpass/plughost-test-delay.vst3 --json
```

The declared delay passes (exit 0). The low-pass filter still has zero
residual delay, but its 17-frame tail exceeds the maximum by 16 frames
(exit 1). With the filter and `measure_ms: 11.25`, the duration assertion
is `unavailable` (exit 2). A truncated tail has `lower_bound_frames`,
**not** `duration_frames`. Neither a lower bound nor a missing arrival
can pass a duration check.
