# Track a delay through a splice

A steady pitch offset need not have a measurable cycle. A pulse shows one
return, but not what happened between pulses. Use `trajectory` to look for a
delayed copy of a continuous broadband signal. It measures lag relative to
the input after removing **only** the plugin’s declared latency.

## From pitch to a reset

[Build the fixtures](gain.md#try-the-example-plugins). These examples need
only dspr. The fixtures illustrate separate observations, not a claim that
a pitch shifter uses a particular algorithm.

```sh
b=plughost-test-delay.vst3
f=target/fixtures
dspr measure "$f/shift/$b" modulation --frequency-hz 1000 --measure-ms 8000
dspr grid "$f/shift/$b" --axis normalized:Detune=1,0.95,0.8 --scalar pitch-hz,pitch-cents
dspr measure "$f/ramp/$b" trajectory --settle-ms 3750 --measure-ms 500
dspr test examples/trajectory.yaml
```

1. At 48 kHz, after 500 ms settle, the 1 kHz carrier becomes 1005 Hz on
   the left and 995 Hz on the right. Look for **+5 and −5 Hz** (+8.635 and
   −8.678 cents), 3993 valid deviations per channel and no stable cycle.
   [Pitch](modulation.md) does **not** establish an absolute delay.
2. Check the grid’s effective positions. The first two settings give the
   same shifts; the last gives +4 and −4 Hz. This samples a plateau, not its
   exact endpoints. For raw evidence, use a [checkpoint](grid.md).
3. The ramp fixture adds one frame of lag per 200 output frames. Every
   192000 frames the delay drops by 960. In the half-second measurement,
   look for two fitted ratios near **0.995** and a jump near frame **192000**
   (within one 256-frame hop). For seed 42 the inferred jump is about
   −960.02 frames. Its interval is unavailable: only one reset was observed.
4. The suite below checks the unrounded signed
   jump to ±2 frames. A wrong sign fails (exit 1). Override with
   `--plugin target/fixtures/zero/plughost-test-delay.vst3` for a prompt
   with no delayed reading (exit 2), not a zero-frame jump.

```yaml
{{#include ../../examples/trajectory.yaml}}
```

## Choose the input and the gate

```sh
dspr measure target/fixtures/hidden37/plughost-test-delay.vst3 trajectory \
  --input right --output right --seed 73 --window-frames 1024 --hop-frames 256 \
  --min-lag-frames 1 --max-lag-frames 96 --candidates 3 --json
```

Expect 37 frames, even though declared latency is zero. Noise is white from
20 Hz to 0.48 times the sample rate, −18 dBFS RMS over settling and capture.
The first channel is the default for both selectors. Only the selected
input is excited; the stimulus levels describe that channel. The hash
covers **all** interleaved samples. Repeat with the opposite input for
routing. To preserve both supplied channels, replace `--seed 73` with
`--wav phrase.wav` using a [supported recording](measure.md). For mono,
omit the selectors or use `mono`. No resampling, summing or new pre-roll.

`--json` keeps the observations and fits. With `--artifacts DIR` inspect
`case-1-trajectory.svg` for gaps, competing peaks and reset bounds. Add
`--compact --json` to `measure` with `trajectory`, `motion` or `modulation`
to keep summaries and fits but clear the raw arrays (`compact: true`) **after**
plotting. A mono noise suite with `analyze: [response, trajectory]`, `fft`
and `trajectory` settings saves both plots from the same render. For two builds,
[compare trajectories and windowed nulls](compare.md) from the same pair of renders.

## Look on both sides of zero

If [motion](motion.md) finds usable pulses but no distinct delayed return,
the moving peak might arrive **before** the compensated prompt. Repeat with
continuous noise and a negative minimum. For example:

```sh
b=plughost-test-delay.vst3
dspr measure "target/fixtures/lead17/$b" trajectory --settle-ms 50 --measure-ms 400 \
  --min-lag-frames -64 --max-lag-frames 96 --artifacts target/lead-plot
dspr test examples/trajectory-lead.yaml
```

At 48 kHz the fixture delays the signal by 75 frames and declares 92.
After dspr removes those 92 frames once, expect **−17 frames** (output
leads input), starting at input frame **2912**. This is a causal delay,
not evidence that the plugin predicted its input. Positive lag means
output trails input. The default gate remains **+1 to +2048**. Choose a
minimum down to −32768 and a maximum from 1 to 32768. Keep the gate narrow
enough to see the motion in the plot. The same flags work with `--wav` and
[compare](compare.md).

Expect **71 of 72** supported windows here. The last complete output window
ends at the input end. It would need 64 more input frames to test the
whole gate. A latency flush cannot supply them. The suite below checks
a steady ratio (1 ± 0.0001), not the size of the lead.

```yaml
{{#include ../../examples/trajectory-lead.yaml}}
```

The plot shows the prompt separately when detected; hover a peak for the
input frame and lag. With `--compact --json`, `trajectory.readings` keeps
the first and last supported input frames and their measured lags, even
without a fit. A single reading appears once; no support omits the field.
At a merge, inspect the candidates but leave the gap. Even a hop that
skips from one sign to the other cannot prove a single path, slope or reset.

## What a reading supports

- Windows start at measurement start. The timestamp is the start plus half
  the window (rounded down), in absolute input frames. Incomplete final
  windows are omitted. Earlier real input, including settling, supplies lag
  history. Negative lags need later real input too. Missing either edge
  makes the row `truncated`, not padded or wrapped. At least one window
  must support the whole gate. If any part of the fitted window leads by
  more than the declared latency, even by a fraction of a frame, the match
  is `insufficient_lookahead`, not scored.
- The search uses normalized cross-correlation at integer lags on the
  central 256 frames. A local fit over four slices can recover a peak smeared
  by motion. Each slice searches near the central peak. Fast changes can
  escape that local search even inside a wide lag gate. Full-window
  correlation and signed gain use the actual input
  energy for each candidate. Fractional lag is a refinement, not sub-sample
  accuracy guaranteed for filtered material. Try a shorter window for fast
  motion; longer windows mix more of both sides of a splice.
- Lag zero is measured separately as `prompt`, never subtracted. Silence,
  indistinguishable channels, a single carrier, weak matches, close
  competitors and unresolved crossings leave gaps. A delayed match needs
  absolute correlation ≥0.30 and a margin ≥0.15 when there is an alternative.
  Two separated peaks ≥0.32 are competing evidence, not two identified voices.
  In a signed search, a second peak ≥0.32 too close to separate, or a match
  less than two frames from a detected prompt, also leaves a gap. A prompt
  collision cannot bound a reset. If the prompt alone explains the output
  (squared correlation ≥0.999), other peaks may just be the input matching
  itself. Inspect the candidates; don't count them as returns.
  `coexistence` gives first and last centers where both were observed. Their
  difference is **not** a proven crossfade duration: one window can straddle
  an abrupt switch. Limiting reported candidates does not force a winner.
- On a train of pulses 128 frames apart, a 37-frame delay also looks like
  165 frames. Setting the minimum lag to 96 doesn't make 165 a reliable
  answer. If another lag supplies the same input window, the row is
  `periodic`. A stereo WAV can also contain its own delay: if R is L delayed
  by 37 frames, passing R through unchanged does not prove L → R routing.
  A copy on the other input makes the route `indistinguishable`.
  Both checks compare full source windows at every integer lag from
  the minimum or zero (whichever is smaller) through the maximum. Squared
  normalized correlation ≥0.999 counts as a copy regardless of gain or
  polarity. Inspect retained candidates, but don't score them. Check routing
  independently with isolated noise.
- `ramps` fit lag against output time over at least four consecutive supported
  centers with ≤1 frame RMS error. `ratio = 1 − slope`. A reset requires
  compatible moving slopes and polarity on both sides of a discontinuity.
  A single mixed window can bound the transition only with evidence near
  both projected lags. `bounds` bracket the event; `frame` is their midpoint.
  Stationary taps trading level are not a moving reset. These fits describe
  the measured lags, not the mechanism. A missing fit doesn’t invalidate
  supported rows. Use those rows and their candidates for other models;
  keep any assumptions about path identity separate from the measurements.
- In suites, pair `analyze: [trajectory]` with noise, `trajectory` options
  and an assertion selecting the output channel. `trajectory_ratio` needs
  one ramp; `trajectory_jump_frames` needs two ramps and one reset. Fits
  must cover at least 95% of all windows. Match the gate, window and hop
  before comparing. A wider search costs more; increase the hop or shorten
  the capture if preflight rejects the work or report size. The limit of
  16384 windows, 49152 reported candidates and 8 million input frames is
  shared across trajectory cases in a suite. A comparison charges both
  builds against one budget. The search also bounds FFT
  sizes and refinement work, including a full-window search for
  each active input.
