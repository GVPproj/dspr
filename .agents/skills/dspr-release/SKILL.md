---
name: dspr-release
description: Prepare or verify an occasional local dspr snapshot on Apple Silicon macOS. Never publish.
---

# Local snapshots

Skip for routine development. On clean `main`, run `cargo xtask package` once.
It builds, checks docs and native fixtures, tests an isolated install and keeps
the archive and checksum in `target/dist-<version>/`. Pass a new directory to
choose another destination.

Requires macOS 15+, stable native Rust with standard library notices, Xcode
Command Line Tools, Expect and [mdBook](../../../docs/contributing.md#documentation).
Use `cargo xtask verify-release` for a disposable check or add `--dist DIR`
to recheck a trusted existing package.

Stop on failure. Dirty builds are rehearsals only. Use only the bundled fixture
scripts. After dependency changes, review `cargo xtask notices` against the locked
hosting tree, [helper requirements](https://github.com/emulette/plughost/tree/v0.4.2#license) and `licenses/`.

Report revision, archive hash and any gaps. Local checks don’t test browser
Gatekeeper. No global install, distribution signing, tag, push or publication.
