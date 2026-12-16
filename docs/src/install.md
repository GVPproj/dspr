# Install dspr

You need an Apple Silicon Mac running macOS 15 or later. No `sudo` required.

## From source

Build from `main` for the latest changes. Install [stable Rust](https://rustup.rs/)
and Xcode Command Line Tools, then run:

```sh
git clone https://github.com/GVPproj/dspr.git
cd dspr
cargo build --locked --features hosting --bin dspr
export PATH="$PWD/target/debug:$PATH"
dspr --help
```

Already have a checkout? Start at `cargo build`. Keep `--features hosting`
to load plugins. The `PATH` change lasts for this terminal session.

## From a download

GitHub releases are occasional snapshots. **v0.1.0 isn’t notarized.** If
Gatekeeper blocks it, leave protections enabled and build from source instead.

Save both files from the [v0.1.0 release](https://github.com/GVPproj/dspr/releases/tag/v0.1.0)
in an empty folder:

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

Expect `dspr 0.1.0`.

To use `dspr` from any folder in this Terminal session:

```sh
export PATH="$PWD/bin:$PATH"
dspr --help
```

For offline help, run `man -M "$PWD/share/man" 1 dspr` from the extracted
folder. Bash and Zsh completions are under `share/` too.

## Find an effect

`dspr scan` lists candidates without loading them. Only inspect, measure
or test plugins you trust. The helper runs plugin code and isn’t a sandbox.

## Remove the download

Save any reports elsewhere, leave the extracted folder and move only
`dspr-0.1.0-macos-arm64/` to the Trash. You can discard the archive and
checksum too. Leave your plugin folders alone.
