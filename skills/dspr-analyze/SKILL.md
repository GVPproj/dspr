---
name: dspr-analyze
description: Inspect a trusted VST3 or Audio Unit build with dspr, verify control settings and explain tone gain per channel. Also works with captured dspr JSON.
---

# Analyze an effect

Work in the user’s plugin project. For a saved report, skip execution and label
results **captured**, not reproduced.

## Pick the right build

Use the supplied executable or `dspr` on `PATH`. Check `dspr --version`,
`dspr --help`, `dspr inspect --help` and `dspr measure tone --help` for the
installed interface. Live runs require hosting on Apple Silicon macOS 15+.
If dspr is missing or returns `no_host`, ask for a hosting build or a report.

- Get the exact trusted `.vst3` or `.component` path. Inspection executes
  plugin code, not in a sandbox. `dspr scan "$dir" --json` lists candidates
  without loading them. Never substitute an installed copy.
- Run `dspr inspect "$plugin" --json`. Match `bundle`, `format`, `effects`,
  `unsupported_classes` and `layout_probes`. Ask if the build or class is
  ambiguous. AU controls reflect the prepared stereo or fallback mono probe.

## Measure one thing

Start with this command. Add the requested settings **before** running it:

```sh
dspr measure "$plugin" tone --class-id "$class_id" --json
```

Use a steady tone with headroom (e.g. 1 kHz at −18 dBFS peak). For EQ, probe
its band. Allow settling time. Change one variable per comparison.

Use editable controls from this class. Prefer unique choices in a complete
list. Quote `--set 'CONTROL=TEXT'` with units and an exact title or `id:ID`.
Set programs first. Use `--set-normalized` only for known positions.

If asked to save evidence, add `--artifacts` with a new or empty directory.
Resolve links there. Report `artifacts.error` separately. Never play invalid audio.

## Verify before explaining

1. Keep exit status, versioned JSON stdout and stderr separate. On failure,
   report `error.kind`, `error.message` or non-finite audio. Rejected edits
   can still include channels. Don’t present them as verified or treat null as zero.
2. Match `plugin` to the inspected bundle, format and class. In measurement
   `parameters`, compare each `setting.request` and `setting.resolved_normalized`
   with `effective_normalized`. Check `setting.quantized`, `display` in the
   requested units and `first_mismatch` even when the final value looks right.
   Parser support isn’t readback. Show discrepancies and ask rather than guess.
3. Give the command, dspr version, build identity, plugin version, `binary_sha256`,
   requested and effective settings, tone frequency and peak, sample rate,
   layout and measured frame range. For each channel report input peak and
   input/output RMS in dBFS, then `gain_db` in dB. Compare RMS to RMS.
4. Explain what changed at this frequency and level. Label possible causes
   as hypotheses and suggest one controlled comparison.
