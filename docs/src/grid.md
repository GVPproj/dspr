# Sweep fixed EQ or pitch settings

How much does an EQ change 1 kHz when you move **both** gain and frequency?
`dspr grid` runs a fresh [seeded-noise measurement](noise.md) at every
combination. The controls stay fixed during each render. This isn't an
automation ramp or a [swept sine](sweep.md). To compare **two builds**,
[step a mapped control](#compare-a-mapped-control) with `compare` instead.

[Build the example plugins](gain.md#try-the-example-plugins) and run from
the repository root. The stereo test EQ has linear Gain and a one-pole
filter. Use `jq` to read just the left channel at bin 100:

```sh
eq=target/fixtures/eq/plughost-test-delay.vst3
dspr inspect "$eq"
out=$(mktemp -d)
grid() {
  dspr grid "$eq" --axis normalized:Gain=1,0.5 \
    --axis 'Frequency=1000 Hz,5000 Hz' --seed 42 \
    --window hann --overlap-frames 2400 \
    --band-from-hz 990 --band-to-hz 1010 --json "$@"
}
grid --jobs 2 > "$out/grid.json"
jq '.points as $points | .rows[] | select(.[1] == "left" and .[2] == 100) |
    . as $row | [$points[$row[0]-1].requests[].request, $row[6], $row[7]]' \
    "$out/grid.json"
```

At 48 kHz, the default 4,800-frame FFT gives 10 Hz between bins. The
analysis band keeps bins 99–101; it doesn't narrow the noise sent through
the filter. Nine overlapping windows cover frames `[24000, 48000)`. On
both channels, expect these approximate readings at **1 kHz**:

| Point | Gain (normalized) | Frequency control | H1 gain | Coherence |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 1 | 1000 Hz | −3.00 dB | >0.999 |
| 2 | 1 | 5000 Hz | −0.17 dB | >0.999 |
| 3 | 0.5 | 1000 Hz | −9.02 dB | >0.999 |
| 4 | 0.5 | 5000 Hz | −6.19 dB | >0.999 |

Raising the filter frequency reduces the cut. Halving the gain subtracts
about 6.02 dB at either frequency. Check point 3 independently:

```sh
dspr measure "$eq" noise --set-normalized Gain=0.5 --set 'Frequency=1000 Hz' \
  --seed 42 --window hann --overlap-frames 2400 \
  --band-from-hz 990 --band-to-hz 1010 --json |
  jq '.spectrum.outputs[].response[] | select(.bin == 100)'
```

## Choose controls and read rows

- Repeat `--axis 'CONTROL=VALUE,VALUE'` in edit order, programs first.
  Use exact display text including units, or prefix a selector with
  `normalized:` for positions in `[0,1]`. A single value pins a control.
  Each edit must fit in 4,096 bytes. Commas separate values, so use
  normalized positions for labels with commas. dspr first prepares an
  unedited instance, then verifies the same editable defaults before each
  point and checks that controls stay fixed at block boundaries.
  Each edit uses the controls available after earlier edits. If a program
  leaves a control read-only, only that combination fails.
  Check `observation.parameters` for resolved, quantized and effective edits.
  Read bare numbers in `display` with the corresponding `setting.units`
  (`null` if the plugin declares no unit). For each successful point,
  match every request to a `setting` by `mode` and `request`; the schema
  can't check this join. Different requests can land at the same position.
- The last axis changes fastest. `--jobs` limits concurrent points to 1–4
  (default 1). Progress goes to stderr in completion order. The grid allows
  1–16 controls, 256 combinations, 28,800,000 input frames including settling
  and 1,000,000 rows before failures. Narrow the analysis band to reduce rows.
- Check `version: 1` and any top-level `error`. The shared `experiment` records
  build, class, tool, host, editable defaults, actual stimulus hash, analysis
  plan and windows. Each point has its own requests, `exit_code` and, when
  available, `observation`. Rejected settings, invalid audio and helper failures
  stay in `points` with `error` but have **no rows**. Other points still run.
  The highest [exit code](automation.md#exit-codes) wins.
- `columns` names the fields in each row. Join `point_index` to `points[].index`
  (one-based). Within a point, rows follow layout order then ascending bin.
  `real` and `imaginary` are complex H1 components, `gain_db` is magnitude
  in dB, and `coherence` is magnitude-squared coherence. Check `unavailable`
  before using a bin. [Gaps](noise.md#when-a-bin-is-missing) are observations,
  not 0 dB. Export the table without losing the JSON evidence:

```sh
jq -r '(.columns, .rows[]) | @csv' "$out/grid.json" > "$out/response.csv"
```

## Find pitch plateaus

Use `--scalar` instead of the noise response. Each point uses one
[modulation carrier](modulation.md#how-much-did-the-pitch-shift) for all
selected readings. Omit noise and FFT flags. Try this level-only control
first, then substitute a detune control and look for consecutive effective
positions with the same stable pitch:

```sh
dspr grid target/fixtures/delay37/plughost-test-delay.vst3 \
  --axis normalized:Gain=1,0.5,0 --scalar pitch-hz,pitch-cents,gain-db \
  --frequency-hz 1000 --level-dbfs-peak -18 --measure-ms 1000
```

At positions 1 and 0.5 expect 0 Hz and 0 cents on both channels. Total
RMS gain changes from 0 to about −6.02 dB. It's not fundamental gain and
includes energy outside the tracked carrier. At 0 the output is silent:
no pitch reading and no finite dB gain. A completed grid isn't a passing
assertion. Never treat a missing reading as a plateau.

With `--json`, rows follow point, channel and `experiment.scalars` order:
`[point_index, channel, metric, value, unavailable, effective_normalized]`.
The last field lists verified positions in **axis order**. Match these to
`points[point_index-1].observation.parameters` by request and mode. See the
same observation's `channels[].pitch` for the median, coverage and reason
when `pitch_hz` or `pitch_cents` is null. Both require a stable offset.
`gain_db` can still be available when pitch isn't. For full traces, add
`--checkpoint DIR` and match `point_index` to `point-N.json`, checking
`data.id` against the point's `id`. `data.modulation` includes the original
points and cycle fits. Changing the carrier or metric list changes the
experiment, just like changing the noise seed.

## Interrupt and resume

By default dspr writes no files. For a long run, choose a new or empty
checkpoint directory. Interrupt with Ctrl-C after the first `exit 0` progress
line, or let it finish. Then repeat the same experiment with `--resume`:

```sh
grid --checkpoint "$out/points" > "$out/first.json"
grid --checkpoint "$out/points" --resume --jobs 2 > "$out/resumed.json"
```

Use the **resumed** JSON; an interrupted stdout document may be empty.
The restart loads an unedited instance to check identity and defaults. It
verifies the manifest and saved point checksums before running missing points.
Only completed successes are reused. `--resume` also explicitly retries each
failed point once, announcing it on stderr and replacing its checkpoint. Keep
prior reports if you need the failure history. Without `--resume`, a nonempty
directory is refused.

The point `id` hashes the experiment and ordered requests, not the worker or
point number. Changing jobs is fine. Changing the lists, seed, FFT settings,
plugin path, build, class, defaults or dspr executable requires a new directory.
Keep the directory private: checksums detect damage, not deliberate forgery.
`manifest.json` and `point-N.json` are restart files, including full spectra
under `data.spectrum`. Use the [versioned JSON export](grid-v1.schema.json)
for downstream analysis.

## Compare a mapped control

Does a difference persist at settings you didn't tune against? Use one
`--axis` with [motion spectra](compare.md#compare-a-moving-comb). Here the
example plugins display the same values at different normalized positions.
Pin the candidate's Output Trim at half gain and reserve the last two
positions as held out:

```sh
ref=target/fixtures/gain/plughost-test-delay.vst3
cand=target/fixtures/level/plughost-test-delay.vst3
out=$(mktemp -d)
dspr compare "$ref" "$cand" motion --metric spectrum \
  --input left --output left --settle-ms 0 --measure-ms 100 \
  --axis normalized:Gain=1,0.5,0.25,0.75,0.125 \
         normalized:Level=1,0.25,0.0625,0.5625,0.015625 \
  --map - 'normalized:Output Trim=0.5' --held-out 4,5 \
  --json > "$out/pairs.json"
jq '.points[] | [.index, .role, .exit_code, .report.error.kind,
    .report.motion_spectrum.outputs[0].errors.rms_db]' "$out/pairs.json"
```

Expect **6.0206 dB RMS** at all five positions. Each left output matches
2,050 cells (two complete pulses × 1,025 bins). Check the second position:
Gain at 0.5 and Level at 0.25 both display **25 units**. Extract the full
[comparison](compare-v1.schema.json) with `jq '.points[1].report' "$out/pairs.json"`.
It should match a fresh comparison with the same motion flags and
`--map normalized:Gain=0.5 normalized:Level=0.25 --map - 'normalized:Output Trim=0.5'`
in place of the axis, pin and held-out flags.

- Give one list for identical requests on both sides or two equal-length
  lists paired **by position**, not a Cartesian product. Each list uses
  distinct display values or `normalized:` positions. The axis supplies one
  [map row](compare.md#pair-controls-on-different-plugins). Cover the other
  editable controls with `--map`, not `--set`. Rows before `motion` are
  applied before the axis; all rows after `motion` are applied after it.
- `--held-out` lists one-based **indices**, not control values. It labels
  positions without changing their order, scores or pass criteria. All other
  positions are `calibration`. Compare the groups separately; dspr doesn't
  choose a winner.
- In `comparison: motion_spectrum_grid`, `axis_row` is the one-based row in
  each `report.control_map`. Join its IDs to the corresponding side's
  `parameters` for the effective settings. The point `id` includes the plan,
  map and available build and stimulus fingerprints, not the index or role.
  Check every `exit_code` and `report.error`. For example, set the second
  value in **both** lists to 0: silence leaves no score, point 2 exits 2,
  and points 3–5 still run. The highest exit code wins.
- Each position runs a fresh pair. Each side must keep the same plugin and
  editable control IDs and titles as its first successful render. A changed
  build fails that position without replacing the baseline. Values and
  readbacks are checked independently at each position. Since every editable
  control is mapped, no extra render is needed to check defaults.
- Limit the grid to 256 positions,
  28,800,000 input frames per build including settling and 6,000,000 gains
  across both builds. All outputs and bins count, even with `--output` or a
  narrower band. Shorten `--measure-ms` or split the list. For `--artifacts`,
  rerun an individual comparison without the grid flags.
