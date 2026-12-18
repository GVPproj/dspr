# Check a filter with noise

A quiet output at 10 kHz could mean the filter cut the highs, or that the
input was quiet there too. A [spectrum](measure.md#read-a-spectrum) shows
levels. **Response** compares the actual input and output, and **coherence**
helps judge whether a gain estimate is reliable.

[Prepare the example plugins](gain.md#try-the-example-plugins). From the
repository root, send ten seconds of [seeded pink noise](measure.md#replay-the-same-noise)
through the low-pass filter. This example uses `jq` to narrow the JSON.

```sh
out=$(mktemp -d)
filter=target/fixtures/lowpass/plughost-test-delay.vst3
dspr measure "$filter" noise --color pink --seed 42 --level-dbfs-rms -18 \
  --from-hz 20 --to-hz 20000 --settle-ms 0 --measure-ms 10000 \
  --fft-length 4800 --window hann --overlap-frames 2400 \
  --json --artifacts "$out/noise" > "$out/noise.json"
open "$out/noise/case-1-spectrum.svg"
jq '.stimulus.sample_sha256, .spectrum.estimator,
    (.spectrum.outputs[] | {channel, readings: [.response[] |
      select(.frequency_hz == (100, 1000, 2200, 10000))]})' "$out/noise.json"
```

The plot and JSON use the same render. At 48 kHz the 4,800-frame transform
puts 10 kHz at **bin 1000**. There are 199 overlapping segments. Look up the
reported `bin`, not an array position: a narrower analysis band can omit bins.
With this stereo fixture the input SHA-256 was
`17b0b6e7d78b399f449cab59520e42030dff2df5b3ee328230911ba0cbc6cdc9`.
Check your own fingerprint before comparing runs.

To compare multiple settings on the same noise samples, run a
[grid of fixed controls](grid.md).

## Cross-check with stepped tones

```sh
dspr measure "$filter" response --frequencies-hz 100,1000,2200,10000
```

Both channels agree with the independent [stepped measurement](curves.md)
within 0.01 dB here, including near cutoff:

| Hz | Noise gain (dB) | Coherence | Stepped fundamental (dB) |
| ---: | ---: | ---: | ---: |
| 100 | −0.0094 | 0.999995 | −0.0089 |
| 1000 | −0.8106 | 0.999996 | −0.8110 |
| 2200 | −2.9844 | 0.999998 | −2.9849 |
| 10000 | −12.7390 | >0.999999 | −12.7389 |

These are per-frequency readings, not the whole signal's RMS gain. A
nonlinear effect can respond differently to a sine and to noise of different
levels or colors. High coherence alone doesn't prove linearity.

## When a bin is missing

After removing declared latency once, dspr applies the same window to matched
input and output segments. For input FFT `X` and output `Y`, it averages
`conj(X) × Y` to get `Sxy` and averages the respective powers for `Sxx` and
`Syy`. The H1 estimate is `Sxy / Sxx` (complex `real` and `imaginary`).
`gain_db` is 20 log₁₀ of its magnitude. Magnitude-squared coherence is
`|Sxy|² / (Sxx × Syy)`.

Gain requires at least four segments, a bin inside the source band, input
density at least −120 dBFS/Hz, nonzero output power and coherence at least
0.9. A single segment can give a misleading perfect score. Check
`unavailable` for the reason behind a gap: a null reading isn't 0 dB.

The same complex bins give [phase and group delay](sweep.md#read-phase-and-group-delay).
Check `timing_unavailable` as well as `unavailable`. Differentiating
amplifies small phase errors. For delay, the bin and both neighbors must
meet `spectrum.estimator.min_delay_coherence`. Otherwise a valid phase can
still have a null delay (`uncertain_delay`).

For example, the default five rectangular segments give **0.97775**
coherence at 1 kHz on `hidden37`, enough for gain but below **0.99992**
for delay. Try the longer Hann measurement above on that fixture instead.
A longer capture supplies more averages; increasing the FFT length alone
can make the slope harder to estimate.

The threshold is a screening rule, not a guaranteed error bound. It budgets
50 µs of delay scatter for a centered difference. With bin spacing Δf in Hz
and K equal to the covered frame count divided by the FFT length
(count overlapping frames once and don't round K),
the threshold is the larger of 0.9 and
`1 / (1 + 2 × (K − 1) × (2π × Δf × 0.00005)²)`.

## Assert two bins without replaying the filter

Run this suite with the same fixture, seed and FFT settings. One instance
supplies all the time-domain checks, both response bins and the SVG.

```sh
dspr test examples/noise.yaml --artifacts "$out/pass" --json > "$out/pass.json"
```

```yaml
{{#include ../../examples/noise.yaml}}
```

All twelve checks pass. The low-pass filter should leave 100 Hz within
0.05 dB of unity. At 10 kHz the fixture's digital response predicts
−12.739 dB. A **maximum** of −12.6 dB tests for at least 12.6 dB of
attenuation. Requiring coherence ≥0.99 here is stricter than the
estimator's 0.9 cutoff.

Replace only the build with the flat delay. Expect exit **1**:

```sh
rc=0
dspr test examples/noise.yaml --plugin target/fixtures/plughost-test-delay.vst3 \
  --artifacts "$out/flat" --json > "$out/flat.json" || rc=$?
echo "$rc"
jq '.results[] | .test_id as $id | .assertions[] | select(.status != "pass") |
    {test_id: $id, channel, metric, frequency_hz, bin, actual, expected}' "$out/flat.json"
```

Only the two 10 kHz gain checks fail. Both measure 0 dB, **12.6 dB above**
the limit. Check the same `observation.stimulus.sample_sha256` in each
result and a different `observation.plugin.binary_sha256`. For both fixtures
Gain (ID 0) should read back at normalized 1. See [suite rules](test.md#share-a-render)
and [exit codes](automation.md#exit-codes).
