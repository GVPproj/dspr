---
name: dspr-release
description: Rehearse a local optimized dspr install and verify the embedded helper, fixtures, evidence and documentation on Apple Silicon macOS. Not permission to publish, sign for distribution, tag or push.
---

# Rehearse a local install

Follow [the issue workflow](../../../docs/agents/issue-tracker.md). Work from the
repository root in one shell. Record the revision and any local changes, OS,
CPU, tool versions, commands and results in Linear, not a public release log.
Stop on an unexpected exit. No private plugins, installed plugin scan, DAW,
network service or machine-wide install is part of the rehearsal.

## Check the candidate

Require Apple Silicon macOS 15+, native stable Rust and Xcode Command Line
Tools. Run both portable Rust and native VST3/AU checks on the **same macOS
candidate**. A missing, stale or skipped macOS check is a gap.

Windows and Linux verification and hosting work are on hold. Record both as
**deferred**, not passed. Neither gates the macOS rehearsal. When work resumes,
check the [portable CI jobs](../../../.github/workflows/ci.yml) for the same
revision. Portable tests alone don't verify native plugin hosting.

```sh
git status --short --branch
git rev-parse HEAD
uname -sm; sw_vers; rustc -Vv; cargo -V; clang --version
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --no-default-features
cargo run --locked --example reference_tone
cargo run --locked -- --help
cargo clippy --locked --features hosting --all-targets -- -D warnings
cargo test --locked --features hosting
scripts/build-fixtures.sh
cargo build --locked --features hosting --bin dspr --example host_smoke
cargo test --locked --features hosting --test native_cli -- --ignored
```

Compare the quick start with the [reference tone guide](../../../docs/site/src/content/docs/guides/peak-rms-gain.md).
Require nonzero native test counts, **both** formats and no failures.
The ignored install check below is separate from these native checks.

## Build and stage

Use a fresh temporary root **outside** the checkout. Keep the absolute path
for cleanup. Don't reuse a prefix, change startup files or install globally.

```sh
work=$(mktemp -d) || exit 1
work=$(cd "$work" && pwd -P) || exit 1
prefix="$work/install"
mkdir -p "$prefix/bin" "$work/fixtures" "$work/changed" "$work/examples"
CARGO_PROFILE_RELEASE_STRIP=none MACOSX_DEPLOYMENT_TARGET=15.0 \
  cargo build --locked --release --features hosting --bin dspr --target-dir "$work/build"
install -m 755 "$work/build/release/dspr" "$prefix/bin/dspr"
cmp "$work/build/release/dspr" "$prefix/bin/dspr"
file "$prefix/bin/dspr"
otool -l "$prefix/bin/dspr" | grep -A6 LC_BUILD_VERSION
shasum -a 256 "$prefix/bin/dspr"
mv "$work/build" "$work/unused-build"
cargo tree --locked --features hosting -e normal --prefix none -f '{p} {l}' | sort -u
```

Keep release optimization on. Disabling symbol stripping avoids a `mis-aligned
LINKEDIT string pool` error loading Rust proc macros on macOS 27 with the
Apple clang 21 toolchain.

Confirm a native arm64 executable, `minos 15.0`, and matching `plughost` and
`plughost-helper` versions in the locked tree. The helper is **the same
executable**, launched via `current_exe()` in `src/host/macos.rs`; there is no
second helper to copy. Record the versions and license notices. The fixtures
are built from the SHA-256-verified plughost source in `scripts/build-fixtures.sh`
with `fixtures.patch` and `regression.patch`, signed ad hoc for local testing.
Retain `LICENSE-MIT` with fixtures used under MIT. Record the
[upstream helper notice requirements](https://github.com/emulette/plughost/tree/v0.4.2#license):
any distribution must also cover the MIT VST3 SDK and CLAP headers and all
linked Rust dependencies. A Cargo license listing isn't a notice bundle.

```sh
cp examples/regression.yaml examples/response.yaml examples/transfer.yaml "$work/examples/"
cp -R target/fixtures/lowpass target/fixtures/compressor target/fixtures/LICENSE-MIT "$work/fixtures/"
scripts/build-fixtures.sh --regression good "$work"
cp -R "$work/regression/plughost-test-delay.vst3" "$work/regression/plughost-test-au.component" "$work/fixtures/"
scripts/build-fixtures.sh --regression faulty "$work"
cp -R "$work/regression/plughost-test-delay.vst3" "$work/regression/plughost-test-au.component" "$work/regression/LICENSE-MIT" "$work/changed/"
```

## Check the installed interface

Check the generated web pages without rewriting them. Generate and check the
offline reference under the same prefix as the executable.

```sh
cargo run --locked --no-default-features --example cli_reference -- --check
cargo run --locked --no-default-features --example offline_reference -- --prefix "$prefix"
cargo run --locked --no-default-features --example offline_reference -- --prefix "$prefix" --check
(
  cd "$work" || exit 1
  export PATH="$prefix/bin:/usr/bin:/bin:/usr/sbin:/sbin"
  test "$(command -v dspr)" = "$prefix/bin/dspr" || exit 1
  if command -v node; then exit 1; fi
  dspr --version
  dspr --help
  dspr help measure tone
  MANPAGER=cat man -M "$prefix/share/man" 1 dspr-measure-tone | col -b
  bash --noprofile --norc -c 'source "$1/share/bash-completion/completions/dspr" && complete -p dspr' _ "$prefix"
  zsh -f -c 'fpath=("$1/share/zsh/site-functions" $fpath); autoload -Uz compinit; compinit -D; print -r -- "${_comps[dspr]}"' _ "$prefix"
)
DSPR_REHEARSAL="$work" cargo test --locked --test installed -- --ignored --nocapture
```

Compare the usage, `--frequency-hz` and 1000 Hz default with the web and man
pages. Expect `_dspr` in both shells; [try completion](../../../docs/site/src/content/docs/guides/offline-reference.md#check-a-command-and-an-option)
for `mea` and `--freq`. Confirm the install test actually ran. It starts
in a new directory with a clean environment, uses only the absolute installed
CLI and staged inputs, and validates JSON against the local schemas. Require
scan, inspect, tone, silence, both −6 dB suites and both SVG curves to pass.
Only the deliberately changed builds should exit 1: +1 dB on both channels,
silence still passing, with report, settings and the failing stereo WAV pair.
Inspect the evidence under `$work/run`. Never adjust the expectations.

## Check the site separately and clean up

With Node 24 back on the normal PATH, run `(cd docs/site && npm ci && npm run check)`.
Record macOS portable tests, native checks, installed build and docs separately.
Keep missing macOS evidence open. No publication or tags.
After recording results, remove **only** the temporary root created above,
including staged plugins, install, build and evidence. Leave shared Cargo
outputs and fixtures alone.

```sh
rm -r -- "${work:?}"
unset work prefix
```
