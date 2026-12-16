---
name: dspr-implement
description: Change dspr code, tests or docs. Not for analyzing plugins.
---

# Implement a change

Inspect the checkout. State the observable change and how to verify it. For [ticket work](../../../docs/agents/issue-tracker.md), choose unblocked work, confirm ambiguous scope and move to In Progress only when implementing.

## Verify

- Reproduce the failure or establish a known answer. Test the caller's interface, including failure. For DSP, specify stimulus, units, window and tolerance. Never relax expectations to pass.
- Isolate platform code in the host adapter. Use synthetic buffers and redistributable native fixtures. No DAW or private plugins required.
- Run focused tests, then relevant formatting, lint and feature-matrix checks. Exercise changed commands, including help, text, JSON, diagnostics and exit codes. Report skips separately.

## Keep in sync

- CLI: edit clap definitions. The handbook, man pages and completions use the same tree. Never hand-edit generated output.
- Contracts: update schemas, examples and consumer tests together.
- Workflows: edit `docs/src/`. Include real examples, explain the result and flag pitfalls. Keep readings out of the README. Run `cargo xtask docs check` ([setup](../../../docs/contributing.md#documentation)) and check affected `skills/` against the build.
- Internals: document changed assumptions in Rustdoc or contributor skills, not user guides.

Check acceptance criteria. Report results and gaps. Comment on tickets and move ready work to In Review, not Done. Don't commit, publish or release without approval.
