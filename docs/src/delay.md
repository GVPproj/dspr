# Trace stereo echoes and feedback colour

A ping-pong delay can look twice as long if you watch only one output.
A dark first echo doesn’t tell you whether the filter is in the feedback
loop. Look for the next echo **on either output** and compare its bands
with the previous echo, not with the dry signal.

[Build the example plugins](gain.md#try-the-example-plugins), then run
from the repository root:

```sh
out=$(mktemp -d)
plugin=target/fixtures/ping-pong/plughost-test-delay.vst3
dspr measure "$plugin" delay --settle-ms 0 --offset-frames 511 \
  --measure-ms 1600 --threshold 0.00001 --artifacts "$out/run" --json > "$out/report.json"
jq '.captures[] | {input: .probe.input, paths: .delay.outputs,
  echoes: [.delay.returns[] | {channel, delay_frames, low_db, high_db}],
  fit: .delay.fit, unavailable: .delay.unavailable}' "$out/report.json"
open "$out/run/case-1-delay-left.svg" "$out/run/case-1-delay-right.svg"
```

`delay` needs stereo. It sends +0.5 on the left with a silent right input,
then starts a fresh instance and reverses the inputs. Each plot uses its
own capture, the same one as the readings. At 48 kHz the input is on frame
511. After removing the declared 37 frames **once**, the first echo starts
on frame 12,511 on the excited side. The next starts on frame 24,511 on
the other side. The spacing is **12,000 frames (250 ms)**, not 500 ms.

| Input | Left output lags (ms) | Right output lags (ms) |
| --- | --- | --- |
| Left | 250, 750, 1250 | 500, 1000, 1500 |
| Right | 500, 1000, 1500 | 250, 750, 1250 |

Read `delay.returns` in order. Each row identifies the output, first
crossing (`onset_frame`), lag from the input (`delay_frames`), signed
`peak` and levels relative to the stimulus. The peak can move later as
filtering spreads the packet. The plot positions it at the **onset**.
`outputs[].returns` counts candidate packets, even unresolved ones.
`absent` means no delayed cluster above threshold in this capture, not
proof that a path is silent. If either output has `invalid_audio`, the other
output can still show levels, but not changes or a fit: an intervening
return may be missing. Check each capture for `error` before using it.
A rejected capture retains diagnostic observations, but `fit` is null.

## Is a return hiding under a tail?

```sh
dspr measure target/fixtures/ping-pong/plughost-test-delay.vst3 delay \
  --measure-ms 1600 --threshold 0.00001 --preview-thresholds 0.001,1
```

The primary threshold still gives six returns and 12000-frame spacing.
The preview at 1 finds no returns. Previews rerun detection on the **same
samples**; they never retry a render, choose a floor or supply a fit. A lower
floor can merge ringing into a single unresolved packet. Use up to four
distinct positive absolute levels. `--pulse-details` requests the evidence
without previews.

With `--json`, `delay.details` gives the inclusive single-sample lag limits
with both quiet guards, counts by packet outcome, a longer measurement
suggestion for a clipped trailing guard, and `previews` in request order.
The limits are geometric: other activity can narrow them. A preview keeps
all counts and the first 32 merged-timeline returns (`truncated` flags more).
Each output reports `prompt_gain` at the stimulus sample when finite and a
`prompt` cluster if one starts there. These are **not repeats**. A path’s
`unavailable` gives the first problem; inspect individual return reasons too.

`returns[].cluster` preserves the unpadded crossing gate even for a rejected
packet. Its signed `strength`, `width_frames`, `energy` and `centroid_frame`
use the [same units as motion](motion.md#which-input-feeds-this-return).
`ambiguous` flags a noncompact shape, independent of overlap between
outputs. Automatic band readings use the separate padded `gate`.

For suite checks without a feedback fit, add `same_returns` or
`cross_returns` to `expect_delay`, e.g. `cross_returns: {channel: left,
target: 3, tolerance: 0}` for the example above. These count packets on the
excited or opposite output respectively. Both routes must be resolved or
absent, with room in the window for an isolated return. `preview_thresholds:
[0.001, 1]` beside `threshold` adds diagnostics only.

## Measure a ringing packet

A long or bipolar packet can have a useful spectrum without being a
resolved repeat. Find its crossing interval in `returns[].cluster.gate`
with `--pulse-details`. Subtract `stimulus_frame` from both boundaries
to get lags. Choose a window around the entire packet, clear of neighbors.
Practice on the second return of the example:

```sh
plugin=target/fixtures/ping-pong/plughost-test-delay.vst3
dspr measure "$plugin" delay --measure-ms 800 --gate left:right:23990:24010 \
  --json | jq '.captures[0].delay | {gates: .details.gates, fit, unavailable}'
```

`--gate INPUT:OUTPUT:START:END` reads exactly **[start, end)** in frames
after the impulse, without padding. No need to add settling, offset or
latency. Here the left input produces two right samples, 0.1125 and 0.0375.
Their squared sum is **0.0140625**. Expect about **−10.4761 dB** low and
**−13.6600 dB** high, using the same band and support rules as automatic
gates. Repeat for up to 256 windows, disjoint on each path. To measure
differences, [use the same gate on two effects](compare.md#which-stereo-echoes-changed).

The gate must contain one whole delayed cluster on the requested path.
It may be `ambiguous_cluster`: the readings describe the window, not proof
of a single echo. The original rejection, return count and fit never change.
Check `unavailable`: `truncated` cuts through a cluster, `capture_limit`
runs out of capture or quiet guard, and `overlap` includes or conflicts with
other activity, including a prompt that rings into the gate. A missing or
weak packet has no energy reading. A `weak_band` leaves the unsupported band
null but keeps energy and any supported band.

Unavailable gate readings exit 2. Non-finite audio alone exits 1. If the
other side of a comparison also lacks a return in the requested gate,
[the higher code wins](automation.md#exit-codes): exit 2.

### Why did a wider gate lose a band?

Try the twelfth echo at 48 kHz. Both windows cover its eight detected
frames. Run them separately because they overlap:

```sh
plugin=target/fixtures/ping-pong/plughost-test-delay.vst3
out=$(mktemp -d)
for end in 144008 144020; do
  rc=0
  dspr measure "$plugin" delay --measure-ms 3100 --threshold 0.000001 \
    --preview-thresholds 0.001 --gate "left:right:144000:$end" \
    --json > "$out/$end.json" || rc=$?
  echo "end $end: exit $rc"
  jq '.captures[0].delay | {primary: (.returns | length),
    preview: (.details.previews[0].returns | length),
    gate: .details.gates[0]}' "$out/$end.json"
done
```

| End (exclusive) | High minimum at 18 kHz | Required floor | High gain | Exit |
| --- | ---: | ---: | ---: | ---: |
| 144008 | 4.171 × 10⁻⁶ | 4.000 × 10⁻⁶ (threshold) | −89.86 dB | 0 |
| 144020 | 3.282 × 10⁻⁶ | 4.311 × 10⁻⁶ (subthreshold sum) | null | 2 |

The extra tail samples change the spectrum **and** raise the floor. Energy
remains measurable and low gain stays near −55 dB. The preview finds nine
returns instead of twelve, but both gates use the primary threshold.
Changing `--threshold` to 0.001 would change detection itself and lose this
return. Neither gate changes the automatic fit.

Read `support.low` and `support.high` in each gate. `frequency_hz` locates
the smallest of the nine sampled magnitudes in that band (lowest frequency
on an exact tie). Compare `magnitude` with the shared `support.floor`.
Both are linear output amplitudes, **not** dB or gains divided by the input.
Equality passes. Text marks a minimum `below floor` even when rounding makes
the two look equal. `floor_source` names the largest of these bounds, in
order of preference on exact ties. The floor is **four times** that bound:

1. `threshold`: the primary crossing level.
2. `subthreshold_sum`: sum of absolute samples strictly below that level
   in magnitude, anywhere in the gate.
3. `roundoff`: 2⁻⁵² × gate length in frames × sum of all absolute samples
   in the gate.

For `weak_band`, inspect both minima even if neither gain is available.
If the packet itself is unavailable, `support` is null.

## Loop filter or output EQ?

In `ping-pong`, the first return has half the input amplitude (−6.0206 dB
in both bands). Each trip round the loop swaps channels, multiplies by
0.6 and filters with `0.75 × current + 0.25 × previous`. The second echo
reads −10.4761 dB low and −13.6600 dB high. The gap keeps widening:
`low_change_db` is about **−4.4555** and `high_change_db` about **−7.6394**
on each step. Both changes are null on the first return.

```sh
for build in output-eq independent; do
  dspr measure "target/fixtures/$build/plughost-test-delay.vst3" delay \
    --measure-ms 1600 --json | jq '.captures[] | {input: .probe.input,
      paths: .delay.outputs, first: .delay.returns[0], fit: .delay.fit}'
done
```

- `output-eq` applies the same filter **once to every wet output**. The
  first echo is already darker, but both bands change by 20 log₁₀(0.6) ≈
  **−4.4370 dB** each time. The channel alternation is unchanged.
- `independent` keeps the loop filter without swapping. Only the excited
  side has returns. The band changes match `ping-pong`.

Try a fixed EQ on just the right output:

```sh
dspr measure target/fixtures/output-eq-right/plughost-test-delay.vst3 delay \
  --measure-ms 1100 --json | jq '.captures[].delay | {
    changes: [.returns[].high_change_db], slope: .fit.high_db_per_repeat}'
```

Four echoes give three changes. The right output’s filter uses
`0.99 × current + 0.01 × previous`. The high band drops **4.5565 dB** going right
and **4.3174 dB** going left. One direction occurs twice. Giving both
directions equal weight recovers **−4.4370 dB/repeat** for either input.

### Which echoes count?

1. Set `--threshold` above the [noise floor](measure.md#check-for-noise).
   Use the [impulse tap detector](impulse.md#when-to-trust-the-fit): at
   least 1 ms of consecutive quiet separates clusters (round up to `N`
   frames). Exclude the prompt. Merge delayed clusters from both outputs
   by first crossing. Early activity or multiple lobes merged into the
   prompt invalidate the fit.
2. Require `N` quiet frames on both sides in the capture, clear of other
   clusters on **either** output. A packet can span up to `N` frames and
   must form one continuous, single-polarity lobe rising to a peak then
   falling. Require peak magnitude ≥4 times the threshold. Overlap, a
   window edge, ambiguous shape or weak peak leaves `gate` null and the
   path `unresolved`. Extend the capture for `capture_limit`.
3. The rectangular `gate` runs from the first through the last crossing
   plus `floor(N/2)` samples of padding on **each** side. Its input-frame
   `start` is inclusive and `end` exclusive. At 48 kHz the first gate in
   the example is `[12487, 12536)`. Measure the Fourier magnitude at nine
   evenly spaced frequencies including both edges of each band. Low spans
   1/64–1/32 of the sample rate, high 1/4–3/8 (750–1,500 and 12,000–18,000 Hz
   here). Average the nine gains in dB relative to the input impulse; this
   makes cascaded gains add. These are sampled gains, **not** integrated
   power or a cutoff estimate. Every magnitude must reach the
   [same floor as explicit gates](#why-did-a-wider-gate-lose-a-band).
   A weak frequency invalidates that band.
4. `fit` needs at least three resolved returns, decreasing gated energy,
   consistent polarity changes and either a single output or strict
   alternation. Fit all onset lags against return number; the maximum
   residual must be ≤0.5 frame. For each band, all **adjacent** changes
   must be available, negative and span ≤0.25 dB, or the estimate is null.
   For one output, average all changes. For alternation, average the two
   directional means. This cancels a fixed difference between outputs but
   cannot distinguish separate feedback gains in the two directions.
   Never skip a weak echo to compare nonadjacent returns.

A train that alternates in both captures is **consistent with** ping-pong.
Programmed taps can look the same. A high threshold can hide returns, and a
short capture can miss a later route change. Check the paths and gates
before interpreting a fitted slope.

## Catch a routing or colour change

```yaml
{{#include ../../examples/delay.yaml}}
```

```sh
dspr test examples/delay.yaml
dspr test examples/delay.yaml --plugin target/fixtures/independent/plughost-test-delay.vst3
dspr test examples/delay.yaml --plugin target/fixtures/output-eq/plughost-test-delay.vst3
dspr test examples/delay.yaml --plugin target/fixtures/zero/plughost-test-delay.vst3
```

`expect_delay` checks each input separately. Add `channel: left` inside
a rule to check only the **left excitation**. `first_crossed` is 1 for a
first return on the opposite output, 0 otherwise. `alternating` is 1 for
strict alternation and 0 for one output. Neither is scored without a fit.

The original passes (exit 0). `independent` fails `alternating` and
`output-eq` fails the band limits (exit 1). With `zero` there are no
returns. The checks are `unavailable` (exit 2), not measurements of zero.
Read `results[].captures[].assertions` alongside each `observation.delay`.
