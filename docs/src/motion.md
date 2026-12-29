# Follow delay paths and moving notches

A chorus can mix a stationary dry path with one or more moving returns.
A phaser can move a cancellation without producing a distinct echo.
`motion` shows both views of **one continuous render**: delay versus time
and local gain versus time and frequency. Unlike [carrier phase](modulation.md),
the delay axis counts samples from a known pulse, not turns of a sine.

[Build the example plugins](gain.md#try-the-example-plugins), then run from
the repository root:

```sh
out=$(mktemp -d)
for mode in chorus phaser flanger; do
  plugin="target/fixtures/$mode/plughost-test-delay.vst3"
  dspr measure "$plugin" motion --window-frames 2048 --measure-ms 8000 \
    --artifacts "$out/$mode" --json > "$out/$mode.json"
  jq '.motion.outputs[] | {channel, delays, first_sweep: .sweeps[0],
      first_pulse: (.rows[0] | {frame, status, paths, comb_spacing_hz})}' "$out/$mode.json"
done
open "$out"/*/case-1-motion.svg
```

- **Chorus:** find the line at lag zero and the separate return moving
  between 9 and 15 ms. The delay fit gives a 12 ms center, 3 ms excursion
  **either side** and about 0.5 Hz (two seconds per cycle).
- **Phaser:** follow the notch from about 1 to 2 kHz. That's a **full**
  sweep range of 1 kHz. The two allpass stages each shift phase by a
  quarter turn near that frequency; the wet path cancels the dry path.
- **Flanger:** a 1.5–2.5 ms return produces a moving comb. With equal
  dry and delayed signals the first notch is near `0.5 / delay_seconds`;
  spacing is about `1 / delay_seconds`, here 400–667 Hz. Try a 256-frame
  window instead: at 187.5 Hz/bin the teeth are too close to resolve.

For a moving delay between pulses, [track a continuous broadband signal](trajectory.md).
If no delayed return resolves, [search both sides of zero](trajectory.md#look-on-both-sides-of-zero)
before concluding that the path is missing.
Use `--compact --json` for coverage and fits without the raw motion rows.

## Which input feeds this return?

Centered pulses can cancel opposite signs. Send one input at a time, each
from a fresh instance:

```sh
plugin=target/fixtures/chorus/plughost-test-delay.vst3
out=$(mktemp -d)
for side in left right; do
  dspr measure "$plugin" motion --input "$side" --measure-ms 250 \
    --artifacts "$out/$side"
done
```

The excited output has five usable windows, prompt gain +0.5 and five
delayed detections. The other output is silent. The first right-input
pulse at frame 24256 has a right return at +720 frames. The probe uses
**the excited input** as the reference on both outputs. The ordinary
channel `gain_db` still uses each channel’s own input, so a silent input
cannot provide a gain reference there.

`--input` implies `--pulse-details`; use the latter alone to inspect a
centered render. In `--json`, read `motion.input` (omitted for shared
pulses), then each output’s `coverage` and `rows`:

- `coverage` counts complete windows by status. `invalid_audio` counts
  windows discarded for a non-finite channel. For `overlap`, try the
  suggested larger `--window-frames` and extend `--measure-ms` to retain
  enough pulses. At 16384 frames use [delay](delay.md) for longer returns.
- `routing.prompt_gain` is the signed sample at lag zero divided by the
  pulse, even below the path floor. `delayed` distinguishes a detection
  from absence at these floors and an unresolved window. A weak competitor,
  non-isolated source, overlap or ambiguous cluster can prevent a decision.
- `paths[].observation.cluster` describes a packet **not a voice**. `gate`
  runs from onset through the last crossing (exclusive end, absolute input
  frames). `width_frames` includes interior gaps. `strength` is the signed
  peak ratio; `energy` sums squared linear output samples throughout that
  gate. `centroid_frame` weights input frames by that energy. Subtract
  `row.frame` for centroid lag. Open circles on the lag plot mark centroids
  for up to 2048 clusters per output; denser views use the heatmap alone.
  A packet starting at lag zero with a later dominant peak cannot supply
  a delayed track. `untracked` explains a null ID. Even repeated agreement
  of peaks on identical pulse frames does not establish continuity.

For a routing regression, run `dspr test examples/routing.yaml`:

```yaml
{{#include ../../examples/routing.yaml}}
```

These check the mean signed prompt ratio and the fraction of windows with
delayed detections on the selected **output**. Every window must be usable;
return fraction also requires no unresolved decisions. Neither check needs
a cycle. A silent output does not pass as a measured zero.

## Search outside the prompt

A loud prompt can hide a quieter return in a peak comparison. To search
on either side of the pulse, give **all three** frame settings. The gate
and exclusion include both endpoints. Here dspr searches −32 through −5
and +5 through +96; `--exclude-prompt-frames 0` excludes only lag zero.

These bounds are for the fixtures below. For another effect, convert the
interval of interest to frames at the input rate (1 ms is 48 frames at
48 kHz). Inspect the prompt on each output before choosing the exclusion.
It masks lags, not audio: it can’t separate a return from the prompt or
tell you how many paths contributed to a merged packet. To check routing,
repeat with `--input left` and `--input right` instead of shared pulses.

```sh
b=plughost-test-delay.vst3
for mode in lead17 trail52; do
  dspr measure "target/fixtures/$mode/$b" motion --measure-ms 100 \
    --min-lag-frames -32 --max-lag-frames 96 --exclude-prompt-frames 4 --json |
    jq '.motion.outputs[0].rows[0] | {frame, prompt: .routing.prompt_gain, signed_return}'
done
dspr compare "target/fixtures/lead17/$b" "target/fixtures/trail52/$b" motion \
  --measure-ms 100 --min-lag-frames -32 --max-lag-frames 96 --exclude-prompt-frames 4
```

At input frame 24256 both prompts are zero. After each plugin's own
latency removal the first return **leads by 17 frames** and the second
**trails by 52**. Both have positive polarity: lag sign says *when*, not
whether the pulse inverted. The [comparison](compare.md) scores only these
signed lags (candidate minus reference: +69 frames). A prompt or a usable
spectrum can't fill a gap. Do not combine gates with `--metric spectrum`.

- Check `motion.return_gate` and each row's `signed_return.supported_lag_frames`.
  The requested lead must fit **both** the plugin's declared latency
  (`insufficient_lookahead`) and the space between the window's quiet guard
  and that pulse (`insufficient_window`). Staggering changes this space.
  Narrow the gate, use a longer window, or set the minimum to 0 for trails
  only. No samples come from settling or another window.
- Read `signed_return.lag_frames` only when `unavailable` is null. The
  detector groups 1% hits **before** masking; seven quiet samples separate
  packets. A packet crossing the exclusion (`merged_prompt`) or a gate
  boundary (`clipped_packet`) cannot win. Wide or multi-peaked packets
  stay `ambiguous_packet`. A peak needs 2% strength and more than a √2
  advantage over its nearest rival in level (`competing_packets`).
- `packet_count` counts packets considered; `packets` shows up to eight,
  strongest first, with inclusive first and last hits, peak lag, signed
  strength and polarity (+1 or −1). `coverage.signed_returns` counts
  detections and rejections even with `--compact`. The ordinary `paths`,
  `routing.delayed`, fits and measurement lag plot still describe the
  **nonnegative** search, not the signed gate.

## Choose the window

After silent settling, dspr sends one −12 dBFS peak impulse in each
complete window. By default both inputs receive the same signal. The lead-in keeps
pre-ringing with its pulse. At 48 kHz the default 2048-frame window gives
one row per 42.67 ms window. The example has 187 rows starting at input
frame 24256. The pulse is staggered between 1/16 and 3/16 of a window in,
so fast motion is less likely to look like a repeating slow sweep. Use the
actual pulse timestamps, not the nominal window hop, for elapsed time.
The plugins’ declared 37 frames are already removed. For plot time in ms,
subtract `measurement.start` from `row.frame`
and multiply by `motion.lag_step_ms`.

The window is also the hop and the rectangular FFT length. A longer window
allows later returns and more closely spaced features but fewer looks per
cycle. This is a **local estimate**, not a static transfer function: motion
while a response rings can blur it. Motion between pulses can alias or hide
crossings. Check another spacing before concluding a pattern repeats.
Choose a window longer than the whole response. A quiet guard can't rule
out an isolated echo arriving a window late.

`motion.outputs[].rows[]` contains the measurements behind the heatmaps:

- **Paths.** Multiply `lag_frames` by `lag_step_ms`. Resolution is one
  sample, from zero through `max_lag_frames` (1535 here). `strength` is
  signed peak divided by pulse amplitude. Samples at least 1% of the pulse
  form clusters separated by at least 0.5 ms. Only peaks reaching 2% are
  reported, but quieter clusters can still make a match ambiguous.
  `prompt` means the peak is at lag zero, not proof of dry routing.
  A hit more than three samples from the peak, or a hit two or three
  away at ≥30% of peak strength, leaves `track` null. The lag is still
  visible.
- **Gain.** `gain_db[k]` compares output and actual input FFT magnitudes at
  `k × bin_hz`, DC through Nyquist. Values bottom out at −120 dB. Input
  magnitudes at or below 0.001 of the strongest bin or 0.000001 absolute
  are null. A notch or peak needs 3 dB of prominence and three bins on
  **each** side before a turn or band edge. Frequencies interpolate local
  power. A flat extremum spanning three or more bins stays visible in
  the grid but has no resolved frequency or track.
  Comb spacing needs four notches with interleaved peaks consistent
  within 5% of the spacing, at least six bins per tooth.
- **Gaps.** `weak_input`, `silent` and `overlap` give no readings. Output
  above 1% of its window peak in the first 1/32 of the window or after
  the supported lag range flags possible overlap. Tracks require unique
  matches both ways between consecutive rows: same prompt status within
  2% of a hop for paths, same kind within eight bins for features. A path
  must keep its polarity, but sign alone can't resolve a merger. Even
  shallow extrema (≥0.25 dB) can make a match ambiguous. Comb teeth must
  keep their order.
  Don’t connect across nulls or changed IDs, or count IDs as voices.
  The plot groups bins into pixels, retaining the largest absolute
  value. Read JSON for individual values.

## Catch a depth or rate change

A fit needs an uninterrupted track spanning at least four frames of lag
or four frequency bins, at least three cycles and at least twelve pulses
per cycle. As for [modulation](modulation.md#is-it-periodic), the maximum
rate is 20 Hz, rising crossing intervals must agree within 5%, and the
repeating shape must explain at least 95% of variation (`periodicity`).
Ranges use mean extrema of complete cycles. A sufficiently long run after
a gap can still give a fit: check `observations` and `complete`. A short
capture or fixed filter can still give useful rows with no fit.

```yaml
{{#include ../../examples/chorus.yaml}}
```

```yaml
{{#include ../../examples/phaser.yaml}}
```

```sh
dspr test examples/chorus.yaml
dspr test examples/phaser.yaml
# Substitute a shallower chorus and a faster phaser: both should exit 1.
dspr test examples/chorus.yaml --plugin target/fixtures/chorus-shallow/plughost-test-delay.vst3
dspr test examples/phaser.yaml --plugin target/fixtures/phaser-fast/plughost-test-delay.vst3
```

The first two pass. The substitutions halve the excursion and double the
rate respectively. Checks use unrounded values and require **exactly one**
periodic return for delay metrics or **exactly one** periodic notch for
sweep metrics on the selected output. That track must cover the whole
capture (`complete: true`). Missing or ambiguous evidence is
unavailable (exit 2), never a zero. Changes to editable controls at block
boundaries reject the measurement. Check `error` before using readings.
