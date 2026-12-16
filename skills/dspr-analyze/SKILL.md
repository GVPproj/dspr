---
name: dspr-analyze
description: Inspect a supplied VST3 or Audio Unit effect with dspr, verify parameter readback and explain per-channel tone gain. Use for local plugin builds or captured dspr JSON reports.
---

# Analyze an effect with dspr

Work in the user's plugin project. Use the supplied `dspr` executable or the
one on `PATH`. For a captured report, skip execution and say what the report
shows, not that you reproduced it.

## Select the build

- Live runs need a hosting-enabled dspr on Apple Silicon macOS 15+. Check
  `dspr --version`, `dspr --help`, `dspr inspect --help` and
  `dspr measure tone --help`. Help alone doesn't prove hosting works. If the
  CLI is missing or returns `no_host`, report the blocker and ask for a hosted
  executable or a captured report. Don't infer anything about the effect.
- Get the exact trusted `.vst3` or `.component` path. Inspection runs plugin
  code in a helper, not a sandbox. If asked to find a build, use
  `dspr scan "$dir" --json` to list candidates without loading them. Don't
  substitute an installed copy or load the first match.
- Run `dspr inspect "$plugin" --json`. Check the resolved `bundle`, `format`,
  `effects` and `unsupported_classes`. Match the requested effect, check its
  `layout_probes` and pass its `class_id` on every measurement. If the build
  or class is ambiguous, list the choices and ask.
- Audio Unit controls reflect the prepared stereo probe, or mono if stereo
  is unsupported. Don't assume the same controls at other settings or treat
  a failed inspection as an empty parameter list.

## Design one tone check

Use the installed help for options and defaults. Start with
`dspr measure "$plugin" tone --class-id "$class_id" --json` and add the
requested settings **before** running it. Each run starts fresh. If asked to
keep evidence, add `--artifacts "$dir"` with a new or empty directory. Resolve
`artifacts` links relative to that directory. Report `artifacts.error` separately
from any plugin failure. Never play back non-finite audio.

- For steady gain, 1 kHz at −18 dBFS peak leaves headroom. For an EQ, probe
  the band in question. For level-dependent behavior, compare two input levels
  at the same frequency. Allow time to settle and change one variable at a time.
- Check the selected class's editable controls, units and `choices`. Prefer a
  unique match in a complete list (`choices_complete`). With `--set`, quote the
  whole `CONTROL=TEXT` argument, including units. Use an exact unique title or
  `id:ID` from this class and format. Set programs before individual controls.
  Use `--set-normalized` only for a known position, never a guess from a label.

## Verify the evidence

Keep the exit status and parse the versioned JSON on stdout separately from
stderr. On a nonzero exit or an `error`, report `error.kind`, `error.message`
or non-finite audio as applicable. Even a rejected edit can include channels;
don't present those as verified readings. Never treat `null` as zero. Under
`plugin`, check `bundle`, `format` and `class_id` against the inspection.

Find each edited ID in `parameters` from the measurement, not inspection. Compare
`setting.request` and `setting.resolved_normalized` with `effective_normalized`.
Note rounding (`setting.quantized`). For text, also check `display` against the
request in the inspected units. `parse_display: supported` isn't readback.
For example, a parser may turn `1000 Hz` into `5.6` on a kHz control. Verify
that the effective position and display represent **1 kHz**, not 5.6 kHz.

Check `first_mismatch` even if the final value looks right. If a setting is
ambiguous or unverified, show the conflicting or missing evidence. Ask for a
unique choice or known position instead of attributing gain to that setting.

## Explain the result

**Observation:** Give the command, dspr version and build identity (resolved
bundle, format, class ID, plugin version and `binary_sha256`). State the
requested and effective setting, `probe` frequency and peak level, sample rate,
layout and actual `measurement` frame range. For each named channel quote
input peak, input and output RMS in dBFS and `gain_db` in dB. Gain compares
measured RMS levels, not the output RMS to the requested peak.

**Interpretation:** Explain what changed at this frequency and level. Label
possible causes as hypotheses and suggest a controlled comparison to distinguish
them. One tone doesn't establish the cause or the response at other settings.
