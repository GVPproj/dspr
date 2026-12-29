---
name: dspr-compare
description: Compare trusted VST3 or Audio Unit builds or different effects with explicitly mapped controls on matched inputs. Check a sample null, compare stereo echoes, moving spectra, frequency response or distortion curves, or interpret captured dspr compare JSON.
---

# Compare two builds

For saved reports, don't load a plugin. Label readings **captured**, not reproduced.
For two full `measure motion` JSON files, use `dspr diff ref.json cand.json --json`
with the same spectrum band and output as a live comparison. Supply the agreed
`--map` for different effects. Request fresh evidence for compact, legacy or
incompatible reports; equal levels cannot verify the stimulus.
Two separate `measure` summaries can show level changes but can’t establish a
sample null. Ask for `compare` JSON if the residual matters.

## Fix the experiment

- Confirm which build is reference and which is candidate. Never substitute
  installed copies. Use the supplied executable or `dspr` on `PATH`. Check
  `dspr --version`, `dspr compare --help` and the chosen probe’s help.
  If unavailable or `no_host`, ask for a hosting build or a saved report.
- Only inspect and render trusted bundles. The helper isn’t a sandbox.
  Run `dspr inspect "$ref" --json` and `dspr inspect "$cand" --json`.
  For a trusted slow start, agree on a bounded `--startup-timeout-ms`.
  Record stage and elapsed time; don't automate dialogs or extend the render.
  Check classes, common layout and editable controls. Ask about ambiguity.
  Select classes independently with `--reference-class-id` and
  `--candidate-class-id`, not `--class-id`.
- For strict regression checks apply one shared set of edits, programs first.
  Use `--set 'CONTROL=TEXT'` with exact titles or `id:ID` and units, or
  `--set-normalized` for known positions. Don’t change one side to force a match.
- For different effects, confirm the intended pairs and any side-only
  settings with the user. Replace shared edits with ordered `--map` rows,
  e.g. `--map 'Gain=25 units' 'Level=25 units' --map - 'normalized:Output Trim=1'`.
  Reference comes first. A dash pins the opposite control. Cover all editable
  controls once. Never infer a map from similar names or equal positions.
- Predict the result by channel. Use a steady tone with headroom for gain.
  For routing or timing, prefer a supplied asymmetric WAV with known events;
  a centered tone can hide swaps and whole-cycle delays. Don’t convert,
  normalize, trim or align it. Confirm the rate, layout and intended window.

Use the matching command for each requested probe. Add class IDs, settings
and edits before running. Keep exit status, JSON stdout and stderr separate.

```sh
rc=0
dspr compare "$ref" "$cand" tone --frequency-hz 1000 --level-dbfs-peak -18 --json || rc=$?
echo "exit $rc" >&2
```

```sh
rc=0
dspr compare "$ref" "$cand" wav "$input" --json || rc=$?
echo "exit $rc" >&2
```

For discrete changes on `wav`, agree exact input block starts, including
pre-roll. Repeat `--at FRAME EDIT` for shared controls or
`--map-at FRAME REFERENCE CANDIDATE` for existing `--map` pairs. Use display
text or the `normalized:` prefix. Verify initial settings, then each side's
`schedule` by ID, requested and dispatched frames, readback and first mismatch.
Look for the actual transition in residual windows; the control can act
before or after an internal delay or be smoothed.

For a late splice add `--window-frames 4800 --residual-threshold-dbfs -60`
to tone or WAV. Report the first crossing and worst window by **input frame**,
including the actual support of partial windows. Check per-channel RMS and
DC, mid/side levels and the unchanged global null. A silent mid leaves S/M unavailable;
silent side with a non-silent mid gives zero. Equal RMS does not imply equal samples.

For fixed stereo echoes, agree the absolute detection threshold, capture
duration and onset tolerance in frames. Example:

```sh
dspr compare "$ref" "$cand" delay --measure-ms 1600 --threshold 0.00001 --lag-tolerance-frames 3 --json
```

Read `points[].delay.paths[].events` per input → output, not by ordinal
or merged feedback order. Report matched vs both counts, signed peaks,
polarity, lag and dB deltas. Keep ambiguous, missing, extra and unresolved
packets visible. A partial comparison exits 2, not a match. For isolated
ringing, add e.g. `--gate left:right:4790:4900` only after checking the
impulse-relative bounds. Report `delay.gates` energy and supported bands
separately; never use a gate to clear a rejection or infer feedback.
For `weak_band`, check `delay.details.gates[].support` under both
`points[].reference` and `points[].candidate`. Quote each side's minimum
magnitude and Hz against its own linear floor and source. Keep missing
deltas null; null support means no measurable packet.

For signed pitch deviations use `compare "$ref" "$cand" modulation`.
For pulses use `motion --input left` and repeat with right. The peak-only
comparison is not continuous tracking. A competitor below the reporting
floor can still cause `competing_peaks`. To score signed pulse returns instead,
use one shared `--min-lag-frames`, `--max-lag-frames` and `--exclude-prompt-frames`
plan. Choose bounds in input frames from the timing question and prompt extent
on both sides. Check pre-pulse support, declared latency, packet polarity and
rejections. A spectrum never resolves an ambiguous lag.

For a moving comb, compare local magnitudes **instead** of peaks:

```sh
dspr compare "$ref" "$cand" motion --metric spectrum --input left --output left --measure-ms 10000 --window-frames 2048 --band-from-hz 100 --band-to-hz 16000 --json
```

Omit `--output` to score all routes, including silent ones. Without `--input`,
label the excitation shared. Verify `motion_spectrum.version` (1), inclusive
bin range and `outputs[].matched` vs `planned`, matched/full windows, floor
hits and side exclusions. Report RMS over matched cells (not window averages),
absolute median/p95 and worst signed delta, both gains, frame, bin and Hz.
Join to each side’s `motion.outputs[].rows` by exact pulse frame and channel,
then index `gain_db` from DC. No path match is required. Below 95% on any
selected route, retain diagnostics only. Lower error proves neither a null
nor a perceptual preference.

For one fixed control axis, add e.g. `--axis 'normalized:Gain=1,0.5,0.25' --held-out 3`.
Use two parallel lists for differing controls and map every remaining control.
Check every `points[].report` and `exit_code` in order. Separate calibration
and held-out results; never omit failed points or choose a winner.

For broadband audio use:

```sh
dspr compare "$ref" "$cand" trajectory --wav "$input" --input left --output right --window-frames 2048 --hop-frames 256 --max-lag-frames 2880 --residual --json
```

Use `--seed 42` instead of `--wav` for isolated noise. Set a negative `--min-lag-frames`
for leads after each build's own latency removal. In signed trajectories
(`lag_version: 2`), −17 to +52 means +69 frames. Never realign or bridge
a prompt collision. Check for truncated windows at both ends. Read `traces` at
identical timestamps, never pair track IDs. Include matched/eligible/total,
missing reasons, signed differences and median/p95/worst absolute errors.
Below 95% eligible coverage don't claim agreement. Inspect both captures
for ambiguous crossings and reset bounds. A single carrier cannot give lag.
Even a perfect sample null can have no matched lags when the input repeats
or one WAV channel is a delayed copy of the other.

For curves choose **one** matching estimator. Set drive, frequency grid
or FFT band explicitly. For example:

```sh
dspr compare "$ref" "$cand" response --frequencies-hz 100,1000,10000 --json
dspr compare "$ref" "$cand" noise --seed 42 --band-from-hz 100 --band-to-hz 10000 --window hann --overlap-frames 2400 --measure-ms 10000 --json
dspr compare "$ref" "$cand" distortion --levels-dbfs-peak=-24,-12,-6 --band-to-hz 20000 --json
```

Ask before using `--artifacts` with a new or empty directory. Settings and
audio count reference then candidate per pair (1, 2; 3, 4; …). Delay captures, curves,
residual windows, motion spectra and time traces also produce SVGs. Only non-finite audio triggers failure WAVs,
which can include the entire input. Never play invalid audio.

## Verify before interpreting

1. Expect one JSON report with `version: 1` (`compare-v1.schema.json`).
   Check top-level `error` and `artifacts.error`, then each side’s `error`
   and `first_non_finite`. Early errors may have no sides or only a side
   error. A processing failure can preserve pre-render settings without
   readings. Readings alongside an error are diagnostic only. Tone and WAV
   need top-level `channels`. For a `comparison` series check every `points[]`
   entry’s `error` and repeat the checks below for each pair. Verify stable
   build and controls per side across the grid.
2. Read `reference` and `candidate` directly. Match each `plugin.bundle`,
   format, class ID, plugin version and `binary_sha256` to the intended
   build. A shared class ID doesn’t identify a rebuild. Record both
   `latency_frames` values; they can differ.
3. Without `control_map`, match the two `editable_ids` sets. Find each ID in
   both `parameters` arrays and match titles, `effective_normalized` and
   equivalent displays. With a map, join each row’s reference and candidate
   IDs to their own parameters. Check full coverage on each side and verify
   every pin (opposite endpoint null). Paired positions can differ; verify
   equivalent displays including units. An unresolved ID is not a pin.
   Ignore read-only meters outside the sets. If the IDs are missing
   from a saved report, ask for matching inspection metadata
   rather than guessing. Verify each side’s requested controls,
   `setting.request`, `setting.resolved_normalized`, `setting.quantized`
   and `display` against readback. Check `first_mismatch` even if the final
   position looks right.
4. Match `probe`, rate, layout, block size, `settling`, `measurement`,
   per-channel input levels, `frames` and `sample_sha256`. These last two
   cover the complete stimulus including settling and the whole WAV, not
   latency flush. For WAV, check `source.sample_sha256` and `source.frames`
   too; `source.file_sha256` identifies file bytes. Stop on a mismatch.

## Explain the result

- Give commands, status, dspr version, both identities, effective settings,
  stimulus, fingerprints and input-time window. Each side starts fresh.
  dspr removes declared latency once. It compares only the measurement
  window without gain matching or further alignment.
- For `response` or `noise`, report `points[].response[].gain_db` by
  channel and frequency. Check `summary` band, weighting and included/total
  before quoting RMS and worst absolute error. Never mix stepped fits
  and noise H1. For noise join by channel and bin to each side’s spectrum
  for coherence and exclusions. Report wrapped phase differences in rad
  and delay differences in seconds only where both sides support them.
- For `distortion`, verify both FFT plans, band, orders and input drives.
  Report fundamental gain and harmonic peak/relative changes in dB,
  distinguishing dBFS peak from dBc. THD and THD+N changes are percentage
  points. In all curves `delta` is candidate minus reference. Give reasons
  for unavailable readings; never replace nulls with zero or score gaps.
- For a sample comparison, quote each side’s output RMS in dBFS and gain in dB. Top-level
  `channels[].deltas` are **candidate minus reference** readings. Select by
  `metric` and `unit`, not index. Report `rms_dbfs` and `gain_db` changes in
  dB. A `null` dB delta is unavailable, not zero. Linear peak, RMS and DC
  deltas must be numbers.
- `residual` measures candidate minus reference **samples**. Give peak, RMS
  and signed DC. An exact null has `silent: true`, zero linear peak and RMS,
  and `null` dBFS. Equal RMS with a nonzero residual can reflect delay or
  polarity. Check timing separately with an impulse; don’t shift the result.
- Exit 0 means completed, not passed. Don’t invent a threshold or generalize
  beyond this signal and window. For randomized effects, repeat unchanged
  and compare each build against itself to gauge run-to-run variation.
