---
name: dspr-analyze
description: Inspect a trusted VST3 or Audio Unit build with dspr, verify controls, explain levels, check filter response, compare distortion and diagnose compressor timing. Also works with captured dspr JSON.
---

# Analyze an effect

Work in the user’s plugin project. For a saved report, skip execution and label
results **captured**, not reproduced.

## Pick the right build

Use the supplied executable or `dspr` on `PATH`. Check `dspr --version`,
`dspr --help`, `dspr inspect --help` and `dspr measure tone --help` for the
installed interface. Live runs require hosting on Apple Silicon macOS 15+.
If dspr is missing or returns `no_host`, ask for a hosting build or a report.

- Get the exact trusted `.vst3` or `.component` path. Inspection executes
  plugin code, not in a sandbox. `dspr scan "$dir" --json` lists candidates
  without loading them. Never substitute an installed copy.
- Run `dspr inspect "$plugin" --json`. Match `bundle`, `format`, `effects`,
  `unsupported_classes` and `layout_probes`. Ask if the build or class is
  ambiguous. AU controls reflect the prepared stereo or fallback mono probe.

## Measure one thing

Start with this command. Add the requested settings **before** running it:

```sh
dspr measure "$plugin" tone --class-id "$class_id" --json
```

Use a steady tone with headroom (e.g. 1 kHz at −18 dBFS peak). For EQ, probe
its band. Allow settling time. Change one variable per comparison.

For frequency content, check `dspr measure "$plugin" spectrum --help`.
On one tone render compare input and output `peak_dbfs` for a bin-centered
sine, `density_dbfs_per_hz` for power density, or `band_rms_dbfs` across
a band. Report FFT length, window, bin spacing, band and `fft.frames`.
A quiet output bin alone doesn't establish filter gain. Use `response`
for a separate stepped-sine measurement.

With `noise`, record the color, source band, seed, RMS, actual peak and
`stimulus.sample_sha256`. Verify identical input including settling before
comparing builds. A noise level request is RMS, not a peak limit. For gain,
use `spectrum.outputs[].response` by exact `bin` and `frequency_hz`. Report
coherence and check `unavailable` and `spectrum.estimator` before quoting
`gain_db`. Don't infer gain from a quiet bin or assume linearity.

For a linear filter, check `dspr measure "$plugin" sweep --help`. Keep
law, endpoints, fades, level, rate, tail and inverse regularization fixed.
Check `sweep.valid_bands_hz` and each output’s `unavailable` before reading
the signed `impulse` by lag from `sweep.origin_frame`. A band-limited pulse
can ring even through unity. Don't interpret a truncated trace or assume a
nonlinear plugin has a single impulse response. If all channels lack a
reconstruction, inspect `unavailable_sweep` (exit 2). For a truncated tail,
extend the silent tail and total window by the same duration.

For sweep or noise, use the same channel’s `response` in `sweep.outputs`
or `spectrum.outputs`. Match frequency and check both `unavailable` and
`timing_unavailable`. Quote unwrapped `phase_rad` only within one reliable
region. Multiply `group_delay_seconds` by 1000 for ms. Compare with
declared latency but don't subtract it again. Check grid spacing and
repeat on a finer grid for steep slopes. For noise, `uncertain_delay`
means the three bins didn't all meet `spectrum.estimator.min_delay_coherence`.
Keep the phase, not the delay; try more averages and a Hann window.
Stepped gain has no phase.

For timing, check `dspr measure "$plugin" impulse --help`. Record the
amplitude, threshold, stimulus frame and capture window. Compare each
`impulse.outputs[].arrival` with its signed peak. Delays are relative to
the impulse, **after** declared latency removal. Never shift again or
treat a missing arrival as zero delay. For tails, report the hold frames,
`post_peak`, `decay_db` (last active sample relative to peak) and `tail.status`.
If truncated, give only `lower_bound_frames` and suggest a longer
`--measure-ms` with the same settings. In a suite, check
`residual_delay_frames` and `tail_duration_frames` separately. Only a
complete tail has a duration; an unavailable check is not a pass.

For DC rejection use `step`, not silence. Record both signed levels, pre-roll,
transition frame, band and hold. Separate steady DC from the output change.
Settling starts at the final entry into the band, not the end of the hold.
A constant input has no rejection ratio.

Use editable controls from this class. Prefer unique choices in a complete
list. Quote `--set 'CONTROL=TEXT'` with units and an exact title or `id:ID`.
Set programs first. Use `--set-normalized` only for known positions.

If asked to save evidence, add `--artifacts` with a new or empty directory.
Resolve links there. Report `artifacts.error` separately. Never play invalid audio.

## Verify before explaining

1. Keep exit status, versioned JSON stdout and stderr separate. On failure,
   report `error.kind`, `error.message` or non-finite audio. Rejected edits
   can still include channels. Don’t present them as verified or treat null as zero.
2. Match `plugin` to the inspected bundle, format and class. In measurement
   `parameters`, compare each `setting.request` and `setting.resolved_normalized`
   with `effective_normalized`. Check `setting.quantized`, `display` in the
   requested units and `first_mismatch` even when the final value looks right.
   Parser support isn’t readback. Show discrepancies and ask rather than guess.
3. Give the command, dspr version, build identity, plugin version, `binary_sha256`,
   requested and effective settings, tone frequency and peak, sample rate,
   layout and measured frame range. For each channel report input peak and
   input/output RMS in dBFS, then `gain_db` in dB. Compare RMS to RMS.
4. Explain what changed at this frequency and level. Label possible causes
   as hypotheses and suggest one controlled comparison.

## Diagnose compressor timing

Check `dspr measure "$plugin" envelope --help`. Keep the carrier, peak levels,
durations, repetitions, rate, block size and controls fixed. Use nonzero
plateaus for timing; burst gaps have no gain reference. Save a fresh plot
only when requested. For a trusted timing suite, compare the static checks
first. In the timing case match each assertion to
`observation.envelope.outputs[]` by channel and then to `transitions[]` by
1-based repetition and `attack` (true for attack, false for release).

Compare `detector`, segment frames, stable plateau windows and gain change
before attributing a longer interval to the rebuild. Quote the two crossings
in ms from the step, duration, overshoot, resolution, limit and signed error.
If unavailable, give the reason. An unstable plateau calls for a separate
longer observation, not a new tolerance. For `below_resolution`, check
whether at least two windows fall between the crossings. Repeat the unchanged experiment
on both builds; label a different window or detector as a different experiment.

## Trace a distortion failure

Check `dspr measure "$plugin" distortion --help`. For a trusted suite, keep
the same carrier, ordered drives, controls, band, order cap and window.
Match `results[].points[]` by exact `level_dbfs_peak`; quote each failed
assertion’s channel, metric, order if present, actual, limit and signed error.
Check `observation.distortion_plan` and the same channel in
`observation.distortion[]`. Match harmonics by order, not array index.
Report peak dBFS separately from dBc relative to that output’s fundamental.
A harmonic must stand 4× above both neighboring bins in amplitude. Unresolved
lines still contribute to THD+N. Foldback checks cover orders through H32,
not every possible product. Change the carrier or sample rate for a collision;
lowering the reporting cap doesn't prevent aliasing.

Example: at −6.0206 dBFS peak the noisy cubic fixture’s left THD is 5.28%
(pass), but THD+N is 5.71% (limit 5.42%). That establishes excess residual
relative to the carrier, not its cause. Check the fundamental, H3 and
higher lines before suggesting added noise, modulation or drift. A null
ratio isn't zero; never relax a limit to make an unavailable check pass.

## Investigate a spectral line

Check `dspr measure "$plugin" imd --help` or `foldback --help`. Use a
coherent window (e.g. 100 ms at 96 kHz for the two-tone presets). Match
`line_source.components`, the measured combined peak and `fft.frames`.
For IMD, the requested peak sets tone A. Name the preset and output
reference, check `reference_status`, and quote each selected product's
status, dBFS peak and dBc. The aggregate excludes other bins, not other
causes in the same bin. Check `imd.collision_guard_max_order` and
`imd.fourth_order_overlaps_hz`. Repeat at a rate that separates suspected
folds before attributing a product. Don't claim standards compliance or
turn a missing ratio into zero.

For foldback the requested peak sets the whole waveform. Check
`foldback.outputs[].lines` against the matched input. Report one reading
per bin with its source order and all candidate orders. A possible alias
isn't proof: repeat at a second rate with the same source components,
controls, duration and order cap. Note changed stimulus peaks or cutoff.
Don't call unclassified power noise without independent evidence.

## Check a noise suite

Use the supplied trusted suite; don't change limits or substitute builds.
Check `dspr test --help`. Set `suite` and `plugin` to the approved paths:

```sh
out=$(mktemp -d)
rc=0
dspr test "$suite" --plugin "$plugin" --artifacts "$out/run" --json > "$out/report.json" || rc=$?
echo "$rc"
jq '.results[] | .test_id as $id | .assertions[] | select(.status != "pass") |
    {test_id: $id, status, channel, metric, frequency_hz, bin, actual, expected, signed_error}' "$out/report.json"
```

For v1 single-render cases, check top-level errors and each `observation`
as above. Report `plugin.binary_sha256`, class, effective settings, seed,
`stimulus.sample_sha256`, `fft` and `spectrum.estimator`. Match a selected
bin in the same channel's `spectrum.outputs[].response` by **bin number**,
not array offset. Quote coherence with gain and the unrounded limit.
An unavailable reading isn't a pass. Exit 1 can also mean invalid audio;
2 means invalid or unavailable, 3 execution failure. For an independent
check run `dspr measure "$plugin" response --frequencies-hz 100,10000 --json`
with the same class, rate and controls. Compare `points[].fundamental`,
not broadband RMS gain. State any differences in signal level and spectrum.
