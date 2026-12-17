# Contributing to dspr

Develop against `main`. Run the checks relevant to your change with
[stable Rust](https://rustup.rs/). These need no plugins or audio device:

```sh
cargo xtask lint
cargo test --locked --no-default-features
cargo run --locked --example reference_tone
```

Use the [native smoke test](#native-smoke-test) for hosting changes and
[check the handbook](#documentation) for docs. Routine changes don’t need a release.

## Occasional snapshots

When there’s a version worth sharing, run `cargo xtask package` from clean
`main` on Apple Silicon. It runs the [release checks](../.agents/skills/dspr-release/SKILL.md)
and keeps the tested archive and `SHA256SUMS` in `target/dist-<version>/`.
No second rehearsal or separate tickets per step. With one approval for the
revision and assets, a maintainer can publish those files as a GitHub Release.
Check the public download against the retained checksum.

## Native smoke test

Use Apple Silicon macOS 15+, native Rust and Xcode Command Line Tools.
Only load trusted plugins: helpers aren't sandboxes.

```sh
scripts/build-fixtures.sh
cargo build --locked --features hosting --bin dspr --example host_smoke
smoke=target/debug/examples/host_smoke
"$smoke" target/fixtures/plughost-test-delay.vst3
"$smoke" --json target/fixtures/plughost-test-au.component
"$smoke" --transition target/fixtures/delay37/plughost-test-delay.vst3
```

At 48 kHz, expect 0 then −6 dB (±0.01 dB) for both readback and each
channel’s RMS gain. The 1 kHz tone (−18 dBFS peak) uses frames `[0, 48000)`.
After latency compensation, the step must land at frame 511 on both channels;
gain uses `[1024, 48000)`.

Exit codes: **0** pass, **1** mismatch or non-finite output, **2** invalid or
unsupported request, **3** execution failure. `"$smoke" --json effect.clap`
exits 2 with:

```json
{"version":1,"error":{"kind":"unsupported_format","message":"expected a .vst3 or .component bundle"}}
```

### Waveshaper fixtures

`scripts/build-fixtures.sh` also builds three zero-latency stereo VST3s at
`target/fixtures/<mode>/plughost-test-delay.vst3`. They keep the delay fixture’s
class ID, title and parameters. Leave the defaults (Gain 1.0 normalized, Program
Unity) and use input peaks at or below −6 dBFS for headroom. Neither channel
is clipped or normalized.

| Mode | Output per input sample `x` |
| --- | --- |
| `cubic` | `x + x³` |
| `cubic-strong` | `x + 2x³` |
| `cubic-noise` | `x + x³` plus white noise, about 0.01 RMS (−40 dBFS) per channel |

The noise restarts on activation. SplitMix64 (seed 42) uses the frame and
channel index, so changing the block size doesn’t change the samples.

## Scan and inspect

`scan` reads metadata without loading the plugin. Inspect the multi-effect
fixture and select its second class (37 frames of latency):

```sh
bundle=target/fixtures/multi/plughost-test-delay.vst3
target/debug/dspr scan target/fixtures/multi --json
target/debug/dspr inspect "$bundle" --json
id=706C7567686F737444656C6179000102
target/debug/dspr inspect "$bundle" --class-id "$id"
target/debug/examples/host_smoke --class-id "$id" "$bundle"
```

Selector (ID 11) has five intervals and six `choices`:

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

## Native tests and gain regression

After the [smoke build](#native-smoke-test), run the full suite or just
the rebuild experiment:

```sh
cargo test --locked --features hosting --test native_cli -- --ignored
cargo test --locked --features hosting --test native_cli regression:: -- --ignored
```

To keep the evidence, run the same [suite](../examples/regression.yaml)
against each build in one shell:

```sh
evidence=$(mktemp -d)
for phase in baseline faulty restored; do
  build=good
  if [ "$phase" = faulty ]; then build=faulty; fi
  scripts/build-fixtures.sh --regression "$build" || break
  for name in plughost-test-delay.vst3 plughost-test-au.component; do
    plugin=target/regression/$name
    shasum -a 256 "$plugin"/Contents/MacOS/*
    rc=0
    target/debug/dspr test examples/regression.yaml --plugin "$plugin" \
      --artifacts "$evidence/$phase-${plugin##*.}" || rc=$?
    echo "$phase $plugin: exit $rc"
  done
done
```

Match each report’s `binary_sha256` to the printed hash. The class ID and
−6 dB readback stay fixed, but both channels measure −6 → −5 → −6 dB over
`[24000, 48000)` (±0.01 dB; exits 0 → 1 → 0). Silence must still pass.

## Refresh recipe samples

Use the native build above and `jq`. All four suites must pass. Strip only the
checkout prefix:

```sh
out=$(mktemp -d)
for recipe in response transfer timing distortion; do
  dir="$out/$recipe"
  target/debug/dspr test "examples/$recipe.yaml" --artifacts "$dir" || break
  compact=
  case "$recipe" in timing|distortion) compact=-c ;; esac
  jq $compact --arg root "$(pwd -P)/" \
    '(.results[] | (.points[]?, .) | .observation.plugin.bundle | select(type == "string")) |= ltrimstr($root)' \
    "$dir/report.json" > "$dir/public-report.json" || break
  jq --arg root "$(pwd -P)/" '.points[].plugin.bundle |= ltrimstr($root)' \
    "$dir/settings.json" > "$dir/public-settings.json" || break
done
```

Before copying, review both `public-*.json` files and the SVGs in each
directory. Bundle paths must start with `target/fixtures/`. Check for private
paths, compare unrounded gains and windows, and explain changed fingerprints.
Never loosen the YAML limits to match a run.

```sh
for recipe in response transfer timing distortion; do
  dir="$out/$recipe"
  dest="docs/src/recipes/$recipe"
  cp "$dir/public-report.json" "$dest/report.json"
  cp "$dir/public-settings.json" "$dest/settings.json"
  cp "$dir"/case-*.svg "$dest/"
done
git diff -- docs/src/recipes
cargo test --locked --no-default-features --test recipes
```

## Offline reference

Edit the Rust clap definitions, not the generated command reference, man
pages or completions. Generate and check a temporary install:

```sh
prefix=$(mktemp -d)
cargo run --locked --no-default-features --example offline_reference -- --prefix "$prefix"
cargo run --locked --no-default-features --example offline_reference -- --prefix "$prefix" --check
cargo test --locked --no-default-features --test offline_reference
man -M "$prefix/share/man" 1 dspr-measure-tone
bash -n "$prefix/share/bash-completion/completions/dspr"
zsh -fn "$prefix/share/zsh/site-functions/_dspr"
```

## Documentation

Edit the [book](src/welcome.md) in `docs/src/`. Add chapters to
`SUMMARY.md`. Include suites from `examples/` instead of copying YAML.
The build reads the command tree directly; restart preview after Rust changes.

```sh
cargo install --locked --version 0.5.4 --root target/tools mdbook
cargo xtask docs
cargo xtask docs check
cargo xtask docs serve
```

`cargo xtask docs check` verifies the HTML and Markdown builds in
`target/docs/html/` and `target/docs/markdown/`. Preview at
`http://<tailscale-ip>:4530/` with Tailscale connected, or run
`DSPR_LOCAL=1 cargo xtask docs serve` for `http://127.0.0.1:4530/`. The public
site uses `/dspr/` and serves expanded `.md` chapters beside their `.html` pages.

**GitHub Pages:** To publish approved docs, run **Documentation** manually on
`main` with **Publish verified documentation** checked. Pushes and PRs only verify.
