---
title: Measure response and transfer curves
---

Use **response** to vary frequency and measure the gain of the fundamental.
Use **transfer** to vary input peak and measure the change in total RMS level.
Each point gets a fresh instance, a continuous sine through settling and
measurement, and the same [control checks as tone](/guides/measure/#set-and-verify-controls).

On Apple Silicon macOS 15+, build the [local fixtures](/guides/native-fixtures/)
and CLI from the repository root. Only load trusted effects; the helper isn't a sandbox.

```sh
scripts/build-fixtures.sh
cargo build --locked --features hosting
dspr=target/debug/dspr
filter=target/fixtures/lowpass/plughost-test-delay.vst3
compressor=target/fixtures/compressor/plughost-test-delay.vst3
```

## Response: a digital low-pass

```sh
"$dspr" measure "$filter" response --from-hz 20 --to-hz 20000 --points 61 \
  --level-dbfs-peak -18 --set-normalized Gain=1 --json
"$dspr" measure "$filter" response --frequencies-hz 20,200,2000,20000 \
  --level-dbfs-peak -18 --set-normalized Gain=1
```

The first command steps through 61 logarithmically spaced frequencies including
both endpoints: `20 × 10^(i/20)` Hz for `i = 0…60`. The second measures just
four of them. It's a sequence of tones, not an FFT sweep. The **−18 dBFS peak**
stimulus matters: a nonlinear effect can have a different response at another level.
At 48 kHz, each point here settles for 500 ms and fits frames **[24000, 48000)**
on both input and latency-compensated output.

At unity Gain the fixture starts with zero history and applies
`y[n] = 0.25 x[n] + 0.75 y[n−1]` independently to each channel. To check it
without rendering the recurrence, evaluate its digital transfer function
`H(z) = 0.25 / (1 − 0.75 z⁻¹)` on the unit circle. For `w = 2π f / 48000`,
expect `20 log10(0.25 / sqrt(1 + 0.75² − 1.5 cos(w)))` dB. Both channels
should match within **0.1 dB** above the floor.

| Frequency (Hz) | Fundamental gain (dB) |
| ---: | ---: |
| 20 | −0.0004 |
| 200 | −0.0356 |
| 2000 | −2.5954 |
| 20000 | −16.6072 |

Read `points[].fundamental[]` by `channel`. For each signal, dspr fits
`a sin(wn) + b cos(wn) + c` by least squares, even for a fractional number of
cycles. The fitted peak is `sqrt(a² + b²)`. `fundamental_gain_db` is
`20 log10(output fitted peak / input fitted peak)`. The constant accounts for
DC; the two quadratures allow phase shift. Unlike `channels[].gain_db` (RMS),
this doesn't sum harmonic power into the gain. A short window can still leak
other frequencies into the fit. Try a longer `--measure-ms` to check stability.

**Floor:** if either fitted peak falls below **−120 dBFS peak**,
`fundamental_gain_db` is null and `unavailable` is `below_floor`, not 0 dB.
Try `--level-dbfs-peak -110` on the four-point list: the 20 kHz output falls
below the floor. This reporting limit isn't an estimate of plugin noise.
An unstable fit very close to Nyquist gives `ill_conditioned`. Use the measured
points; dspr doesn't infer a cutoff between them.

## Transfer: a hard-knee peak compressor

```sh
"$dspr" measure "$compressor" transfer --levels-dbfs-peak=-36,-24,-18,-12,-6 \
  --settle-ms 1500 --set 'Ratio=4:1' --json
"$dspr" measure "$compressor" transfer --levels-dbfs-peak=-6,-12,-18,-24,-36 \
  --settle-ms 1500 --set-normalized Ratio=0
```

The fixture is fully wet, with a fixed **−18 dBFS peak** threshold, a hard knee
and no makeup gain. Ratio defaults to 4:1 (normalized 1); normalized 0 gives
2:1. Its detector holds the largest absolute sample seen on each channel. The
default **1 kHz** sine at 48 kHz lands on its peaks. Below threshold expect
unity gain. Above it, gain in dB is `excess dB × (1 / ratio − 1)`.

| Input peak (dBFS) | Input RMS (dBFS) | Output RMS at 4:1 (dBFS) | Gain at 4:1 (dB) | Gain at 2:1 (dB) |
| ---: | ---: | ---: | ---: | ---: |
| −36 | −39.01 | −39.01 | 0 | 0 |
| −24 | −27.01 | −27.01 | 0 | 0 |
| −18 | −21.01 | −21.01 | 0 | 0 |
| −12 | −15.01 | −19.51 | −4.5 | −3 |
| −6 | −9.01 | −18.01 | −9 | −6 |

At −6 dBFS peak the input is 12 dB above threshold. A 4:1 ratio leaves 3 dB
of excess, so expect **−9 dB gain within 0.2 dB** on each channel. Subtract
`channels[].input.rms_dbfs` from `output.rms_dbfs`, not the nominal
`probe.level_dbfs_peak`. This is the `gain_db` reading, including any distortion
or DC. Reverse the list with the same ratio: the held peak can't carry over.

These commands discard 1500 ms before measuring 500 ms, frames **[72000, 96000)**.
For slow processors, increase `--settle-ms` until the readings stabilize. The
curve doesn't track changes over time, so it can't measure attack or release.

To turn observations into pass/fail checks, follow the [filter and compressor recipes](/guides/curve-recipes/).

## Save an SVG

Use a new or empty directory for each run. From the same checkout with the
fixtures above, generate plots and their numerical reports together:

```sh
out=$(mktemp -d)
"$dspr" measure "$filter" response --from-hz 20 --to-hz 20000 --points 61 \
  --level-dbfs-peak -18 --set-normalized Gain=1 --artifacts "$out/filter"
"$dspr" measure "$compressor" transfer --levels-dbfs-peak=-36,-24,-18,-12,-6 \
  --settle-ms 1500 --set 'Ratio=4:1' --artifacts "$out/compressor" --json
```

Open `$out/filter/case-1-response.svg` or `$out/compressor/case-1-transfer.svg`.
Each channel has its own panel. Response plots fundamental gain against log
frequency. Transfer plots **RMS gain**, not output level, against input **peak**.
For example, the last compressor point is −9 dB, not −18.01 dBFS.

The blue trace connects measured gains in increasing horizontal order. A
missing or rejected gain breaks the line; don't read a gap as 0 dB. A host
failure stops the curve. For example, if you request 100, 10000, then 1000 Hz
and the last render fails, the plot leaves a gap at 1000 Hz rather than
connecting the two successful points.

Hover over a sample in a browser for its **one-based report index**. Check
`report.json` for the original order, unrounded readings, actual frame
windows and any errors. If the control values don't fit in the plot header,
look in `settings.json` for the complete list. The SVG uses the same
observations, not a second render. No files are saved without `--artifacts`.
To add limits and pass/fail markers, [plot a suite](/guides/test/#trace-a-failed-marker).

## Check the report

`--json` returns one [curve v1 document](/curve-v1.schema.json). `points` keeps
request order, including repeats. Each point includes the [tone report fields](/guides/measure/#keep-the-evidence):
check `probe`, `settings`, `measurement`, `plugin` and `parameters` before
comparing channels. The binary, class and effective normalized positions of
editable controls must agree across points. Read-only meters may change.

- Use frequencies strictly between zero and half the sample rate and finite
  peaks at or below 0 dBFS with nonzero float32 amplitude. Use 1–256 listed
  points or 2–256 increasing log points. Each measurement lasts at least ten
  cycles. All settling and measurement windows together must fit in 28,800,000
  frames. Each point including its latency flush must fit in 2,880,000 frames.
- Exit 0 means every requested gain is available. Non-finite output anywhere
  in a render exits 1 and invalidates that channel, including its fit
  (`invalid_audio`). Check `first_non_finite` and `non_finite_count`.
- An unavailable fit or a silent transfer output produces `unavailable_gain`
  and exit 2. Other points still run. Don't replace null gains with zero.
- An invalid request or rejected setting exits 2; execution errors exit 3.
  These stop the curve; any returned points are diagnostic evidence.
  Always check `error` first. The highest applicable exit code wins.

Points run serially. In one Apple Silicon debug build the 61-point response
above took 11.5 seconds and the five-point transfer took 1.1 seconds wall time,
including helper startup. These are example runtimes, not deadlines.
