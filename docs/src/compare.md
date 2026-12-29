# Compare two builds

Did a rebuild change the samples, or just the latency the plugin reports?
[Build the example plugins](gain.md#try-the-example-plugins) with
`scripts/build-fixtures.sh`. From the repository root, compare the same
reference with three versions of the delay:

```sh
bundle=plughost-test-delay.vst3
ref=target/fixtures/zero/$bundle
dspr compare "$ref" "target/fixtures/delay37/$bundle" tone
dspr compare "$ref" "target/fixtures/right-half/$bundle" tone
dspr compare "$ref" "target/fixtures/hidden37/$bundle" tone
```

Each side gets a fresh helper and the same 1 kHz sine at −18 dBFS peak.
At 48 kHz stereo, the first 24,000 frames let the effect settle. dspr
removes each side’s declared latency **once**, then subtracts reference
from candidate over frames `[24000, 48000)`. It doesn’t match levels,
estimate delay or shift the outputs to find a better match.

Add `--json` to see [both observations](automation.md#read-a-comparison).
Before interpreting the difference, check each `plugin.bundle`, `class_id`
and `binary_sha256` against the intended build. Both `sample_sha256` values
must match and both `frames` counts should be 48,000, including settling.

## Predict the difference

The reference passes both channels unchanged: **0 dB gain** and
**−21.01 dBFS RMS**. Compare these predictions with your readings
(±0.01 dB; silence means exactly zero):

| Candidate | Channel | Output RMS (dBFS) | Gain change (dB) | Residual RMS (dBFS) |
| --- | --- | ---: | ---: | ---: |
| `delay37` | both | −21.01 | 0 | silent |
| `right-half` | left | −21.01 | 0 | silent |
| `right-half` | right | −27.03 | −6.02 | −27.03 |
| `hidden37` | both | −21.01 | 0 | −18.61 |

- `delay37` declares all 37 frames. After compensation the outputs cancel
  sample for sample. That’s an **exact null**.
- `right-half` multiplies just the right channel by 0.5. The difference is
  **−0.5 times** the reference on that channel, not a change to the Gain knob.
- `hidden37` declares zero. A cycle lasts 48 frames, so a 37-frame delay
  changes phase but barely changes RMS over whole cycles. The **RMS of the
  difference** is large even though the **difference in RMS levels** is near
  zero. [Send an impulse](impulse.md) to check the delay; a single tone
  can’t tell you how many whole cycles elapsed.

All three comparisons exit **0**. There’s no threshold. A null applies only
to this input, window and setup. Randomized effects can differ even between
fresh instances of the same build. Repeat each build against itself before
attributing a residual to a code change.

## Find the first changed window

Does the candidate stay close throughout, or diverge late? Start with the
`invert-late` example. It reverses both channels at frame 96,000 without
changing their RMS. Use 100 ms windows at 48 kHz:

```sh
bundle=plughost-test-delay.vst3
ref=target/fixtures/zero/$bundle
out=$(mktemp -d)
dspr compare "$ref" "target/fixtures/invert-late/$bundle" tone \
  --settle-ms 0 --measure-ms 2500 --window-frames 4800 \
  --residual-threshold-dbfs -40 --artifacts "$out/late"
```

On both channels the first **20** windows cancel exactly; the first residual
above −40 dBFS RMS starts at **96,000**. The final five windows have twice
the reference RMS (about 0.178 linear). See `case-1-compare-time.svg` in the
artifact directory. The right panels plot RMS **after subtraction**, not
the difference in output levels. No files are written without `--artifacts`.

- Add `--window-frames N` to `tone` or `wav FILE` for the same analysis.
  In `--json`, `channels` still gives the global null. `windows.rows` gives
  the reference, candidate and residual peak, RMS and signed DC, by channel.
  Window starts are absolute input frames, including settling. The end is
  exclusive. `--hop-frames` defaults to N; choose 1 through N. Every start
  inside the measurement counts, including `partial` ends without padding.
  Increase the hop if you exceed 8,192 rows or the 28,800,000 frame work
  budget per channel (row count × the smaller of N and measurement length).
- `windows.channels[].first_above_frame` is the **window start**, not an
  exact sample of divergence. The test is strictly above the selected RMS
  threshold (default −60 dBFS); `null` means none crossed. `worst_frame`
  is the earliest maximum RMS, including partial windows. Neither is a
  pass/fail limit. An exact null has `silent: true`, linear zero and null dBFS.
- `stereo` reports M = (L+R)/2 and S = (L−R)/2 on both builds and their
  residual. `side_mid_ratio` is linear RMS(S)/RMS(M): zero for pure mid,
  unavailable (`silent_mid`) for pure side or silence. Mono has no stereo
  readings (`windows.stereo_unavailable: "mono"`).

## Which stereo echoes changed?

Use `delay` for individual returns, rather than a whole-buffer null or the
dominant peak in each motion window. Try a delay whose loop grew by one frame:

```sh
bundle=plughost-test-delay.vst3
ref=target/fixtures/echo/$bundle
cand=target/fixtures/echo-shifted/$bundle
dspr compare "$ref" "$cand" delay --measure-ms 800 --lag-tolerance-frames 3 \
  --gate left:left:35990:36020 --json | jq '.points[] | {error, delay}'
```

At 48 kHz, each input returns on the same side at 12,000, 24,000 and
36,000 frames in the reference. The candidate lags by **+1, +2, +3 frames**.
The third peak is still +0.09 linear (−14.8945 dB relative to the +0.5
impulse). The optional [gate](delay.md#measure-a-ringing-packet) covers
both third returns on left → left: energy ≈0.0081 on each, zero band deltas.
No samples were shifted.

If a gate has a null high or low delta, check the corresponding
`reference_unavailable` and `candidate_unavailable` in `points[].delay.gates`.
For `weak_band`, compare the [minimum and floor](delay.md#why-did-a-wider-gate-lose-a-band)
in `points[].reference.delay.details.gates[].support` and the corresponding
`candidate` gate. Identical bounds in frames need not give identical floors.
The other band and energy can still have valid deltas.

- A fresh pair of instances receives each excitation, left then right.
  The usual strict controls or [explicit map](#pair-controls-on-different-plugins)
  apply. Each side keeps its prompts and merged feedback timeline separate
  from the comparisons. With `--artifacts`, the four delay SVGs use those
  same captures.
- Within **one input → output path**, two onsets must be each other's unique
  nearest neighbors within the inclusive tolerance (use 0 for exact).
  Choose a tolerance smaller than the distance between distinct echoes.
  No neighbor means `unmatched`; ties and competing choices are `ambiguous`.
  No second pass fills gaps. A pair containing a rejected packet is
  `unresolved`. All three statuses leave the delta null.
- Compare `peak` (signed sample), `peak_gain_db` (magnitude), polarity and
  available low/high gains. Deltas are candidate minus reference. Changing
  the candidate to `echo-inverted` reverses the second return's polarity
  without changing its magnitude.
- Try tolerance **2** with the original candidate. The third returns now
  appear separately; the first two pairs survive. Exit **2** means incomplete
  evidence, not a failed similarity test. Completion requires at least one
  matched return per excitation, every detected packet matched, no unresolved
  paths and all requested gate readings. Mutually absent paths are fine;
  two prompt-only effects do not count as a match. A feedback fit isn't required.

## Compare a moving comb

If the direct sound and return merge, you can still compare the
[local spectrum](motion.md) of each pulse. First check a deterministic
flanger against itself:

```sh
b=plughost-test-delay.vst3
ref=target/fixtures/flanger/$b
out=$(mktemp -d)
dspr compare "$ref" "$ref" motion --metric spectrum \
  --input left --output left --sample-rate-hz 48000 --block-frames 512 \
  --settle-ms 500 --measure-ms 10000 --window-frames 2048 \
  --level-dbfs-peak -12 --band-from-hz 100 --band-to-hz 16000 \
  --artifacts "$out/results"
```

Expect **158,652 / 158,652** matched cells and **0 dB** RMS error. The
234 complete windows each contribute bins 5–682 inclusive (23.4375 Hz
apart). All differences tie, so the worst is at the first pulse,
input frame **24,256**, bin **5** (117.1875 Hz). Compare a known change:

```sh
b=plughost-test-delay.vst3
dspr compare "target/fixtures/zero/$b" "target/fixtures/right-half/$b" motion \
  --metric spectrum --input right --output right --measure-ms 10000 \
  --band-from-hz 100 --band-to-hz 16000 --json
```

The candidate halves the right channel: **−6.0206 dB** signed delta and
**6.0206 dB** RMS error. Omit `--output right` to score both. Now the silent
left output has zero matches and null errors: exit **2**. Both sides always
retain **all** outputs. Without `--input`, the channels receive identical
pulses; a shared-input reading is not an isolated path.

- The band selects bin centers, including the endpoints (default DC through
  Nyquist). It doesn't filter the stimulus or narrow the saved spectra.
  Shorten the measurement if both builds together exceed 8,192 output
  windows or 2,000,000 stored gains.
- In [compare JSON](automation.md#read-a-comparison), read
  `motion_spectrum.outputs` instead of `traces`. Each matched cell weighs
  equally: square the candidate-minus-reference gain differences in dB,
  take their mean and then its square root. Don't average window RMS values.
  Median, nearest-rank p95 and worst are **absolute** errors. See
  `errors.worst` for the signed delta and both original gains.
- A valid spectrum needs two `ok` rows and two finite gains, **not** a
  resolved echo. Counts at the −120 dB floor are separate from exclusions.
  Missing rows or bins, silence, weak input and overlap stay in the planned
  count. Each selected output needs at least one match and **95%** coverage.
  Below that, `low_coverage` retains the evidence but exits 2.
- Open `case-1-compare-motion-left.svg` for the first run. Blue means less
  gain, orange more; gray marks missing cells. The circle locates the worst.
  Reduced tiles retain both signed extremes and mark partial gaps. Only the
  plot is reduced, never the score.

Use the same plan to [compare saved measurements](diff.md) or
[step a mapped control](grid.md). Report calibration and held-out results
separately. Less magnitude error doesn't prove a waveform null, the sign
of a delay or a perceptual improvement.

## Compare pitch and delay in input time

Use the same strict controls or [explicit map](#pair-controls-on-different-plugins)
as for a null. Each command renders once per build. Try these from the repo root:

```sh
bundle=plughost-test-delay.vst3
ref=target/fixtures/zero/$bundle
late=target/fixtures/hidden37/$bundle
dspr compare "$ref" "target/fixtures/delay37/$bundle" modulation --frequency-hz 1000
dspr compare "$ref" "$late" motion --window-frames 4096 --measure-ms 1000
dspr compare "$late" "$late" trajectory --seed 73 --input right --output right \
  --max-lag-frames 96 --window-frames 1024 --hop-frames 256 --residual
```

1. Declared latency cancels. Expect zero differences in signed pitch
   deviation (Hz), peak amplitude and phase (shortest signed angle in radians).
   No cycle fit is necessary. Only supported phases contribute; the centered
   derivative also needs neighbors. A carrier cannot give absolute delay.
2. The **pulse peak only** moves +37 frames. `motion_peak_lag_frames`
   compares the strongest absolute reported peak (including prompt) at each
   identical pulse frame. Another path at least 1/√2 as strong makes the row
   unavailable, even if that competitor is below the 2% reporting floor.
   For example, peaks of 2.1% and 1.9% yield `competing_peaks`, not a match.
   This does **not** establish a continuous voice, even if every
   row matches. Inspect each side’s paths for polarity, prompt or changing
   competitors. Use `--input left` or `--input right` for isolated excitation.
3. Expect a supported lag near 37 frames on each build and an exact self-null.
   Replace `--seed 73` with `--wav phrase.wav` for a broadband stereo recording.
   `--residual` adds the same level and stereo windows without a second render.
   The trajectory uses complete windows timestamped at their centers; residuals
   use starts and retain partial ends. A prompt alone or an ambiguous crossing
   is **not** a supported delayed reading.

To compare a [lead and a delay](trajectory.md#look-on-both-sides-of-zero):

```sh
b=plughost-test-delay.vst3
dspr compare "target/fixtures/lead17/$b" "target/fixtures/trail52/$b" trajectory \
  --min-lag-frames -64 --max-lag-frames 96 --settle-ms 50 --measure-ms 100
```

Expect **+69 frames** at all 15 centers. The reference is 75 − 92 = −17;
the candidate is 89 − 37 = +52. Each build loses only its own declared
latency. The comparison doesn't shift either signal to improve agreement.

To ask the same timing question at isolated pulses instead, use a signed
gate and exclude the prompt explicitly:

```sh
b=plughost-test-delay.vst3
dspr compare "target/fixtures/lead17/$b" "target/fixtures/trail52/$b" motion \
  --min-lag-frames -32 --max-lag-frames 96 --exclude-prompt-frames 4 --measure-ms 100
```

Expect −17 and +52 at **two pulses** per output. Check the [packet
evidence](motion.md): a lead requires real pre-pulse samples and declared
lookahead. Clipped, merged or competing returns can leave gaps even when
the spectra match. Run spectral and signed comparisons separately.

Add `--json` for [compare v1](compare-v1.schema.json). `traces` joins each
input, output `channel` and exact `frame`, never track IDs. Each `reading`
keeps both values, signed candidate-minus-reference `delta` and missing
reasons. `total` counts the union of timestamps. `eligible` excludes only
common derivative endpoints or shared truncated windows at either edge; missing timestamps,
weak evidence and ambiguity still count against coverage. `matched` counts
paired readings. `errors` describes their absolute differences: median,
nearest-rank p95 and earliest worst frame. No matches means null errors.
If **any** trace has no matches or less than 95% eligible coverage, dspr
keeps partial evidence but exits **2** (`low_coverage`). Don’t score these
runs as successes. `--artifacts DIR` plots the same readings and gaps.

Exit **0** means the comparison was measurable, not that the plugins agree.
`dspr test` YAML checks one plugin at a time. It cannot assert a limit on a
paired trace error or a residual window.

## Try a custom signal

A centered tone can’t expose a channel swap. Make a four-frame stereo
[WAV](measure.md#measure-a-local-wav) with +0.5 on the first left sample
and −0.25 on the last right sample. Predict the signed difference: halving
−0.25 leaves **+0.125** after subtraction. Over four frames that’s a right
peak of **0.125**, RMS **0.0625** and signed DC **+0.03125**. Left cancels.

```sh
out=$(mktemp -d)
python3 - "$out/pulses.wav" <<'PY'
import struct, sys, wave
with wave.open(sys.argv[1], "wb") as w:
    w.setparams((2, 2, 48000, 0, "NONE", ""))
    w.writeframes(struct.pack("<8h", 16384, 0, 0, 0, 0, 0, 0, -8192))
PY
dspr compare target/fixtures/zero/plughost-test-delay.vst3 \
  target/fixtures/right-half/plughost-test-delay.vst3 wav "$out/pulses.wav" \
  --block-frames 3 --json > "$out/pulses.json"
jq -e '
  .version == 1 and .error == null and
  all(.reference, .candidate;
    .frames == 4 and .measurement == {start: 0, end: 4} and
    .sample_sha256 == "728f888c823ea97b1922f9c8b9425ab139565afcbbc804745d3fa770b5691075") and
  [.channels[].channel] == ["left", "right"] and .channels[0].residual.silent and
  (.channels[1].residual | .peak == 0.125 and .rms == 0.0625 and .dc_offset == 0.03125)
' "$out/pulses.json"
```

Expect `true`. Now add `--measure-ms 0.0625` to the comparison. Both
helpers still receive all four frames, but `[0, 3)` excludes the right pulse.
Both residuals are silent and right gain is unavailable. The sample hashes
stay the same; the measurement window changes.

## Pair controls on different plugins

Try the `gain` and `level` example plugins. Without a map, dspr rejects
this pair (exit 2): control #0 is Gain on the reference but Output Trim on
the candidate. The candidate’s Level control is #1.

```sh
ref=target/fixtures/gain/plughost-test-delay.vst3
cand=target/fixtures/level/plughost-test-delay.vst3
dspr compare "$ref" "$cand" tone \
  --map 'Gain=25 units' 'Level=25 units' \
  --map - 'normalized:Output Trim=1'
```

Expect an **exact null** on both channels. Each plugin converts the text
on its own instance. Gain reads back at **0.5**, Level at **0.25**. Both
display **25 units** and multiply the input by 0.5. The `-` means no
corresponding control on that side: the second row explicitly pins the
candidate’s trim at unity. Its 37 frames of latency are removed once.

To predict a difference, halve the trim. Use the [four-frame WAV](#try-a-custom-signal)
above in the same shell:

```sh
dspr compare "$ref" "$cand" wav "$out/pulses.wav" --block-frames 3 \
  --map 'normalized:id:0=0.5' 'normalized:id:1=0.25' \
  --map - 'normalized:Output Trim=0.5' --json > "$out/mapped.json"
jq -e '
  .version == 1 and .error == null and
  .control_map[0].reference.id == 0 and .control_map[0].candidate.id == 1 and
  .control_map[1].reference == null and .control_map[1].candidate.id == 0 and
  .reference.sample_sha256 == .candidate.sample_sha256 and
  [.channels[].residual.rms] == [0.0625, 0.03125]
' "$out/mapped.json"
```

Expect `true`. The reference now outputs 0.5 times the input and the
candidate 0.25 times. Subtracting leaves **−0.25 times the input**.
The left pulse becomes −0.125, the right +0.0625. Over four frames each
RMS is half the pulse magnitude.

- Repeat `--map REFERENCE CANDIDATE` in edit order.
  Use exact titles, `title:NAME` or `id:ID`. Cover **every editable control
  exactly once**, even if its default looks right. Pin a side-only control
  with `-` on the other side. Don’t combine a map with shared edits.
- Set programs and modes before the controls they affect. dspr resolves
  each edit against the current controls. If a later edit changes a mapped
  control’s units or makes it read-only, the comparison stops with an error.
- Use `CONTROL=TEXT` for a verified display request, or prefix either
  request with `normalized:` for a known position in [0, 1]. Even then,
  paired controls need equivalent display readings. Bare numbers use the
  plugin’s declared units: `1e3` in Hz matches `1 kHz`, not `1e3` in dB.
  Missing displays cannot establish equivalence. A normalized pin needs
  no display.
- Try `normalized:id:1=0.5` instead. Level now reads **50 units**, not
  25. Expect exit 2 and an error naming row 1, not a residual. Matching
  displays alone cannot prove two controls serve the same purpose.
  [Inspect](measure.md#change-one-control) both effects before pairing them.

## Compare a control transition

Use the four-frame stereo WAV and the two mapped fixtures above:

```sh
dspr compare "$ref" "$cand" wav "$out/pulses.wav" --block-frames 2 \
  --map 'Gain=25 units' 'Level=25 units' --map - 'normalized:Output Trim=1' \
  --map-at 2 'Gain=100 units' 'normalized:id:1=1' --window-frames 2 --json \
  > "$out/transition.json"
jq '.windows.rows[] | {frames, peaks: [.channels[].residual.peak]}' "$out/transition.json"
```

Both controls step to unity at frame 2. The reference halves the first
left pulse. The candidate applies Level **after** its 37-frame delay,
when the control is already at unity. Expect residual peaks **[0.25, 0]**
in [0, 2) and **[0, 0]** in [2, 4). This is a difference in processing,
not a reason to realign the recordings.

For strict controls use the same [`--at FRAME EDIT` steps](render.md#step-a-control-during-playback)
as `render`. With `--map`, use `--map-at FRAME REFERENCE CANDIDATE` instead.
Each step must address an existing pair with equivalent displays; pins
remain fixed. Both helpers validate the complete plan before either processes
audio. Steps count from WAV frame zero, even outside the selected measurement
window. Each side keeps one instance throughout.

## Compare frequency responses

Use `response` for a [stepped sine](curves.md) and `noise` for
[H1](noise.md). Both compare **gain at the same frequency**, not output
RMS or subtracted samples. Try a unity reference against a low-pass filter:

```sh
out=$(mktemp -d)
ref=target/fixtures/gain/plughost-test-delay.vst3
cand=target/fixtures/lowpass/plughost-test-delay.vst3
dspr compare "$ref" "$cand" response --frequencies-hz 100,1000,2200,10000 \
  --artifacts "$out/tones" --json > "$out/tones.json"
jq '.summary' "$out/tones.json"
open "$out/tones/case-1-compare-response.svg"
```

Each frequency gets two fresh instances. At 48 kHz the example filter
computes `y[n] = 0.25 x[n] + 0.75 y[n−1]`. Expect **−12.74 dB** at
10 kHz, the largest absolute change. Both channels have **6.55 dB** RMS
error (±0.01 dB). That’s the square root of the mean of the four squared
dB differences, **not** the gain of a broadband signal. Each requested
point counts once, even on a log grid or if repeated.

For a denser comparison, share one seeded input across the pair. Look at
five 10 Hz bins around 1 kHz. Source limits and the scored FFT band are
separate; both default to 20–20,000 Hz here.

```sh
dspr compare "$ref" "$cand" noise --seed 42 --measure-ms 2000 \
  --window hann --overlap-frames 2400 --band-from-hz 980 --band-to-hz 1020 \
  --artifacts "$out/noise" --json > "$out/noise.json"
jq '.points[0].response[] | select(.bin == 100)' "$out/noise.json"
```

Expect about **−0.81 dB** (±0.01 dB) and **−0.36 rad** at 1 kHz.
Check both sides’ coherence before interpreting the slope. Phase differences
wrap to the shortest angle. Delay differences subtract two supported
[group delays](sweep.md#read-phase-and-group-delay) in seconds, so the
first and last bins have no delay difference. Neither calculation removes
any delay beyond the latency each build declared.

Each FFT bin counts once, so changing the grid changes the weighting.
Don’t mix H1 and stepped results. Both plots show paired readings and
signed differences without interpolation. Red ticks above the plots mark
unavailable differences even where neighboring dots overlap. Missing gains
exit 2: check `included` against `total` for each channel. The summary
uses only paired gains and has no score if none qualify. Try
`--band-from-hz 0`: bins below 20 Hz have no source excitation.

## Compare distortion across drive levels

Does more distortion come with more gain? Compare `x + x³` with `x + 2x³`
on coherent 1 kHz tones, in order, with one 24,000-frame rectangular FFT
after 24,000 frames of settling:

```sh
out=$(mktemp -d)
dspr compare target/fixtures/cubic/plughost-test-delay.vst3 \
  target/fixtures/cubic-strong/plughost-test-delay.vst3 distortion \
  --levels-dbfs-peak=-12.0412,-6.0206 --max-order 3 --band-to-hz 20000 \
  --artifacts "$out/drives" --json > "$out/drives.json"
jq '.points[1].distortion[0]' "$out/drives.json"
open "$out/drives/case-1-compare-distortion.svg"
```

At the second drive (peak 0.5), the third harmonic doubles: **+6.02 dB**
in absolute peak level. But the fundamental gains **1.27 dB**, so H3
relative to that fundamental rises only **4.75 dB**. THD goes from
**5.26% to 9.09%**, a change of **+3.83 percentage points**. Expect
THD+N to agree here within 0.01 percentage points. H2 is unresolved:
its level and difference are unavailable, not measured zeros. See the
[distortion rules](distortion.md) for floors, foldback and band limits.

These comparisons use the same strict controls or explicit map as a null
test. A missing fundamental exits 2; unresolved harmonics alone do not.
Check every point for errors before drawing conclusions about a curve.

## Compare your own builds

[Inspect](measure.md#change-one-control) both trusted bundles first. For
multiple effects select each class with `--reference-class-id` and
`--candidate-class-id`. Use the corresponding probe flags and
measurement settings from `dspr measure`, noting the narrower default
analysis band for noise comparisons. In strict mode (no `--map`), each
`--set` or `--set-normalized` applies to **both** sides. The requested
controls and all editable parameter IDs, titles, effective normalized
values and display readings must match, even for untouched knobs. Equivalent
numbers such as `1 kHz` and `1000 Hz` match. Missing displays must be missing
on both sides. In JSON, use each
side’s `editable_ids` to exclude read-only meters. A change in position
or display value outside a requested step invalidates the comparison even if
the original reading returns by the end.

For example, add `--set 'Gain=25 units'`
to the `delay37` comparison. Both builds now attenuate by 6.02 dB, so the
outputs still cancel.

To enforce limits on a build, [write a test](test.md).
