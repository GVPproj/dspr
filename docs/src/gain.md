# Try it without a plugin

Start with a sine wave. We’ll measure it twice: once unchanged, then
turned down by 6 dB. Everything happens in memory.

With [Rust](https://rustup.rs/) installed, run this from the root of the
[dspr source](https://github.com/GVPproj/dspr):

```sh
cargo run --example reference_tone
```

Compare the full readings with these rounded values (allow **±0.01 dB**):

```text
Input:  -18.00 dBFS peak, -21.01 dBFS RMS
Output: -18.00 dBFS peak, -21.01 dBFS RMS, 0.00 dB RMS gain
Output: -24.00 dBFS peak, -27.01 dBFS RMS, -6.00 dB RMS gain
```

**Peak** is the largest sample magnitude. **RMS** measures level over time.
Both are relative to full scale (0 dBFS). Here we measure all 48,000 samples
of a one-second, 1 kHz sine. Its RMS is 3.01 dB below its peak because the
wave spends most of its time below the peaks.

For **gain**, compare RMS to RMS. The first output hasn’t changed. The
second is quieter: −27.01 − (−21.01) = **−6 dB**.
Halving every sample would give −6.02 dB, just outside our tolerance.

## Try the example plugins

For the hands-on examples, use an Apple Silicon Mac with macOS 15+, native
Rust and Xcode Command Line Tools. From a trusted dspr checkout:

```sh
scripts/build-fixtures.sh
cargo build --locked --features hosting --bin dspr
export PATH="$PWD/target/debug:$PATH"
```

Stay in that directory and shell. Nothing is installed system-wide.
[Measure the example delay](measure.md#change-one-control) or
[try a filter and compressor](curves.md).
