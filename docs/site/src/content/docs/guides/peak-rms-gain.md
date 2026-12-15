---
title: Peak, RMS, and gain
sidebar:
  order: 1
---

With stable Rust installed, run this from the repository root:

```sh
cargo run --example reference_tone
```

The example generates one second of a 1 kHz sine at 48 kHz, starting at zero
phase. It measures all 48,000 samples of the input and each output. No plugin
is loaded.

The reference values below are rounded to two decimal places. Compare each
full-precision reading from the example directly with its reference value,
allowing **±0.01 dB**:

```text
Input:  -18.00 dBFS peak, -21.01 dBFS RMS
Output: -18.00 dBFS peak, -21.01 dBFS RMS, 0.00 dB RMS gain
Output: -24.00 dBFS peak, -27.01 dBFS RMS, -6.00 dB RMS gain
```

Don't round the readings before comparing them. For example, −6.014 dB is
outside the tolerance for −6.00 dB, even though it rounds to −6.01 dB.

## Why is RMS lower than peak?

Peak is the largest absolute sample. RMS is the square root of the mean of the
squared samples. Both use a sample magnitude of 1 as full scale (0 dBFS).

The window covers 1,000 complete cycles, with samples at both extrema. A sine's
RMS amplitude is its peak divided by √2. In decibels, `20 log10(1/√2) ≈ −3.01 dB`,
so a −18 dBFS peak gives about −21.01 dBFS RMS.

## Check the gain

Subtract input RMS from output RMS in dBFS. The first output is unchanged
(unity gain, 0 dB). For the second, `−27.01 − (−21.01) = −6.00 dB`.
Peak drops by the same amount because the gain is constant.

Halving every sample gives −6.02 dB, outside the tolerance. For −6 dB, the
multiplier is `10^(−6/20)`, about 0.5012.
