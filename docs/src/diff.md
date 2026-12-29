# Compare saved motion spectra

Keep the full [motion](motion.md) report from each build. You can compare
those reports on a computer without either plugin, even with a dspr build
that has no hosting support. Change the output or frequency band as often as
you like without rendering again.

## Capture once, score offline

[Build the example plugins](gain.md#try-the-example-plugins) and run the two
measurements on the hosting machine. The `zero` fixture passes the input
through. `right-half` halves just the right output.

```sh
out=$(mktemp -d)
bundle=plughost-test-delay.vst3
dspr measure "target/fixtures/zero/$bundle" motion \
  --input right --measure-ms 250 --json > "$out/reference.json"
dspr measure "target/fixtures/right-half/$bundle" motion \
  --input right --measure-ms 250 --json > "$out/candidate.json"
```

Copy the two JSON files to the scoring machine, or continue in the same
shell. A full `report.json` from `measure motion --artifacts` works too.
Don't use `--compact`: it removes the individual spectra.

```sh
dspr diff "$out/reference.json" "$out/candidate.json" \
  --output right --band-from-hz 100 --band-to-hz 16000
```

At 48 kHz with 2,048-frame windows, five complete pulses × bins 5–682
inclusive give **3,390 matched cells**. Expect **6.0206 dB RMS error**
(±0.001 dB), with a **−6.0206 dB** signed difference at the worst cell:
frame 24,256, bin 5 (117.1875 Hz). The sign is candidate minus reference.
Reversing the files reverses the sign, not the RMS error.

- The default band is DC through Nyquist. Without `--output` both outputs
  count here. Try it: the unexcited left route is silent on both sides, so
  the comparison retains the right result but exits **2** (`low_coverage`).
  Every selected output needs at least one match and 95% of its planned
  cells. Exit **0** means enough evidence, not similar sound.
- Add `--json` for the [diff schema](diff-v1.schema.json). `motion_spectrum`
  is the same result as [live comparison](compare.md) with `motion --metric
  spectrum`. Look up the worst `frame` in each file's `motion.outputs[].rows`
  for that channel, then index `gain_db` by `bin`. Pulses are staggered;
  don't multiply a row index by the hop to infer a timestamp. A `null` gain
  is a gap, not the −120 dB floor. Even zero magnitude error **does not
  establish a waveform null** or a return's polarity.

## Verify controls on different effects

By default both files must describe the same plugin format and class, with
matching editable IDs, titles, settings and readbacks. Binary hashes may
differ between builds. For different effects, explicitly set **every editable
control** when measuring and repeat those edits in order with `--map`:

```sh
dspr measure "target/fixtures/gain/$bundle" motion --input left --measure-ms 250 \
  --set 'Gain=25 units' --json > "$out/gain.json"
dspr measure "target/fixtures/level/$bundle" motion --input left --measure-ms 250 \
  --set 'Level=25 units' --set-normalized 'Output Trim=0.5' --json > "$out/level.json"
dspr diff "$out/gain.json" "$out/level.json" --output left \
  --map 'Gain=25 units' 'Level=25 units' --map - 'normalized:Output Trim=0.5'
```

Gain and Level both read **25 units** at different normalized positions.
The candidate-only trim halves the result. Expect another −6.0206 dB
change. `-` pins a control on the other side; `normalized:` identifies a
`--set-normalized` edit. A [map](compare.md#pair-controls-on-different-plugins)
verifies the saved requests and displays, including declared units. It
cannot edit a recording or retroactively pin an untouched default.

Each `control_edits` entry must include the host's `discrete` flag and
`intervals` count. For normalized requests, `diff` checks the saved position
and `quantized` flag against the original grid. For example, `0.29` on five
intervals rounds to `0.2`, but stays `0.29` on a continuous control. Readback
must be within 0.000001 of the resolved position and, for a stepped control,
strictly less than half a step away.

## If verification fails

Use full, successful `measure motion` reports, not comparison sides or
`settings.json`. Signed pulse measurements must use matching gates. `diff`
scores their spectra only; it cannot establish a return match or clear a
failed timing comparison. Retake legacy captures that lack
`sample_sha256`, `frames`, `editable_ids` or `control_edits`. The hash covers
the actual interleaved float32 input including settling, not the latency
flush. Equal input levels alone cannot verify the samples. dspr checks the
hash against the regenerated stimulus, the pulse schedule against the plan,
and each latency against its own `removed_frames`. It does not shift spectra.

Match the input, rate, layout, block size, durations, pulse level and window
length. Shorten the measurement if a file exceeds 64 MiB or the live scoring
budget. A missing row, failed readback or incompatible plan exits **2** with
an error instead of a score. Keep the original files: the result identifies
both sources but doesn't copy their spectral matrices.
