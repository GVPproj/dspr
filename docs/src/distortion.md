# Is it a harmonic or something else?

A louder third harmonic and a rising noise floor can both increase output
RMS. Send the same sine at several drives and compare **THD** (resolved
harmonics) with **THD+N** (the whole in-band residual). Both use the same
output fundamental, channel and frames. Neither measures sound quality.

## Locate a harmonic

[Build the example plugins](gain.md#try-the-example-plugins), then run from
the repository root. The `cubic` waveshaper computes `y = x + x³`.

```sh
out=$(mktemp -d)
plugin=target/fixtures/cubic/plughost-test-delay.vst3
dspr measure "$plugin" distortion --frequency-hz 1000 \
  --levels-dbfs-peak=-18,-12.0412,-6.0206 --set-normalized Gain=1 \
  --settle-ms 100 --measure-ms 500 --band-from-hz 20 --band-to-hz 20000 \
  --max-order 5 --artifacts "$out/drives" --json > "$out/curve.json"
jq '.points[] | {drive: .probe.level_dbfs_peak, left: (.distortion[] |
    select(.channel == "left") | {fundamental_dbfs_peak,
    h3: (.harmonics[] | select(.order == 3)), thd_percent, thdn_percent})}' "$out/curve.json"
```

Open `drives/case-1-distortion.svg` under `$out`. Each drive starts a fresh
instance. Compare the H3 markers at **3 kHz** on the shared dBFS peak scale.
The adjacent dBc reading is relative to the **measured output** fundamental,
not the input peak. In JSON, check `distortion_plan` and the control readbacks
at each point. At 48 kHz the measurement covers frames `[4800, 28800)` after
latency compensation, with 2 Hz bin spacing.

Check the loudest drive independently. For input peak `A`, the identity
`sin³(t) = (3 sin(t) − sin(3t)) / 4` gives fundamental peak `A + 3A³/4` and
H3 peak `A³/4`. At −6.0206 dBFS peak, `A ≈ 0.5`:

- H1 is 0.59375 (−4.528 dBFS peak). H3 is 0.03125 (−30.103 dBFS peak).
- H3/H1 is 1/19, or **−25.575 dBc**. Both ratios are **5.263%** because
  H3 is the only resolved residual. At peak 0.25 they fall to **1.493%**.

Expect agreement within 0.01 dB or 0.01 percentage point for this fixture.

## Protect two drives

See the passing suite’s [harmonic plot](recipes/distortion/case-1-distortion.svg),
[JSON report](recipes/distortion/report.json) and
[resolved settings](recipes/distortion/settings.json) from one example build.
Your binary fingerprint may differ.

```yaml
{{#include ../../examples/distortion.yaml}}
```

`expect_points` selects exact listed peaks, never the nearest one. Each entry
checks one metric. Only harmonic levels take an `order`. Bounds and target
± tolerance are inclusive; comparisons use unrounded values. Percent tolerances
are percentage points. Set `channel: left` inside a rule to check just the
left channel. The −18 dBFS point is observed but has **no distortion limit**.

Before loading the plugin, dspr checks for contradictory bounds at each
drive and channel. For example, H3 ≥ −20 dBc requires THD ≥ 10%, and THD+N
cannot be lower than THD. A 5% maximum for either ratio contradicts that H3 limit.

Run the unchanged suite against all three builds. The last two should fail.

```sh
out=$(mktemp -d)
for mode in cubic cubic-strong cubic-noise; do
  rc=0
  dspr test examples/distortion.yaml \
    --plugin "target/fixtures/$mode/plughost-test-delay.vst3" \
    --artifacts "$out/$mode" --json > "$out/$mode.json" || rc=$?
  echo "$mode: exit $rc"
done
jq '.results[].points[] | .level_dbfs_peak as $drive | .assertions[] |
    select(.status != "pass") |
    {drive: $drive, channel, metric, order, actual, expected}' "$out/cubic-noise.json"
```

At −6.0206 dBFS peak the **left** readings are:

| Build | H3 (dBc) | THD | THD+N | Exit |
| --- | ---: | ---: | ---: | ---: |
| `cubic` | −25.575 | 5.263% | 5.263% | 0 |
| `cubic-strong` | −20.828 | 9.091% | 9.091% | 1 |
| `cubic-noise` | −25.541 | 5.284% | 5.708% | 1 |

Look up the failed drive and channel in each `case-1-distortion.svg`.
Doubling the cubic coefficient raises H3 and both ratios. Adding seeded
noise (about 0.01 RMS) instead breaks **only THD+N** at each checked drive
on both channels. The suite allows small harmonic-bin fluctuations from the
noise. On an unknown build, more residual alone doesn’t establish noise:
modulation, an unrelated tone or harmonics beyond the order cap also count.
Compare absolute levels and the reference before assigning a cause.

## What counts

- A single rectangular FFT covers the full measurement, at least ten cycles,
  even length, at most 65,536 frames. The carrier must land exactly on a
  bin. For 997 Hz at 48 kHz use `--measure-ms 1000`, not 500. An off-bin
  request fails before plugin load rather than counting leakage as distortion.
- The band includes bin centers at both limits and must contain H1 and H2
  below Nyquist. THD sums squared RMS of resolved lines from H2 through
  `last_order`, takes the square root and divides by H1 RMS. `max_order`
  (2–32) caps the reported orders, not what the plugin can generate. Orders
  at or above Nyquist aren't markers. If any order through H32 folds onto
  H1 or a measured order, change the carrier or sample rate. For example,
  at 48 kHz a 9.6 kHz carrier folds H3 onto H2 even with `--max-order 2`.
  Orders above H32 are not checked.
- To count as resolved, H1 and each harmonic must reach the floor and have
  **at least 4× the magnitude of each adjacent FFT bin** (about 12 dB contrast),
  even at a band edge. This rejects broad leakage, such as a 3001 Hz spur
  straddling the 3000 and 3002 Hz bins. It can also hide a weak line near
  strong noise. A tone very close to a bin center can still look harmonic:
  repeat with a different coherent window or carrier before inferring a cause.
- THD+N divides in-band residual RMS by that same H1 RMS. Removing DC and
  the carrier bin subtracts the mean and fitted sine and cosine on this
  coherent grid. All other in-band power counts once, including Nyquist
  when selected. Both ratios are multiplied by 100.
- The floor is −120 dBFS peak (sine-equivalent for aggregate RMS). Below
  it, levels or ratios are `null`, not exact zeros. Unresolved harmonics
  are also `null`; their in-band power still counts in THD+N. A missing H1 makes the
  point unavailable. A clean sine can complete with no resolved harmonics,
  but an assertion on a missing reading returns exit 2, never a pass.
