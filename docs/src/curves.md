# Plot and test a curve

To see which frequencies your effect boosts or cuts, plot its **response**.
Use a trusted build: the helper runs plugin code without a sandbox.

```sh
out=$(mktemp -d)
dspr measure ./build/MyPlugin.vst3 response --from-hz 20 --to-hz 20000 \
  --points 61 --level-dbfs-peak -18 --artifacts "$out/response"
open "$out/response/case-1-response.svg"
```

Each point starts a fresh instance. At each frequency, dspr fits the
fundamental so harmonics don’t count as extra gain. If either fitted peak
falls below −120 dBFS, the gain is unavailable. A gap isn’t 0 dB.

To see how gain changes as you drive the effect harder, plot **transfer**
at a fixed 1 kHz instead:

```sh
out=$(mktemp -d)
dspr measure ./build/MyPlugin.vst3 transfer --levels-dbfs-peak=-24,-18,-12,-6 \
  --settle-ms 1500 --artifacts "$out/transfer"
open "$out/transfer/case-1-transfer.svg"
```

This plots total RMS gain against input peak. Increase `--settle-ms` until
readings stabilize. A settled curve won’t tell you attack or release times.

## Test a low-pass filter

Read the saved results below, or [prepare the example plugins](gain.md#try-the-example-plugins)
and run both recipes from the dspr repository root.

```sh
out=$(mktemp -d)
dspr test examples/response.yaml --artifacts "$out/response"
```

```yaml
{{#include ../../examples/response.yaml}}
```

![Both channels pass at 100 Hz and 10 kHz. Gain falls to −12.74 dB.](recipes/response/case-1-response.svg)

[Full-size plot](recipes/response/case-1-response.svg) · [Report](recipes/response/report.json) · [Settings](recipes/response/settings.json)

After 500 ms of settling, both channels measured **−0.009, −0.811 and
−12.739 dB** over frames `[24000, 48000)`. Green dots mark passing checks.
The 1 kHz point was measured but not checked. The line between points
doesn’t establish the cutoff.

**Make it fail:** swap in a flat delay. At least 12.6 dB of attenuation
means a **maximum** of −12.6 dB. Only point #3 fails: 0 dB exceeds that
limit by 12.6 dB on both channels.

```sh
dspr test examples/response.yaml --plugin target/fixtures/plughost-test-delay.vst3 \
  --artifacts "$out/flat"
```

## Test a compressor

With the [example plugins](gain.md#try-the-example-plugins) ready:

```sh
out=$(mktemp -d)
dspr test examples/transfer.yaml --artifacts "$out/transfer"
```

```yaml
{{#include ../../examples/transfer.yaml}}
```

![Both channels pass. Gain stays at unity through −18 dBFS peak, then falls to −4.5 and −9 dB.](recipes/transfer/case-1-transfer.svg)

[Full-size plot](recipes/transfer/case-1-transfer.svg) · [Report](recipes/transfer/report.json) · [Settings](recipes/transfer/settings.json)

Both channels measured **0, 0, −4.5 and −9 dB** over frames `[72000, 96000)`.
The gold bars allow ±0.2 dB. At −6 dBFS peak, the input is 12 dB above
threshold. A 4:1 ratio leaves 3 dB above threshold. That’s 9 dB of reduction:
RMS fell from −9.01 to −18.01 dBFS.

**Make it fail:** change only the ratio to 2:1.

```sh
sed 's/4:1/2:1/' examples/transfer.yaml > "$out/ratio.yaml"
dspr test "$out/ratio.yaml" --plugin target/fixtures/compressor/plughost-test-delay.vst3 \
  --artifacts "$out/failed"
```

Red markers #3 and #4 show **+1.5 and +3 dB** errors on both channels.
The quieter points still pass, which argues against an overall gain shift.
Find #4 in `failed/report.json` at `results[0].points[3]` and check the
ratio in `observation.parameters`.
