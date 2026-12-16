---
title: Find and inspect effects
sidebar:
  order: 3
---

Use `scan` to find bundle paths without running plugin code. Use `inspect` when
you know which build you trust and want its actual effects and controls. You
can go straight to `inspect` with a local build, even if it isn’t installed.

On Apple Silicon macOS 15+ with native Rust and Xcode Command Line Tools,
build the [test fixtures](/guides/native-fixtures/) and both executables:

```sh
scripts/build-fixtures.sh
cargo build --locked --features hosting --bin dspr --example host_smoke
target/debug/dspr scan --help
target/debug/dspr inspect --help
```

## Find a path without loading plugins

```sh
target/debug/dspr scan
target/debug/dspr scan target/fixtures/multi --json
target/debug/dspr scan target/fixtures/half
```

The first command searches `VST3` and `Components` under both
`/Library/Audio/Plug-Ins` and `~/Library/Audio/Plug-Ins`. A directory argument
**replaces** those roots. The scan descends into vendor folders but not into
bundles (including frameworks), backups such as `Effect.vst3.old`, or directory
symlinks underneath the root. A vendor directory like `Acme.Audio.VST3.Tools`
is still searched. The scan writes no cache.

`candidates` is sorted by absolute `bundle` path. Two builds with the same name
remain separate. Each has a `format` (`vst3` or `audio-unit`), a `status`, and
any available `name`, `vendor` and `version`. Missing fields have value `null`.
The `multi` VST3 has `missing_metadata`: it doesn’t supply a module name, even
though its `Info.plist` gives a bundle version of `1.0.0`. The `half` Audio
Unit has `discovered` with the name `test AU`, vendor `plughost` and version
`1.0.0`. The scan reads `moduleinfo.json` and `Info.plist`, skipping metadata
files over 8 MiB. If both bundle version strings are absent, an Audio Unit’s
packed component version is used (for example, 65536 means `1.0.0`).
These are static hints, not a class inventory or a load test.
Even an empty bundle directory can be a candidate.

## Read the host controls

```sh
target/debug/dspr inspect target/fixtures/plughost-test-delay.vst3
target/debug/dspr inspect target/fixtures/plughost-test-au.component --json
```

Inspection runs the supplied plugin in a helper without opening its editor.
The helper isolates crashes but **is not a sandbox**. Only inspect trusted code.
Check the resolved `bundle` before comparing results. Parameter IDs belong to
one format and class, not to a control name across different builds.

- Each entry in `effects` has a `class_id`, `plugin_version`, current
  `main_input_layout` and `main_output_layout`, and `parameters`. Both fixtures
  report stereo in and out. The VST3 class reports version `0.0.0`, which
  differs from the static bundle version.
- `layout_probes` tests offline preparation in a fresh instance per layout.
  Both fixtures report `mono: unsupported` and `stereo: supported` for matching
  input and output at 48,000 Hz with a 512-frame maximum block.
- dspr reads the main buses and VST3 controls before preparation. Some Audio
  Units publish controls only after initialization, so dspr reads AU controls
  after successful stereo preparation, or mono if stereo is unsupported. It
  doesn’t render audio or edit controls. Other settings may expose different
  controls.
- The VST3 Gain (ID 0) has `normalized` and `default_normalized` values of 1
  but displays `100.000 units`. That’s **not** 100 dB. The AU Gain starts at
  0.5 normalized and reports no default. `null` means unknown, not zero.
- `editable`, `automatable`, `bypass`, `hidden`, `list` and `program_change`
  describe separate host flags. `format_value` tests formatting the current
  value; `parse_display` tests parsing that text without applying it. A refused
  conversion is `unsupported`; no value or text to probe means `unknown`.
  A successful parse does not prove that an edit will take effect.

### Verify a control that appears after preparation

The `late` AU fixture publishes Gain and Latency only when initialized.
Use the class ID and Gain ID from inspection on that same build:

```sh
au=target/fixtures/late/plughost-test-au.component
target/debug/dspr inspect "$au" --json
target/debug/dspr measure "$au" tone --class-id 6175667870746175506C6768 \
  --set-normalized id:0=0.25 --json
```

Gain (ID 0) starts at 0.5 normalized. The tone report shows
`effective_normalized: 0.25` and about −6.02 dB gain on each channel.
The fixture maps normalized positions to linear gain from 0 to 2, so
0.25 means half amplitude, not quarter amplitude.

A successful `parameters: []` means the snapshot exposed no controls.
If neither layout works, the AU is unsupported, not parameterless. A
helper failure also stops inspection rather than returning an empty list.

## Select an effect

```sh
bundle=target/fixtures/multi/plughost-test-delay.vst3
target/debug/dspr inspect "$bundle" --json
```

The two effects are `plughost test delay 480` and `plughost test delay 37`.
Both have a discrete Selector (ID 11). Five `intervals` give six positions,
including both endpoints. Its `choices` are:

```json
[
  {"normalized": 0.0, "label": "Alpha"},
  {"normalized": 0.2, "label": "Bravo"},
  {"normalized": 0.4, "label": "Charlie"},
  {"normalized": 0.6, "label": "Delta"},
  {"normalized": 0.8, "label": "Echo"},
  {"normalized": 1.0, "label": "Foxtrot"}
]
```

Read `discrete`, not the presence of units or labels. A missing label stays
`null`. `choices_complete` covers positions: for Large List (512 intervals)
only the first 64 positions are returned, so it’s `false`.

Copy the second effect’s `class_id` into the next command:

```sh
id=706C7567686F737444656C6179000102
target/debug/dspr inspect "$bundle" --class-id "$id"
target/debug/examples/host_smoke --class-id "$id" "$bundle"
```

Expect only the second class, then **37 frames** of declared and removed
latency. The [fixture check](/guides/native-fixtures/) still measures 0 and
−6 dB on both channels. Omitting `--class-id` from this render returns
`ambiguous_class`, even after inspecting one class. Nothing is selected between
commands.

### When a class has no main input or output

```sh
mixed=target/fixtures/mixed/plughost-test-delay.vst3
target/debug/dspr inspect "$mixed" --json
target/debug/examples/host_smoke --class-id "$id" "$mixed"
```

The generator lacks a main input. Its ID and reason appear in
`unsupported_classes` instead of hiding the 37-frame effect in `effects`.
The effect uses the same ID as above. The renderer still requires an explicit
choice. Inspecting just the generator or a bundle with no usable effects
exits 2. A helper crash or timeout still fails the entire inspection.

## Use the result in a script

`scan` and `inspect` with `--json` write one [version 1 document](/catalog-v1.schema.json)
to stdout. Check the exit status: **0** for a completed query (including an
empty scan), **2** for invalid or unsupported requests such as `unknown_class`,
`unsupported_effect` or `no_host`, and **3** for execution failures such as
`helper_crashed` or `helper_timeout`. On failure read `error.kind` and
`error.message`; diagnostics on stderr are not part of the document.
