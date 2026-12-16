---
title: Test a filter and a compressor
---

Which parts of a curve should a rebuild preserve? These two recipes use
`dspr test --artifacts` to measure, plot and check the **same** samples. You can
read the saved plots and JSON on any platform.

To reproduce them on Apple Silicon macOS 15+, run this once at the repository
root with [the fixture prerequisites](/guides/native-fixtures/):

```sh
scripts/build-fixtures.sh
cargo build --locked --features hosting --bin dspr
out=$(mktemp -d)
```

Both fixtures use stereo at 48 kHz with 512-frame blocks and zero latency.
Each point starts a fresh instance and feeds the same sine to both channels.
Use a new output directory for each run. Expect exit **0** for both suites.

## Filter: keep the bass, attenuate the highs

The one-pole low-pass should leave 100 Hz within 0.1 dB of unity and cut
10 kHz by **at least** 12.6 dB. That makes the second check a *maximum* of
−12.6 dB, not a minimum. Run `examples/response.yaml`:

```sh
target/debug/dspr test examples/response.yaml --artifacts "$out/response"
```

```yaml
version: 1
plugin: ../target/fixtures/lowpass/plughost-test-delay.vst3
sample_rate_hz: 48000
parameters:
  Gain: { normalized: 1 }
tests:
  - id: lowpass-landmarks
    probe: response
    frequencies_hz: [100, 1000, 10000]
    level_dbfs_peak: -24
    expect_points:
      - frequency_hz: 100
        gain_db: { target: 0, tolerance: 0.1 }
      - frequency_hz: 10000
        gain_db: { max: -12.6 }
```

![Left and right fundamental gain falls from nearly 0 dB at 100 Hz to −12.74 dB at 10 kHz. Both endpoints pass.](/recipes/response/case-1-response.svg)

[Full-size SVG](/recipes/response/case-1-response.svg) ·
[Report](/recipes/response/report.json) · [Settings](/recipes/response/settings.json)

The fixture reads back unity Gain (normalized 1). Each −24 dBFS peak tone
settles for 500 ms. Over frames **[24000, 48000)** the fitted fundamental
gains are **−0.009, −0.811 and −12.739 dB** on both channels. Check
`results[0].points[].fundamental[].fundamental_gain_db`, not total RMS gain.

Green dots mark passing checks. The 1 kHz point has no assertion. The line
connects three measurements on a log axis; it doesn't locate the cutoff
or guarantee the response between points.

**Break it:** substitute the flat unity delay without changing the suite.

```sh
target/debug/dspr test examples/response.yaml \
  --plugin target/fixtures/plughost-test-delay.vst3 --artifacts "$out/flat"
```

Expect exit **1**. Only point **#3** fails: 0 dB at 10 kHz exceeds the
maximum by **12.6 dB** on each channel.

## Compressor: protect the knee and ratio

At 4:1, every 4 dB of input above the fixture's −18 dBFS peak threshold
should add only 1 dB at the output. Pin unity below and at the knee, then
check two levels above it. Run `examples/transfer.yaml`:

```sh
target/debug/dspr test examples/transfer.yaml --artifacts "$out/transfer"
```

```yaml
version: 1
plugin: ../target/fixtures/compressor/plughost-test-delay.vst3
sample_rate_hz: 48000
parameters:
  Ratio: { text: "4:1" }
tests:
  - id: compressor-knee
    probe: transfer
    frequency_hz: 1000
    levels_dbfs_peak: [-24, -18, -12, -6]
    settle_ms: 1500
    expect_points:
      - level_dbfs_peak: -24
        gain_db: { target: 0, tolerance: 0.2 }
      - level_dbfs_peak: -18
        gain_db: { target: 0, tolerance: 0.2 }
      - level_dbfs_peak: -12
        gain_db: { target: -4.5, tolerance: 0.2 }
      - level_dbfs_peak: -6
        gain_db: { target: -9, tolerance: 0.2 }
```

![Both channels show 0 dB gain up to −18 dBFS peak, then −4.5 and −9 dB. All four checks pass.](/recipes/transfer/case-1-transfer.svg)

[Full-size SVG](/recipes/transfer/case-1-transfer.svg) ·
[Report](/recipes/transfer/report.json) · [Settings](/recipes/transfer/settings.json)

Check that Ratio reads back **4:1**. After 1500 ms of settling, the 1 kHz
sine gives **0, 0, −4.5 and −9 dB** of RMS gain over frames **[72000, 96000)**
on both channels. The gold bars allow ±0.2 dB at each input peak.

Don't subtract the horizontal axis from the output RMS. At −6 dBFS **peak**,
the input is −9.01 dBFS **RMS** and the output is −18.01 dBFS RMS.
Their difference is −9 dB, the plotted `observation.channels[].gain_db`.
This settled curve doesn't measure attack or release.

**Break it:** [change only the ratio to 2:1 in a temporary copy](/guides/test/#trace-a-failed-marker).
Expect exit **1**. Points **#3** and **#4** fail on both channels, with
errors of **+1.5 and +3 dB**. The unchanged low-level points help distinguish
this from an overall gain shift.

For more points or another drive level, [measure without assertions](/guides/curves/).
To reproduce the published evidence, [refresh the recipe samples](/build/#refresh-the-recipe-samples).
