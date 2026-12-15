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
