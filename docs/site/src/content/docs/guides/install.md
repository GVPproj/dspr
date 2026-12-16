---
title: Install dspr on Apple Silicon
sidebar:
  order: 0
---

**v0.1.0 is unreleased.** These instructions cover the planned download for
Apple Silicon Macs running macOS 15 or later. The CLI hosts VST3 and Audio
Unit (AU) effects without a DAW.

**The candidate is not notarized.** macOS Gatekeeper may block the downloaded
executable even if its checksum matches. If macOS blocks it, leave security
protections in place and use the source build below instead.

## Download and verify

Once v0.1.0 is published, save both files from the same
[dspr GitHub release](https://github.com/GVPproj/dspr/releases) in a new,
empty folder you own:

- `dspr-0.1.0-macos-arm64.tar.gz`
- `SHA256SUMS` — one SHA-256 entry for that archive

In Terminal, change to that folder and verify the archive **before extracting it**:

```sh
shasum -a 256 -c SHA256SUMS
```

Continue only if the command succeeds and prints just
`dspr-0.1.0-macos-arm64.tar.gz: OK`. If it fails or names a different file,
stop and download both files again from the official release. A match checks
that the archive agrees with the checksum, not who published it.

## Run without sudo

From the download folder, extract the archive once:

```sh
tar -xzf dspr-0.1.0-macos-arm64.tar.gz
```

The single top-level folder `dspr-0.1.0-macos-arm64/` contains:

- `bin/dspr` — the CLI and its built-in plugin helper
- `share/man/man1/` — man pages
- `share/bash-completion/completions/dspr` — Bash completion
- `share/zsh/site-functions/_dspr` — Zsh completion
- `LICENSE` (MIT), `THIRD-PARTY-NOTICES` and `COPYRIGHT-library.html` (Rust)
- `INSTALL.md` (this guide)

From the download folder, enter the extracted folder and check the CLI.
No system install or shell startup changes are needed.

```sh
cd dspr-0.1.0-macos-arm64
./bin/dspr --version
./bin/dspr --help
man -M "$PWD/share/man" 1 dspr
```

Expect version `0.1.0` and help listing `scan`, `inspect`, `measure` and `test`.
Use `./bin/dspr scan` to find candidates without loading them. Only inspect,
measure or test plugins you trust: the helper runs plugin code and is not a sandbox.

## Build from trusted source instead

With native stable Rust and Xcode Command Line Tools, run these commands at
the root of a trusted copy of the [dspr source](https://github.com/GVPproj/dspr):

```sh
cargo build --locked --features hosting --bin dspr
./target/debug/dspr --help
```

The `hosting` feature enables native VST3 and AU support.

## Remove the downloaded copy

Quit dspr and leave the extracted folder. Move any reports you want to keep
out of it, then move only `dspr-0.1.0-macos-arm64/` to the Trash in Finder.
You can also discard the downloaded archive and its `SHA256SUMS`. Leave your
plugin folders alone.
