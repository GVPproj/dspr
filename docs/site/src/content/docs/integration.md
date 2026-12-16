---
title: Automate dspr with JSON
---

Use the [CLI reference](/reference/dspr/) for syntax and defaults. For a CI
job or an agent, request `--json`, capture the **process exit code** and parse
**stdout** as one JSON document. Keep stderr separate: it can include plugin
logs. Don't match error messages or scrape rounded terminal readings.

## Choose the contract

Check `version` before interpreting a report. Use the published v1 schemas
for the operation you ran:

| Operation | Schema |
| --- | --- |
| Find bundles or inspect a class | [Catalog report](/catalog-v1.schema.json) |
| Measure tone or silence | [Measurement report](/measure-v1.schema.json) |
| Measure a response or transfer curve | [Curve report](/curve-v1.schema.json) |
| Run a regression suite | [Suite input](/suite-v1.schema.json) and [test report](/test-v1.schema.json) |
| Save [run evidence](/guides/test/#find-the-failure-evidence) | [Resolved settings](/settings-v1.schema.json) and the original operation's report |

Validate the parsed YAML as data, not as a string. When validating offline,
keep the schemas together under their published filenames so relative `$ref`
links resolve. Schema validation doesn't check that a plugin exists or can
accept a requested setting.

## Make a suite reproducible

In the [gain suite](https://github.com/GVPproj/dspr/blob/main/examples/gain.yaml),
`../target/fixtures/plughost-test-delay.vst3` starts at the **suite directory**.
Moving the YAML changes what that path means. To test a CI build without
rewriting the suite, override the plugin on the command line. Relative CLI
paths start at the **working directory**. Before comparing runs, check the
`bundle`, `class_id` and `binary_sha256` fields in `observation.plugin`:
two builds can share a class ID.

[Inspect the same build](/guides/scan-inspect/) to identify parameters. Use
an exact title or an explicit host ID, and set programs before individual
controls. The fixture's `Gain: { text: "25 units" }` resolves to **0.5**,
not 0.25. Check `observation.parameters` for the effective value rather than
inferring it from the label. See [control readback](/guides/measure/#set-and-verify-controls).

After 500 ms of settling, the suite measures 500 ms of a 1 kHz tone at
−18 dBFS peak. At 48 kHz the window is frames `[24000, 48000)`. A gain
target of −6.0206 dB with tolerance 0.01 allows **−6.0306 through −6.0106 dB**,
inclusive, on each channel. Tolerances are absolute in the
metric's units, not percentages. Use inclusive `min` or `max` for a one-sided
limit. For exact silence check linear RMS: a null dBFS reading is not zero.

## Route a test result

With the [trusted fixtures](/guides/native-fixtures/) and hosted CLI built on
Apple Silicon macOS 15+, run from the repository root. Preserve nonzero exits
even in a shell with `set -e`:

```sh
rc=0
target/debug/dspr test examples/gain.yaml --json > report.json || rc=$?
```

A top-level `error` means there's no case list. For example, malformed YAML
returns exit 2 with `error.kind` equal to `invalid_suite`. Otherwise,
`exit_code` is the highest code across cases in this run. **Inspect every
case**: a host failure can mask an assertion failure in the process exit code.

| Exit | What to look for in `results` | Action |
| --- | --- | --- |
| 0 | All cases `pass` | Accept the requested checks. |
| 1 | `fail` or `invalid_audio` | Find failed assertions by channel and metric. Report non-finite samples separately. |
| 2 | `environment_error` or `unavailable` | Check setup or missing readings. A build without hosting reports `no_host`. |
| 3 | `execution_error` | Investigate the host or plugin, for example `host_failure` during processing. |

If you also save artifacts, check `artifacts.error` separately. A write
failure raises the exit code to 3 even if all assertions passed.

For curves, read the optional `artifacts.plots` array. Each entry links one
case to its [SVG](/guides/curves/#save-an-svg), for example
`{"case_index":1,"svg":"case-1-response.svg"}`. Resolve `svg` relative to
the requested directory. Case 1 means the first suite result or the entire
`measure` run. A [numbered failure](/guides/test/#trace-a-failed-marker)
identifies a point in that case, counting from 1 in **report order**. Never
reconstruct measurements from pixels. If no plot was saved, the field is absent.

Try this [jq](https://jqlang.org/) filter without a plugin on the checked-in
[deliberate failure](/guides/test/#see-a-failure-without-changing-the-plugin).
Replace the input with `examples/gain-pass.json` or your `report.json` to
compare outcomes:

```sh
jq 'if .version != 1 then error("unknown report version")
    else {exit_code, error: .error.kind, artifact_error: .artifacts.error.kind,
      readings: [.results[]? | .test_id as $id | (.points // [.])[] |
        {test_id: $id, status, error: .observation.error.kind,
         failed: [.assertions[] | select(.status == "fail") |
           {channel, metric, actual, expected, signed_error}]}]}
    end' examples/gain-fail.json
```

`known-gain` has two failed `gain_db` assertions with `signed_error` near
**+1 dB** (actual minus target). `quiet-output` still passes. In contrast,
when setup or hosting fails, `observation.error.kind` identifies the problem
and the affected assertions are `not_run`. An empty `failed` array alone
never proves success. Treat missing or invalid JSON as an integration failure;
return the saved `rc` to CI after processing a valid report.
