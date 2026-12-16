---
title: Build locally
---

## Rust

Install [stable Rust and Cargo](https://rustup.rs/). From the repository root:

```sh
cargo build
cargo test
cargo run -- --help
cargo run --example reference_tone
```

The example prints the input levels and two sets of output levels. You don't
need Node.js, a plugin, or an audio device for these commands.

## Platform support

Current builds and release checks target **Apple Silicon macOS 15+**. To
[scan and inspect effects](/guides/scan-inspect/), build with
`cargo build --features hosting` for VST3 and Audio Unit support.

Windows and Linux verification and native plugin hosting are on hold. The
portable Rust tests don't load plugins, so passing them doesn't establish
hosting support on either platform.

## Refresh the CLI reference

Edit command help in the Rust clap definitions, not in the generated
[CLI reference](/reference/dspr/). From the repository root, regenerate the
pages and check them the same way as documentation CI:

```sh
cargo run --locked --no-default-features --example cli_reference
cargo run --locked --no-default-features --example cli_reference -- --check
```

The first command updates `docs/site/src/content/docs/reference/`. The second
fails on missing, changed or obsolete pages without writing them. Both use
`examples/commands/mod.rs` to build the command tree in memory. Neither runs
dspr, loads a plugin, starts a helper or needs Node.js.

To use that same command tree offline, [generate and install man pages and
Bash or Zsh completions](/guides/offline-reference/) under a temporary prefix.

## Refresh the recipe samples

The [filter and compressor recipes](/guides/curve-recipes/) use checked-in
artifacts, not live plugins. On any platform, run
`cargo test --locked --no-default-features --test recipes` to check the
YAML excerpts, JSON schemas, settings and SVG points against the reports.

To refresh, run both passing recipe commands in a fresh `$out` on a supported
Mac. Run the [native checks](/guides/native-fixtures/#run-all-native-checks)
to verify the plots, assertions and deliberate failures. **Don't update the
YAML or widen limits to match a new run.** Investigate any unexpected change.

From the repository root, strip only the checkout prefix with `jq`:

```sh
for curve in response transfer; do
  dir="$out/$curve"
  jq --arg root "$(pwd -P)/" '.results[].points[].observation.plugin.bundle |= ltrimstr($root)' \
    "$dir/report.json" > "$dir/public-report.json"
  jq --arg root "$(pwd -P)/" '.points[].plugin.bundle |= ltrimstr($root)' \
    "$dir/settings.json" > "$dir/public-settings.json"
done
```

Review both `public-*.json` files and the SVG in each directory. Bundle
paths should start at `target/fixtures/`. Check for private paths, compare
the unrounded gains and windows, and account for any changes to the build
fingerprints. Only then replace the samples and review the diff:

```sh
for curve in response transfer; do
  dir="$out/$curve"
  dest="docs/site/public/recipes/$curve"
  cp "$dir/public-report.json" "$dest/report.json"
  cp "$dir/public-settings.json" "$dest/settings.json"
  cp "$dir/case-1-$curve.svg" "$dest/"
done
git diff -- docs/site/public/recipes
cargo test --locked --no-default-features --test recipes
```

## Preview and verify the docs

For the Astro Starlight site, use Node.js 24 and npm. From the repository root:

```sh
cd docs/site
npm ci
npm run check
npm run preview
```

Open the URL printed by the preview server to start at the introduction.
`npm ci` installs the locked dependencies. `npm run check` builds the site,
checks internal links, and runs the Rust example to compare its readings with
the guide. CI runs the same check.

In `docs/site`, use `npm run dev` for live editing or `npm run build` to build
`dist/` and check links without running Rust.
