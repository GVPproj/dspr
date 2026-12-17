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
