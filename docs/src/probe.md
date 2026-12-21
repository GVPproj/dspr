# Probe a control

A control can be marked continuous but round an edit, or change after audio
starts. Use `dspr inspect` first: it reads controls **without editing them**.
`dspr probe` deliberately applies edits and processes silence. Use only a
trusted build; the helper isn’t a sandbox.

## Find a setting you can verify

After [building the examples](gain.md#try-the-example-plugins), try two
positions on a control that reports tenths of a unit:

```sh
plugin=target/fixtures/rounded/plughost-test-delay.vst3
dspr inspect "$plugin"
dspr probe "$plugin" --set 'Level=3.75 units' --set-normalized Level=0.038 --suggest-retry --json
```

Read `samples` in command order. Each request starts on a **fresh instance**,
not at the previous setting. Compare `plugin` (including binary SHA-256 and
class ID), `starting_parameters` and `control` before comparing samples.

| Request | Resolved position | Display at that position | Initial readback |
| --- | ---: | --- | --- |
| `Level=3.75 units` | 0.0375 | 3.750 units | 0.038 (3.800 units) |
| `Level=0.038` normalized | 0.038 | 3.800 units | 0.038 (3.800 units) |

The first sample’s `control.discrete` and `setting.quantized` are both false.
The plugin returned a different position **before processing**:
`first_mismatch.processed_frames` is 0. The second sample’s `same_initial_as: 1`
points to the first equal normalized readback at a different resolved position.
That pair doesn’t tell us where the plateau starts or ends. `same_display_as`
compares labels separately: two different positions can share a rounded label.

For stable rounding, opt in with `--suggest-retry`. `retry.normalized` suggests a position to try (0.038).
Here `retry.verified_sample: 2` points to an independent normalized request
that held throughout its probe. With only the first request the index is
null. Nothing is retried automatically; a measurement still verifies its
own edit.

Unlike `measure`, a probe can apply a valid parsed position even when its
formatted text (`resolved_display`) doesn’t match the request. A completed
probe (exit 0) is an observation, **not** verification. If 3.8 units is what
you want, verify it explicitly:

```sh
dspr measure "$plugin" tone --set 'Level=3.8 units' --json
```

## Look for later changes

```sh
dspr probe target/fixtures/level-drift/plughost-test-delay.vst3 --set 'Level=25 units'
```

Here `initial` and `final_readback` both show 0.25. `first_mismatch` shows
0.0625 after 512 frames. That’s the first **observed boundary**, not the exact
instant the value changed. `first_change` records the first different position
or display relative to `initial`, even if the initial edit already mismatched.
Even a position change too small to affect the label counts as drift.
Don’t use a recovered final value as evidence that a control held steady.

Check each sample’s `channels` too. For this fixture, both outputs are
silent. Output peak and RMS cover the 4,800 frames after declared latency.
A non-finite sample anywhere in the raw output, including the latency
prefix, increments that channel’s `non_finite_count` and makes its
`output` null. Gain is undefined for silent input.

## Check a mapping

```sh
dspr probe target/fixtures/gain/plughost-test-delay.vst3 \
  --set-normalized Gain=0 --set-normalized Gain=0.5 --set-normalized Gain=1
```

The midpoint maps to 25 native units, not 50. `resolved_plain` comes from
the plugin’s native converter; it need not match the display or audio gain.
`linear_reference` interpolates between the lowest and highest sampled
positions with native values on the same continuous control. It’s null without
an interior point or usable conversion. For discrete controls compare the
declared `intervals` and `choices` with `setting.quantized`, the resolved
position and the label read back. `choices_complete: false` means the list
was truncated; a probe never sweeps it automatically.

## Limits and errors

- Supply 1–32 requests by title or `id:ID`. Use `--class-id` for a bundle with
  multiple effects. The default layout is stereo; `--layout mono` requests mono.
- Each instance processes 4,800 silent frames at 48 kHz plus its declared
  latency, in blocks of up to 512. A probe doesn’t test other signals,
  positions, control combinations, between-block changes or longer runs.
- In the [v1 report](probe-v1.schema.json) check `error`, then each sample’s
  `first_non_finite` (exit 1) and `first_unavailable_frame` (exit 2). A missing
  normalized readback isn’t zero. Display text can be null for a normalized
  request. Invalid requests exit 2; helper failures exit 3.
