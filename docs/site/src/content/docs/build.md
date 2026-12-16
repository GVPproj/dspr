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
need Node.js, a plugin, or an audio device for these commands. Help works on
all build targets. To [scan and inspect effects](/guides/scan-inspect/), build
with `cargo build --features hosting` on Apple Silicon macOS 15+.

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
