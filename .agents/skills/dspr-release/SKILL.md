---
name: dspr-release
description: Verify a local dspr release on Apple Silicon macOS. Never publish.
---

# Local rehearsal

Use macOS 15+, native stable Rust with standard library notices, Xcode Command Line Tools, Expect and [mdBook](../../../docs/contributing.md#documentation). From the repo root choose one:

```sh
cargo xtask verify-release                 # fresh temporary archive
cargo xtask verify-release --dist "$dist" # existing trusted local package directory
```

To retain a new candidate, first run `cargo xtask package "$dist"` with a new directory. Verify that exact directory before proposing publication. A checksum doesn't authenticate a binary or prove which revision built it.

Stop on failure. Never skip checks, change expectations or use private plugins. Record the checkout and changes, platform, tools, hashes, test counts, fixture provenance, notices and gaps in [Linear](../../../docs/agents/issue-tracker.md). A dirty tree is rehearsal only. Browser Gatekeeper is untested; Windows/Linux are deferred.

After dependency changes, review `cargo xtask notices` against the locked hosting tree, [helper requirements](https://github.com/emulette/plughost/tree/v0.4.2#license) and upstream sources in `licenses/`. The MIT fixture builds use the verified plughost archive and both patches under `scripts/`.

No global install, distribution signing, tag, push, deployment or publication.
