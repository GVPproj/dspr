# Where did that spectral line come from?

Use `imd` to look for interaction between two tones. Use `foldback` to
compare a line with the input and see where a higher harmonic would land
at this sample rate. Neither diagnostic proves what generated a line.

[Build the example plugins](gain.md#try-the-example-plugins) and run from
the repository root. The `cubic` fixture computes `y = x + x³` on each
channel. Leave Gain at unity. Both commands use **one rectangular FFT**
per channel on the full latency-compensated measurement. Use an even
length up to 65,536 frames and exact bin centers. At 96 kHz, 100 ms gives
9,600 frames and 10 Hz spacing.

## Check two-tone products

```sh
out=$(mktemp -d)
plugin=target/fixtures/cubic/plughost-test-delay.vst3
for preset in smpte ccif; do
  dspr measure "$plugin" imd --preset "$preset" --level-dbfs-peak -12.0412 \
    --sample-rate-hz 96000 --measure-ms 100 --artifacts "$out/$preset" \
    --json > "$out/$preset.json"
  jq '{tones: .line_source.components, combined: .channels[0].input.peak_dbfs,
       reference: .imd.reference, overlaps: .imd.fourth_order_overlaps_hz,
       left: .imd.outputs[0]}' "$out/$preset.json"
done
```

These are diagnostic presets, **not standards tests**. `--level-dbfs-peak`
sets the lower tone A, not the combined peak. B follows the amplitude ratio.
The combined **sample peak** must not exceed 1. Before loading the plugin,
dspr checks a full period at the requested rate and starting sine phases
(`--phase-a-deg`, `--phase-b-deg`). Changing either phase or the rate can
change headroom. Read the measured peak in `channels[].input`.

| Preset | A and B (Hz) | A:B | Selected products (Hz) | Output reference |
| --- | --- | --- | --- | --- |
| SMPTE-style | 60 and 7000 | 4:1 | B±A: 6940, 7060; B±2A: 6880, 7120 | B |
| CCIF-style | 19000 and 20000 | 1:1 | B−A: 1000; 2A−B: 18000; 2B−A: 21000 | Root sum of squares of A and B |

Read `case-1-spectrum.svg` under each preset directory. Each product has
an absolute peak in dBFS and a level in dBc: `20 log10(product / reference)`.
For `aggregate_percent`, take the square root of the sum of **squared
linear peaks** of resolved selected products, divide by the same channel's
reference and multiply by 100. This excludes all other bins, including DC.
It cannot separate contributions at the same frequency. It is not THD+N.

For SMPTE, the peaks here are A ≈ 0.25 and B ≈ 0.0625. Expanding the cube
gives `3A²B/4` at each B±2A: **−50.664 dBFS peak**, or **−27.383 dBc**
relative to the changed output B. The aggregate is **6.045%**. For CCIF,
look for **−38.622 dBFS peak** at 18 and 21 kHz and **4.110%** overall
(±0.01 dB or percentage point). Neither difference product clears the floor:
a quadratic term `kx²`, not present here, would contribute `|kAB|` there.

- A resolved line reaches −120 dBFS peak and has at least 4× the amplitude
  of both adjacent bins. A `below_floor` product remains in the report with
  null levels but contributes nothing to the aggregate. If none resolve,
  a clean render can succeed with a `null` aggregate, not a measured zero.
- A weak reference, insufficient contrast above the floor or a collision
  makes the aggregate unavailable (exit 2). Inspect `reference_status` and
  each product's `status`. The collision check includes folded harmonics
  and mixing products through `imd.collision_guard_max_order` (3). All
  selected lines must be strictly below Nyquist.

**Check for higher-order overlap.** `imd.fourth_order_overlaps_hz` lists
tones and selected products that fourth-order terms could reach. These
warnings do not suppress readings or prove a fourth-order term is present.
For CCIF at 96 kHz, 2A+2B (78 kHz) folds to 18 kHz, the same bin as 2A−B.
Both reference tones also have possible overlaps. Repeat with
`--sample-rate-hz 192000 --measure-ms 100` to separate those frequencies.
Orders above four are not checked.

## Repeat a suspected alias at another rate

```sh
out=$(mktemp -d)
plugin=target/fixtures/cubic/plughost-test-delay.vst3
for rate in 48000 96000; do
  dspr measure "$plugin" foldback --waveform sine --frequency-hz 10000 \
    --level-dbfs-peak -6.0206 --max-order 3 --measure-ms 100 \
    --sample-rate-hz "$rate" --artifacts "$out/$rate" --json > "$out/$rate.json"
  jq '.foldback.outputs[] | {channel, h3: (.lines[] | select(.orders == [3]))}' "$out/$rate.json"
done
```

A 10 kHz sine with peak 0.5 produces a third harmonic at 30 kHz with peak
`0.5³/4`, **−30.103 dBFS** (±0.01 dB). At 48 kHz that frequency exceeds
Nyquist and folds to **18 kHz** (`possible_alias`). At 96 kHz it lands at
**30 kHz** (`harmonic`). Check both channels and confirm that neither
line was measurable in the input. This movement supports the foldback
hypothesis. An unrelated 18 kHz tone could occupy the first bin, and a
plugin may change behavior at another rate.

## Check what was already in the source

```sh
dspr measure target/fixtures/plughost-test-delay.vst3 foldback \
  --waveform square --frequency-hz 6000 --cutoff-hz 18000 --max-order 8 \
  --sample-rate-hz 48000 --measure-ms 100 --json |
  jq '{source: .line_source.components, left: .foldback.outputs[0]}'
```

The input already contains 6 and 18 kHz. H5 folds onto H3 at 18 kHz,
and H7 onto the fundamental. Each `collision` has **one** measured level
and lists the candidate `orders`. Even unity has these frequency matches.
Check `source_order`, `input_dbfs_peak` and `dbfs_peak` before inferring
that the effect added anything.

- Synthesis uses sine components through `--cutoff-hz` inclusive (default:
  all strictly below Nyquist). For harmonic number *n*, square uses `1/n`
  on odd orders, triangle `1/n²` on odd orders with alternating 0° and 180°
  phases, and falling sawtooth `1/n` on all orders. Other phases are 0°.
  Here `--level-dbfs-peak` sets the **combined sample peak**. Check the
  scaled linear peaks and phases in `line_source.components`.
- `--max-order` controls predictions, not synthesis. Reduce each multiple
  modulo the sample rate and reflect values above Nyquist. The plot marks
  locations without measurable output above the grid. `null` means no
  reading at the −120 dBFS floor; `spectrum` retains the raw bin estimates.
- `unclassified_rms_dbfs` sums power in all remaining bins, including weak
  bins, before applying the −120 dBFS RMS floor. It excludes source and
  candidate bins, not just detected peaks. A different order cap changes
  this set. Unclassified energy isn't necessarily noise.
