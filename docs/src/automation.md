# Run dspr in CI

Run your [gain suite](test.md) against the build you just produced. Only run
trusted suites and plugins. Save the process status even under `set -e` so
you can publish evidence before failing the job.

```sh
out=$(mktemp -d)
rc=0
dspr test gain.yaml --plugin ./build/MyPlugin.vst3 --json \
  --artifacts "$out/evidence" > "$out/result.json" || rc=$?
```

Parse stdout as one JSON document. Keep stderr separate for plugin logs.
Treat missing or invalid JSON and unknown `version` values as integration
failures. After processing a valid report, return the saved status with
`exit "$rc"` in your CI script.

## Exit codes

| Code | Meaning | Test case status |
| --- | --- | --- |
| 0 | Query or measurement completed, or all checks passed | `pass` |
| 1 | Assertion failed or audio contained NaN or infinity | `fail`, `invalid_audio` |
| 2 | Invalid request, unsupported setup or unavailable reading | `environment_error`, `unavailable` |
| 3 | Execution failed, including a helper crash or timeout | `execution_error` |

The highest applicable code wins. Check `artifacts.error` separately: a write
failure raises the code to 3 even when every assertion passed.

## Find the failing check

1. Check top-level `error.kind` first. Malformed YAML gives `invalid_suite`
   instead of a case list.
2. Inspect every entry in `results`, including `points` for curves. Check
   `observation.error` before reading `assertions`. A `not_run` check didn’t
   pass. Never substitute zero for `null`.
3. Report `test_id`, channel, metric, `actual`, `expected` and `signed_error`.
   Include `transition` and `repetition` for compressor timing checks.
   For distortion, use the point’s `level_dbfs_peak` and any harmonic
   `order`. Read each assertion: `worst_error` is null because dB and
   percentage-point errors aren’t comparable. For a scored harmonic check,
   match `channel` and `order` in `observation.distortion` and verify the
   corresponding `dbfs_peak` or `dbc` equals `actual`. The schema checks
   resolved power on the channel, not equality across those arrays.
   Compare `observation.plugin.binary_sha256` and effective parameters across
   runs. A class ID alone can’t distinguish rebuilds.

Use a new or empty artifact directory. Resolve links relative to it. Plot and
WAV numbers start at one in report order, not failure order.

## Version 1 schemas

- [Scan and inspect](catalog-v1.schema.json)
- [Tone, WAV, silence, spectrum, noise, sweep, impulse, step, envelope, IMD and foldback](measure-v1.schema.json)
- [Response, transfer and distortion](curve-v1.schema.json)
- [Suite input](suite-v1.schema.json) and [test report](test-v1.schema.json)
- [Resolved settings](settings-v1.schema.json)
- [Host smoke example](host-smoke-v1.schema.json)

Validate parsed YAML, not its source text. Keep schemas together under their
original filenames so relative `$ref` links work offline. See the
[command reference](commands.md) for flags and defaults.
