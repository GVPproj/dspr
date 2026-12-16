---
title: Measure a plugin
---

On Apple Silicon macOS 15+, build the CLI and [test fixtures](/guides/native-fixtures/)
from the repository root. Only load trusted builds: the helper isolates crashes
but isn't a sandbox.

```sh
scripts/build-fixtures.sh
cargo build --locked --features hosting
dspr=target/debug/dspr
fx=target/fixtures/plughost-test-delay.vst3
"$dspr" measure "$fx" tone
"$dspr" measure "$fx" tone --frequency-hz 1000 --level-dbfs-peak -18 --json
```

## Read the tone

On **left** and **right**, expect −18.00 dBFS sample peak, −21.01 dBFS RMS,
and 0.00 dB gain (all within 0.01 dB). Expect absolute DC offset at most
0.00001 in linear sample units. The peak is the largest
absolute sample. A sine over whole cycles has RMS equal to its amplitude
divided by √2. That 3.01 dB difference isn't attenuation. Gain compares the
**measured RMS levels**, `20 log10(output RMS / input RMS)`; positive means
amplification. DC is the signed mean in linear sample units.

The phase-zero sine is identical on both channels. One fresh instance processes
it continuously at 48 kHz, stereo float32, in blocks of at most 512 frames.
The first 500 ms settle the effect. The next 500 ms are frames **[24000, 48000)**:
frame 48000 is excluded. The fixture's 480 frames of latency are already removed
from the output. Don't shift the window again.

```sh
"$dspr" measure "$fx" tone --frequency-hz 10 --level-dbfs-peak -12 \
  --sample-rate-hz 44100 --block-frames 64 --layout stereo \
  --settle-ms 1 --measure-ms 10
```

Here the window is **[45, 44145)**. Durations round up to whole frames and
tone extends measurement to at least ten cycles. The last block can be short.
Keep the frequency above zero and below half the sample rate, and the peak
at or below 0 dBFS. Settling, measurement and latency flush together may not
exceed 2,880,000 frames. The helper also has a five-second render deadline.
Use `--layout mono` only for effects that accept it: this stereo fixture
rejects mono rather than adapting. For multi-effect bundles,
[inspect the classes](/guides/scan-inspect/) and pass `--class-id`.

## Set and verify controls

```sh
"$dspr" inspect "$fx"
"$dspr" measure "$fx" tone --set 'Gain=25 units'
"$dspr" measure "$fx" tone --set-normalized '0=0.5' --json
```

Both runs set parameter **0** (Gain). Look for `25.000 units` and an
`effective_normalized` value of **0.5**. Both channels measure **−6.021 dB**
gain (within 0.01 dB). This fixture's display is nonlinear: 25 units
doesn't mean 25% amplitude. Never infer an audio gain from a label.

- Use a unique exact title or a numeric host ID. If a title is ambiguous,
  inspect the **same format and class** and rerun using the ID. IDs can
  differ across formats. If a numeric title also matches another control’s
  ID, specify `title:123` or `id:123` before the `=`.
- Repeat either flag for different controls, not twice for the same one.
  Edits apply in command-line order, including across `tone` or `silence`.
  Set a program **before** its individual controls: for example,
  `--set-normalized 6=0.5 --set 'Gain=25 units'`. Reversing these flags
  resets Gain to 0.25 and rejects the request before rendering.
- Include units for display values. A unique listed choice takes precedence
  over a plugin's parser. Explicit Hz and kHz values can match across units.
  Otherwise the plugin has to convert the text **and** format the intended
  result. If this fails, inspect the choices and use a known normalized
  position rather than guessing.
- In JSON, compare the edited parameter's `setting.request` and
  `setting.resolved_normalized` to `effective_normalized` and `display`.
  Normalized requests must be finite in [0, 1]. Discrete positions round
  to the nearest step (ties up); `setting.quantized` records a change.
  dspr checks readback after all edits, after each processing block and
  in the final snapshot: absolute error at most 0.000001 and strictly less
  than half a step. Display requests must still match the label. A mismatch
  exits 2 even if the plugin restores the value later. A change entirely
  within one block may not be observable through host readback.

## Distinguish silence, a quiet floor and invalid output

```sh
"$dspr" measure "$fx" silence --json
"$dspr" measure target/fixtures/noise/plughost-test-delay.vst3 silence
"$dspr" measure target/fixtures/infinity/plughost-test-delay.vst3 silence --json
echo "$?"  # 1
```

`silence` sends zeros through a fresh instance. It uses the same settling and
measurement defaults as tone, without a minimum cycle count. There's no
gain reference: `gain_db` is null. Compare the channels independently:

- The unmodified delay returns **exact zero** on both channels and exits 0.
  Each output has `silent: true`, linear `peak`, `rms` and `dc_offset` of 0,
  and null `peak_dbfs` and `rms_dbfs`. A null is not a number and must
  never satisfy a numeric bound. In particular, it isn't 0 dBFS.
- The noise fixture alternates ±0.00001. Expect **−100.00 dBFS** RMS and
  peak within 0.01 dB, zero DC, `silent: false` and exit 0. A steady bias
  instead produces a nonzero signed DC offset.
- The infinity fixture returns one invalid sample on **right** at input
  frame **7**, raw output frame **487**. That's during settling, but the
  command exits **1**. Both probes count every NaN and infinity, even
  before the measurement window. `first_non_finite` identifies the earliest
  fault. Its `frame` can be negative during the latency prefix; `raw_frame`
  counts from the first processed sample. Affected channels have a positive
  `non_finite_count` and null `output` and `gain_db`, not silent zeros.

## Keep the evidence

For `tone` and `silence`, `--json` writes one [version 1 document](/measure-v1.schema.json) to stdout.
To compare multiple frequencies or levels, [measure a curve](/guides/curves/).
To set pass/fail limits on these readings, [write a regression suite](/guides/test/).
Check `plugin.bundle`, `class_id`, `plugin_version` and `binary_sha256`
(the executable, not the whole bundle) before comparing builds. `parameters`
records post-render readback; missing values or labels are null. `settings` and
`probe` describe the request; `settling` and `measurement` give actual half-open
ranges. Read each entry in `channels` separately. No files are written by default.

To keep the report and resolved settings, choose a new or empty directory:

```sh
"$dspr" measure "$fx" tone --artifacts "$(mktemp -d)"
```

The terminal lists `report.json` and `settings.json`. With `--json`, resolve
`artifacts` links relative to that directory. For non-finite output, the
[raw WAVs](/guides/test/#find-the-failure-evidence) preserve invalid samples:
inspect them numerically, not through speakers.

Exit 0 means a completed observation, not a judgment of sound quality.
Non-finite audio exits 1. Invalid requests and unavailable measurements
exit 2; execution failures exit 3. Exits 2 and 3 include an `error` with
`kind` and `message`. Keep stderr separate for helper logs.

**Check `error` before using readings.** A rejected edit can include plugin
and parameter evidence without `channels`; in that case the frame ranges
are planned, not rendered. If drift is detected during processing, the report
keeps the completed channels and any audio faults for diagnosis, not as a
verified measurement. For example:

```sh
"$dspr" measure target/fixtures/drift/plughost-test-delay.vst3 tone \
  --set 'Gain=25 units' --json
echo "$?"  # 2
```

Gain’s `first_mismatch` records 0.25 after `processed_frames: 512`, even
though final readback is 0.5. This count marks the check boundary, not the
exact frame of the change. The right-channel infinity at raw frame 487
is still reported; the parameter rejection takes precedence over exit 1.
