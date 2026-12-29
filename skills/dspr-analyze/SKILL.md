---
name: dspr-analyze
description: Inspect a trusted VST3 or Audio Unit build with dspr, verify controls, explain levels, check filter response, delay taps and stereo feedback, compare distortion, track modulation and diagnose compressor timing. Also works with captured dspr JSON.
---

# Analyze an effect

For saved JSON, skip execution and label results **captured**, not reproduced.
For live work, use the supplied executable or `dspr` on `PATH`. Check
`dspr --version`, `dspr --help` and the chosen command’s `--help` for the
installed interface. If missing or `no_host`, ask for a hosting build or a report.

## Establish the experiment

- Use the exact trusted `.vst3` or `.component` path. Never substitute an
  installed copy. `dspr scan "$dir" --json` lists candidates without loading
  them. Inspection and rendering run plugin code; the helper isn’t a sandbox.
- Run `dspr inspect "$plugin" --json`. Check the bundle, format, effects,
  unsupported classes, layouts and editable controls. Ask about ambiguous
  builds, classes or settings. AU controls reflect the prepared layout.
- Set programs first. Prefer unique choices in complete lists. Use
  `--set 'CONTROL=TEXT'` with units and an exact title or `id:ID`.
  Reserve `--set-normalized` for known positions.
- To investigate rounding with permission to edit, use `dspr probe "$plugin"`
  with 1–32 independent `--set` or `--set-normalized` requests. Compare
  `resolved_display`, `initial`, `first_mismatch` and `final_readback`.
  Frame 0 precedes audio. A repeated display needn’t mean equal normalized
  positions. Add `--suggest-retry` for a rounded position; a missing
  `retry.verified_sample` means no normalized probe verified it.
  Check each sample’s `channels` and `first_non_finite`. Verify the
  intended setting with `measure` before relying on it.

For gain, start with a steady tone in the relevant band, with headroom and
settling time. Add requested settings **before** running:

```sh
dspr measure "$plugin" tone --class-id "$class_id" --json
```

## Verify before explaining

1. Keep exit status, versioned JSON stdout and stderr separate. Check `error`,
   non-finite audio and each reading’s availability. Never treat null as zero
   or present channels from rejected edits as verified.
2. Match `plugin` to the inspected build. Compare `setting.request` and
   `setting.resolved_normalized` with `effective_normalized`, `display`,
   `setting.quantized` and `first_mismatch`. Final readback can hide drift.
3. Give the command, dspr and plugin versions, bundle, class, `binary_sha256`,
   actual settings, stimulus, rate, layout and frames. For tone gain, report
   input peak, input/output RMS in dBFS and `gain_db` per channel.
4. Separate observations from hypotheses. Change one variable per comparison.
   If asked to save evidence, use `--artifacts` with a new or empty directory.
   Resolve links there, report `artifacts.error` and never play invalid audio.

## Choose evidence

- **Two builds, one tone or WAV:** use `dspr-compare` for a sample null
  and signed level changes. Equal RMS alone doesn’t imply equal samples.
- **Supplied WAV:** use `dspr measure "$plugin" wav "$input" --json` for
  levels. Verify `source.sample_sha256`, rate, layout, `source.frames` and
  measurement window; `source.file_sha256` identifies the file bytes.
  Check each input channel separately. Never convert a mismatched file.
  Ask before using `--artifacts`: failed renders can save the entire input.
  Only when asked to save processed audio, use
  `dspr render "$plugin" "$input" --output "$new_file" --json`. Check exit 0,
  frame count and output hashes. On failure check both `error` and
  `first_non_finite`. No extra tail; float peaks can exceed unity.
  For discrete steps on `render`, agree the initial settings, block size and
  absolute input frames first. Repeat `--at FRAME 'normalized:CONTROL=VALUE'`
  or use display text without the prefix. Require an automatable target and
  exact block starts inside the WAV. Read `parameters` as initial positions;
  check `schedule` dispatch, readback and mismatches. Verify transitions in
  the compensated samples, not by assuming the host changed the sound instantly.
- **Spectrum:** match FFT length, window, spacing, band and `fft.frames`.
  Distinguish sine peak, power density and integrated band RMS. A quiet
  output bin alone doesn’t establish gain.
- **Noise:** match color, source band, seed, RMS, measured peak and
  `stimulus.sample_sha256` including settling. Read `spectrum.outputs[].response`
  by channel and **bin number**, not array position. Quote gain with coherence
  and check `spectrum.estimator`. Cross-check with stepped `response` using
  `points[].fundamental`, not broadband RMS gain. Note level differences.
- **Fixed control grid:** use `dspr grid "$plugin" --seed 42 --json` with
  verified axes like `--axis normalized:Gain=1,0.5` and
  `--axis 'Frequency=1000 Hz,5000 Hz'`. Check `experiment`, each point’s
  `exit_code` and effective parameters. Interpret numeric displays with
  `setting.units`; earlier edits can change a control’s unit or availability.
  Join `rows` by `columns` and one-based `point_index` to `points[].index`.
  Failed points have no rows. Only use `--checkpoint DIR` with permission;
  `--resume` verifies saved successes and retries failures.
- **Sweep:** match law, endpoints, level, fades, tail and regularization.
  Check `valid_bands_hz` and `unavailable` before reading signed lags from
  `origin_frame`. Even unity can ring. For truncation extend the tail and
  total window equally. One impulse response assumes linearity.
- **Phase and delay:** for sweep or noise, match frequency and check both
  `unavailable` and `timing_unavailable`. Compare phase within one reliable
  region. Convert `group_delay_seconds` to ms. Never subtract latency twice.
  For steep slopes try a finer grid; for `uncertain_delay` retain phase only
  and try more averages with a Hann window.
- **Impulse:** compare arrival with signed peak at fixed amplitude, threshold,
  offset, capture and hold. Check residual delay and tail separately. For a
  truncated tail quote only `lower_bound_frames` and suggest a longer capture.
  For echoes, set the threshold above noise and allow at least three returns.
  Read `impulse.outputs[].echoes.events`, not `tail.post_peak`. Lags already
  exclude declared latency. Separate prompt gain from signed `fit.repeat_gain`.
  Report observations, fit errors and `capture_limited`; a quiet hold can
  fall between echoes. With multiple events and a limited capture, do not
  infer a tail upper bound from a completed hold. Extend the capture.
  If `fit` is null, keep the events and give `unavailable`. Ambiguity confined
  to the prompt does not invalidate a fit of isolated returns.
  A regular decay is consistent with feedback, not proof of routing.
- **Stereo delay:** use `dspr measure "$plugin" delay --measure-ms 1600 --json`
  with the approved settings. Check both `captures[]` by `probe.input`, the
  silent opposite input, and each `delay.outputs` path. Follow `delay.returns`
  across outputs in onset order. Don't double the interval or subtract
  latency again. Check gates and band limits. Compare adjacent low/high
  changes, not dry to first echo. Unequal fixed output EQ can make changes
  alternate; the fit weights both directions equally. Report `fit.alternating`
  and dB/repeat as evidence, not proof. Treat rejected captures as diagnostic
  only. If either output is invalid, adjacency is unknown. Keep the measured
  returns and report any missing changes, bands or fit.
  For an isolated ringing cluster, `--gate left:right:4790:4900` requests
  a half-open interval in frames from the impulse. Choose bounds from
  `cluster.gate` minus `stimulus_frame`. Check `delay.details.gates` for
  energy, supported bands and reasons, not a new repeat or fit. For
  `weak_band`, report the affected `support.low` or `support.high` minimum
  (`magnitude`, `frequency_hz`) against the linear `support.floor` and
  `floor_source`. Extra subthreshold samples can raise the floor. Don't
  silently resize gates or change the primary threshold; previews only
  rerun detection. Use `dspr-compare` to pair individual returns across effects.
- **Step:** for DC rejection compare signed changes, not just steady levels.
  Keep pre-roll, band and hold fixed. Settling starts at final band entry.
- **Envelope:** compare static gains first. Match detector, windows, levels,
  segments and plateau stability. Match transitions by channel, 1-based
  repetition and `attack` boolean. Report crossings, interval, overshoot and
  resolution. Silent gaps have no gain reference. A longer observation or
  different detector is a separate experiment, not a reason to relax limits.
- **Steady detune:** use `modulation --pitch --json`. Check
  `modulation.outputs[].pitch` for signed Hz and
  cents, MAD, valid fraction and longest run. A median without `stable`
  isn't a stable offset. No cycle doesn't mean no shift. For fixed settings,
  `grid --axis normalized:Detune=1,0.95,0.8 --scalar pitch-hz,pitch-cents`
  requires a verified control; compare effective positions and missing reasons.
- **Continuous stepped tones:** `measure "$plugin" steps --frequencies-hz 500,1000,500 --discard-frames 480`
  keeps history. Match discard and measurement ranges, and distinguish total
  RMS gain from fundamental gain.
- **Tremolo, autopan and vibrato:** run
  `dspr measure "$plugin" modulation --measure-ms 8000 --json` with the
  approved settings. Allow more than three cycles at up to 20 Hz. Treat
  drift of any editable control as a rejection. Inspect
  `modulation.outputs[].points` in input time. Keep amplitude through phase
  gaps; don’t join runs or infer delay. Large pitch excursions can move the
  carrier out of band; don’t interpret the resulting dips as tremolo. Compare
  amplitude, frequency and phase fits by rate, depth **and unit**, cycles
  observed and periodicity.
  `modulation.stereo` is right minus left modulation phase, not carrier phase.
  Never substitute zero for a missing fit or infer a waveform from a short trace.
- **Chorus, phaser or flanger:** use
  `dspr measure "$plugin" motion --window-frames 2048 --measure-ms 8000 --json`
  with approved controls. Inspect `motion.outputs[].rows` by pulse frame.
  Multiply lag frames by `lag_step_ms`; latency is already removed. Distinguish
  prompt and moving paths. Local gain bins are spaced by `bin_hz`, not a
  static response. Preserve gaps, nulls and track changes. Never count tracks
  as voices. Check a second window length for aliasing or overlapping tails.
  Compare `delays` (excursion from center) and `sweeps` (full range)
  only for supported cycles. Cycle checks need a unique, complete return
  or notch fit. Pulse offsets vary; use actual timestamps, not nominal hops.
  Use `motion --input left` then `--input right` in fresh renders. Check
  signed prompts, gates, overlap and clusters before interpreting routing.
  Prompt and return-fraction checks need all rows usable, not a cycle.
  An unresolved return is not an absence. For signed pulse returns, choose
  `--min-lag-frames` and `--max-lag-frames` from the time range of interest
  at the capture rate. Check each pulse’s quiet guard and declared latency
  before requesting leads. Set `--exclude-prompt-frames` from the observed
  prompt extent, not to force separation. Keep merged packets unresolved. For paired moving spectra, use
  `dspr-compare`; keep full motion JSON with matching plans for offline `diff`.
  With `delay --preview-thresholds 0.001,0.00001`, report sensitivity
  separately; don't silently pick the threshold that shows more taps.
- **Between pulses:** `dspr measure "$plugin" trajectory --seed 42 --input left --output right --json`
  excites only left. Replace the seed with `--wav "$input"` to keep both
  channels. Choose the lag range independently of the pulse gate. A negative
  `--min-lag-frames` needs declared lookahead and real input after the window;
  `--max-lag-frames` needs that much input history.
  In `trajectory.lag_version: 2`, negative leads after declared latency
  removal, not a claim of noncausality. Check both edges, the prompt and
  competing peaks. Never bridge a zero crossing or count nulls as zero.
  Compact signed `trajectory.readings` gives the first and last supported
  centers, not evidence that the path continued between them.
  A repeated input can match the prompt; stereo channels can already
  contain a delayed copy. Don't use candidates from `periodic` or
  `indistinguishable` rows as detections. Check routing with isolated noise.
  Report measured rows separately from fitted slopes, ratios and bounded
  resets. Coexistence doesn't prove crossfading. For summaries only, add
  `--compact` to modulation, motion or trajectory with `--json`.
- **Distortion:** match `distortion_plan`, exact drive, channel and order.
  Distinguish dBFS peak from dBc relative to the output fundamental. Unresolved
  lines still contribute to THD+N; excess residual alone doesn’t prove noise.
- **IMD and foldback:** compare `line_source.components`, combined peak and
  FFT frames. IMD sets tone A; foldback sets the whole waveform. Check IMD
  reference and product statuses, collision guard and fourth-order overlaps.
  Don’t claim standards compliance. Report one reading per bin with source
  and candidate orders. Repeat at another rate before attributing an alias;
  note changes in peak or cutoff. Unclassified power isn’t necessarily noise.

## Check a regression

Use only the trusted suite and approved build. Don’t change the limits.

```sh
rc=0
dspr test "$suite" --plugin "$plugin" --json || rc=$?
echo "exit $rc" >&2
```

Check top-level errors and every `observation`, including curve `points` and
stereo delay `captures` (`expect_delay` selects the excited input).
For each failed or unavailable assertion report `test_id`, channel, metric,
selector, actual, unrounded limit, signed error and any missing evidence.
`not_run` isn’t a pass. Verify the same settings and stimulus before comparing
builds; repeat the unchanged experiment if a result is unexpected.
