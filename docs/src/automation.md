# Run dspr in CI

Run your [gain suite](test.md) against the build you just produced. Only run
trusted suites and plugins. Save the process status even under `set -e` so
you can publish evidence before failing the job.

```sh
out=$(mktemp -d)
rc=0
dspr test gain.yaml --plugin ./build/MyPlugin.vst3 --json \
  --artifacts "$out/evidence" > "$out/result.json" || rc=$?
```

Parse stdout as one JSON document. Keep stderr separate for plugin logs.
Treat missing or invalid JSON and unknown `version` values as integration
failures. After processing a valid report, return the saved status with
`exit "$rc"` in your CI script.

## Exit codes

| Code | Meaning | Test case status |
| --- | --- | --- |
| 0 | Query or measurement completed, or all checks passed | `pass` |
| 1 | Assertion failed or audio contained NaN or infinity | `fail`, `invalid_audio` |
| 2 | Invalid request, unsupported setup or unavailable reading | `environment_error`, `unavailable` |
| 3 | Execution failed, including a helper crash or timeout | `execution_error` |

The highest applicable code wins. Check `artifacts.error` separately: a write
failure raises the code to 3 even when every assertion passed.

## Find the failing check

1. Check top-level `error.kind` first. Malformed YAML gives `invalid_suite`
   instead of a case list.
2. Inspect every entry in `results`, including `points` for curves and
   `captures` for [stereo delay](delay.md). Check
   `observation.error` before reading `assertions`. A `not_run` check didn’t
   pass. Never substitute zero for `null`.
3. Report `test_id`, channel, metric, `actual`, `expected` and `signed_error`.
   For stereo delay, match `channel` to `observation.probe.input`, not
   an output. Check `observation.delay.fit` and the selected band before
   using a slope. Include `transition` and `repetition` for compressor timing checks.
   For distortion, use the point’s `level_dbfs_peak` and any harmonic
   `order`. Read each assertion: `worst_error` is null because dB and
   percentage-point errors aren’t comparable. For a scored harmonic check,
   match `channel` and `order` in `observation.distortion` and verify the
   corresponding `dbfs_peak` or `dbc` equals `actual`. The schema checks
   resolved power on the channel, not equality across those arrays.
   Compare `observation.plugin.binary_sha256` and effective parameters across
   runs. A class ID alone can’t distinguish rebuilds.

Use a new or empty artifact directory. Resolve links relative to it. Plot and
WAV numbers start at one in report order, not failure order.

## Read a comparison

For [`dspr compare`](compare.md), exit 0 means the comparison completed,
**not** that the outputs matched. Start with `version: 1` and check `error`.
An early failure can return just those two fields. For a tone, WAV,
modulation, motion or trajectory read the pair at the top level. When
present, `windows` describes input-time residuals without replacing the
global null. For `traces` check matched, eligible and total timestamps.
An exit 2 for low coverage can retain partial readings and `channels`.
Don't score the remaining points as agreement. For `comparison: delay`, `response`, `noise` or
`distortion`, read **each** pair in `points` in request order:

1. `reference` and `candidate` each contain a `measure` observation directly,
   without `version` or `artifacts`, plus `frames`, `sample_sha256` and
   `editable_ids`. A failure before setup completes can leave only `error`
   on that side. If processing or shutdown fails, the side retains the
   pre-render identity and settings, with no audio readings. A rejected
   render can include diagnostic readings alongside `error`. A failed
   tone or WAV comparison has a top-level `error` instead of `channels`.
   For series check every point’s `error`, even if other points succeeded.
2. Verify each `plugin` (including `binary_sha256`), `parameters` and
   `latency_frames`. Without `control_map`, match the `editable_ids` sets,
   then look up each ID in `parameters` to compare titles, requested settings,
   normalized positions and displays. With a [control map](compare.md#pair-controls-on-different-plugins),
   read rows in command order. Join each endpoint’s `id` to **its own side’s**
   `parameters` for the title, `setting.resolved_normalized`, `effective_normalized`
   and `display`. Check `mode`, `request`, `units` and equivalent paired
   displays, not equal positions. A `null` endpoint marks a pin on the other
   side; an object with `id: null` is unresolved, never a successful pin.
   Each side must cover its own `editable_ids` once. Ignore read-only meters.
   Match rate, layout, block size, `settling`, `measurement`, `frames`
   and `sample_sha256`. The hash covers all input frames as
   interleaved little-endian float32, including settling and any WAV frames
   after the window, excluding latency flush. `source.file_sha256` identifies
   the WAV bytes instead.
3. Read each side’s own `channels` for input, output and gain. Top-level
   `channels` on a tone or WAV describe **candidate minus reference**. `residual` measures
   the subtracted samples. Exact silence has `silent: true`, zero linear
   peak and RMS, and `null` dBFS levels. `deltas` subtracts like readings:
   select by `metric` and `unit`. `peak`, `rms` and `dc_offset` are linear;
   their values are always numbers. The `peak_dbfs`, `rms_dbfs` and
   `gain_db` differences are in dB and can be `null` (unavailable, not zero).

For a [scheduled WAV comparison](compare.md#compare-a-control-transition),
`parameters` and `control_map` describe the **initial** settings. Read
`schedule` in order on each side and in each saved settings point. Match
`requested_frame`, `dispatched_frame`, `id` and `setting` to the plan.
Dispatch records the host call, not acceptance. A crash during that block
can leave a dispatch without a readback; a null dispatch means no attempt. Check `readback.processed_frames`,
`effective_normalized`, `display` and any `first_mismatch`. These are host
observations, not sample-accurate response times. On failure only resolved
steps may be available. Fixed-control reports omit `schedule`.

For a [motion spectrum](compare.md#compare-a-moving-comb), check
`motion_spectrum.version` (1), `input`, `band_hz` and inclusive bin indices.
Join `outputs[].windows[].frame` to each side’s `motion.outputs[].rows[].frame`
by channel. Pulse frames are staggered: don't multiply the row index by the
hop. Index the full `gain_db` array by bin (DC is 0). Check `matched` against
`planned`, `matched_windows` and `full_windows`. Each side's `exclusions` counts
cells, so both sides may report a reason for the same gap. With no matches,
`errors` and each window’s `rms_db` are null. For `motion_spectrum_grid`,
check the role and exit status of every point and read each pair under
`points[].report`.

For [stereo delay](compare.md#which-stereo-echoes-changed), expect two
points in left/right input order. Check `lag_tolerance_frames` and
`points[].delay.complete`. Verify each path’s `matched` against both
`reference_count` and `candidate_count`. Inspect `events` for one-sided
packets or null deltas. Read `gates` separately: each energy and band
reading has its own availability and delta. Match the requested lag ranges
against both sides’ `delay.details.gates`; never substitute them for
`delay.returns` or a feedback fit. The schema cannot check the distances,
counts or arithmetic.

For [curve comparisons](compare.md#compare-frequency-responses), each
metric has `reference`, `candidate` and `delta` (candidate minus reference).
A missing side gives a null delta and a reason in `reference_unavailable`
or `candidate_unavailable`. A failed pair can omit the rows entirely.
Exit status is the highest across all points and artifact writes. For
example, a missing fundamental on a finite channel (2) takes precedence
over non-finite audio on another channel (1). Check both sides for
`first_non_finite` regardless of the exit status.

- `points[].response[]` gives `gain_db` by channel and frequency.
  Noise uses one point; join `bin` by channel to each side’s
  `spectrum.outputs[].response[]` for coherence and timing limitations.
  A missing gain difference rules out both `phase_delta_rad` and
  `group_delay_delta_seconds`. Gain alone doesn’t guarantee phase, and
  phase alone doesn’t guarantee delay. `summary[]` reports coverage,
  weighting and gain errors by channel.
  The first maximum in measurement order wins ties.
- `points[].distortion[]` gives `fundamental_gain_db`, `thd_percent`,
  `thdn_percent` and `harmonics[]` by order. Percent deltas are percentage
  points. Both `dbfs_peak` and `dbc` deltas are dB, with different references.
  Check both `distortion_plan` fields and the input `level_dbfs_peak`.

As with `measure`, `--artifacts` saves the report and settings, plus
comparison SVGs for curves, residual windows, time traces and local spectra. Settings and audio use point indices 1 and 2
for the first reference and candidate, 3 and 4 for the next pair, and so on.
A processing crash leaves the prepared point in settings with `rendered: false`. Only non-finite audio triggers failure WAVs,
not a nonzero residual. The input copy can contain the entire source file’s
audio. Keep it private and never play invalid output.

## Version 1 schemas

- [Scan and inspect](catalog-v1.schema.json)
- [Control probes](probe-v1.schema.json)
- [WAV renders](render-v1.schema.json)
- [Fixed-control noise and scalar grids](grid-v1.schema.json) ([row keys and point failures](grid.md#choose-controls-and-read-rows))
- [Tone, WAV, silence, spectrum, noise, sweep, impulse, stereo delay, step, stepped tones, envelope, modulation, motion, trajectory, IMD and foldback](measure-v1.schema.json)
- [Sample, stereo delay, time-trace, motion spectrum, grid, response and distortion comparisons](compare-v1.schema.json)
- [Offline comparisons of saved motion spectra](diff-v1.schema.json) ([workflow](diff.md))
- [Response, transfer and distortion](curve-v1.schema.json)
- [Suite input](suite-v1.schema.json) and [test report](test-v1.schema.json)
- [Resolved settings](settings-v1.schema.json)
- [Host smoke example](host-smoke-v1.schema.json)

Earlier v1 impulse captures lack both `tap_separation_frames` and per-output
`echoes`. The current schemas accept those reports, but they cannot support
repeat checks. Update strict validators before reading new reports. When
checking a fit independently, verify that return frames increase with the
required quiet separation and that their count matches `fit.observations`;
the schema rejects duplicate events but cannot compare frame differences.
For `measure … delay`, check `captures` in left/right order and verify the
same plugin and effective controls on each input. A capture with `error`
has no usable fit. Compare the interleaved `delay.returns` with each path’s
count and the reported alternation. For alternating returns, weight the two
directional means equally when checking `fit` slopes. The schema cannot
check the full sequence or recompute the band differences.
For [explicit gates](delay.md#why-did-a-wider-gate-lose-a-band), compare each
band’s unrounded `magnitude` with `support.floor`. A null `support` means
the packet was unavailable. Older v1 reports omit `support`; they don’t
identify the limiting frequency.

For [modulation](modulation.md), use input-time `frame` centers and preserve
null gaps. Require a cycle fit only for a cycle metric on the matching output.
For `pitch_hz` and `pitch_cents` require `pitch.stable`, not a cycle or
merely a median. Use `--pitch` for this extra evidence in measurement JSON.
A flat amplitude trace isn’t evidence for a frequency or phase cycle.
For a frequency fit, check that the **last** point’s `deviation_hz` is null.
The schema requires a null first value and exactly two nulls, but can’t
locate the second at the end of a variable-length trace. It checks a minimum
point count, not whether the readings span three cycles at the reported rate.

For [motion](motion.md), each row starts from an input-time pulse. Verify
that `hop_frames` matches `window_frames`, each pulse falls in its own
window (the offsets vary), and usable rows have `window_frames / 2 + 1` gain entries.
For a scored cycle the test schema requires a tracked return or notch, as
appropriate, in every row. It can't verify the grid relationships above or
follow track IDs. On the selected output, check `complete`, confirm that
`observations` equals the row count and find the fit's `track` in every row.
Preserve null bins, unresolved tracks and missing cycles. The signed prompt
and return-fraction checks require usable rows, not a cycle. Confirm
`coverage.ok == coverage.total` and, for the fraction, no unresolved routes.

For [trajectory](trajectory.md), a negative `trajectory_plan.min_lag_frames`
opts into **`trajectory.lag_version: 2`** inside the v1 report. Expect
`edge_policy: complete_output_full_lag_range` and signed candidate and
supported lags. Older consumers must opt in to these semantics before
using negative minima. Nonnegative minima keep the original positive-only
contract without `lag_version`. Zero belongs only to `prompt`; a null lag is
not zero. Check the input/output pair, gate
and `fit_fraction` against the number of fitted observations and total rows.
Require 95% coverage, one ramp for ratio or two ramps and one bounded reset
for a jump. A compact measurement omits raw evidence: `compact: true`
marks the cleared point or row array, not a silent signal. For compact signed
trajectories with support, `trajectory.readings` retains the first and last
supported `{frame, lag_frames}` pairs (just one for a single supported center).
These are measurements, not fitted ramp endpoints.

Validate parsed YAML, not its source text. Keep schemas together under their
original filenames so relative `$ref` links work offline. See the
[command reference](commands.md) for flags and defaults.
