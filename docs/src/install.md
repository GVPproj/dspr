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

`dspr scan` lists candidates without loading them. Only load
plugins you trust. The helper runs plugin code and isn’t a sandbox.

### Give a trusted plugin more time to start

If inspection or loading times out while you’re answering a prompt, allow
up to 30 seconds without progress:

```sh
dspr inspect ./build/Filter.vst3 --startup-timeout-ms 30000
dspr measure ./build/Filter.vst3 tone --startup-timeout-ms 30000 --json
```

Answer any license prompt yourself. dspr doesn’t respond to it or retry a
failed load. The option accepts 1–300000 whole milliseconds (default 2000)
and limits each stall during native inspection and each fresh instance’s
load, not the whole command. This includes bus and parameter queries and
layout preparation in `inspect`. A grid or comparison can start many helpers.

Without the option, loading counts toward the five-second render deadline.
With it, that deadline starts after loading and still covers preparation,
processing and shutdown. During a render, a stalled control call or audio
block still gets only two seconds. Increasing the startup limit won’t fix
a stalled render.

Helper startup failures name the stage and elapsed time in milliseconds.
A timeout exits 3 with `helper_timeout`. An unsupported effect still exits 2.

## Remove the download

Save any reports elsewhere, leave the extracted folder and move only
`dspr-0.1.0-macos-arm64/` to the Trash. You can discard the archive and
checksum too. Leave your plugin folders alone.
