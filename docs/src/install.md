# Install dspr

You need an Apple Silicon Mac running macOS 15 or later. Choose a download
or build from source. Neither requires `sudo`.

## From a download

For version 0.1.0, save these two files from the **same**
[GitHub release](https://github.com/GVPproj/dspr/releases) in an empty folder:

- `dspr-0.1.0-macos-arm64.tar.gz`
- `SHA256SUMS`

In Terminal, go to that folder and check the archive **before extracting**:

```sh
shasum -a 256 -c SHA256SUMS
```

Continue only if the command succeeds and the only line is
`dspr-0.1.0-macos-arm64.tar.gz: OK`. Otherwise stop and download both files
again. A match checks the contents, not the publisher’s identity.

```sh
tar -xzf dspr-0.1.0-macos-arm64.tar.gz
cd dspr-0.1.0-macos-arm64
./bin/dspr --version
```

Expect `dspr 0.1.0`. **This build isn’t notarized.** If macOS blocks it,
leave Gatekeeper enabled and build from trusted source instead.

To use `dspr` from any folder in this Terminal session:

```sh
export PATH="$PWD/bin:$PATH"
dspr --help
```

For offline help, run `man -M "$PWD/share/man" 1 dspr` from the extracted
folder. Bash and Zsh completions are under `share/` too.

## From source

Install [stable Rust](https://rustup.rs/) and Xcode Command Line Tools.
From the root of a trusted copy of the [source](https://github.com/GVPproj/dspr):

```sh
cargo build --locked --features hosting --bin dspr
export PATH="$PWD/target/debug:$PATH"
dspr --help
```

Keep `--features hosting` to load plugins.

## Find an effect

`dspr scan` lists candidates without loading them. Only inspect, measure
or test plugins you trust. The helper runs plugin code and isn’t a sandbox.

## Remove the download

Save any reports elsewhere, leave the extracted folder and move only
`dspr-0.1.0-macos-arm64/` to the Trash. You can discard the archive and
checksum too. Leave your plugin folders alone.
