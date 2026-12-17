# Recover an impulse and read group delay

Two effects can have the same gain at every frequency but return the audio
at different times. Send a swept sine through both. Look for a shift in
the recovered impulse and a slope in the phase plot.

[Build the example plugins](gain.md#try-the-example-plugins). From the
repository root, compare the two delays and a low-pass filter:

```sh
out=$(mktemp -d)
for build in delay37 hidden37 lowpass; do
  plugin=target/fixtures/$build/plughost-test-delay.vst3
  dspr measure "$plugin" sweep --law log --settle-ms 0 --measure-ms 20 \
    --from-hz 375 --to-hz 18000 --fade-frames 8 --tail-frames 128 \
    --block-frames 127 --artifacts "$out/$build" --json > "$out/$build.json" || break
  jq '.latency_frames, .sweep.valid_bands_hz, (.sweep.outputs[] |
      {channel, unavailable, peak_frame, readings: [.response[] |
      select(.frequency_hz == 2250)]})' "$out/$build.json"
done
open "$out/hidden37/case-1-sweep.svg"
```

At 48 kHz, the measurement covers frames `[0, 960)`: 832 sweep frames
and 128 zeros. Both channels gave these results at 2250 Hz:

| Build | Declared frames | Peak lag (frames) | Gain (dB) | Phase (rad) | Group delay (ms) |
| --- | ---: | ---: | ---: | ---: | ---: |
| delay37 | 37 | 0 | 0 | 0 | 0 |
| hidden37 | 0 | 37 | 0 | −10.8974 | 0.770833 |
| lowpass | 0 | 1 | −3.0823 | −0.6569 | 0.025443 |

[Open the hidden delay plot](recipes/sweep/case-1-sweep.svg). The phase
falls steadily; the group delay is flat at **37 / 48000 seconds**. Both
fixtures delay by 37 frames, but only `delay37` tells the host. dspr removes
declared latency **once**, before analysis. Don’t shift the peak to zero.

## Why the peak isn't 1

The signed `impulse` array starts at lag zero, the first sweep frame
(`origin_frame`), after any silent settling. Its last index is `tail_frames`.
`peak_frame` is the lag of the largest magnitude, not necessarily the first
arrival. For these delays the peak is **+0.735352**, not +1. The inverse
keeps only 753 positive-frequency bins and their mirror images out of
2048: 2 × 753 / 2048 ≈ 0.735352. Even a perfect delay has sidelobes.
Compare with a [direct impulse](impulse.md) restricted to the same band,
not a full-band spike. The filter's peak lag need not equal its delay at
any particular frequency.

Without `--json`, the CLI shows samples near the peak, then summarizes the
whole trace in up to eight lag ranges. Each row gives the signed minimum
and maximum and the exact lag of each. Range endpoints are inclusive.
Use JSON for every sample.

- `--law linear` changes Hz at a constant rate; `log` spends equal time
  per octave. Phase starts at zero and integrates the instantaneous
  frequency from the first sample to the last. The peak setting precedes
  the raised-cosine fades. Each fade spans one frame to ¼ of the sweep.
- Keep the total window within 65536 frames, including at least 32 tail
  frames. The sweep needs at least 256 frames and ten cycles. Its span in
  Hz times `(sweep_frames − 1) / sample_rate_hz` must be at least eight.
- dspr transforms the matched input and output (`X`, `Y`), padding both
  with zeros to twice the next power of two at or above the window length.
  It multiplies `Y` by `conj(X) / (|X|² + λ)`, then scales the inverse FFT
  by `1 / fft_length`. There’s no inverse-filter delay. The regularizer
  `λ` is −120 dB by default relative to the largest input bin power.
- `valid_bands_hz` lists contiguous excited bin centers, endpoints included.
  Outside the sweep or more than 40 dB below peak input power, the inverse
  has zero weight. A weak bin is not evidence of filter attenuation.
- `truncated_tail` withholds the whole channel if any of its last 32 output
  samples exceeds −80 dB relative to its peak. A long fade can make those
  samples quiet even when the response arrives too late. dspr also checks
  the reconstructed nonnegative lags **before** cropping: if the strongest
  sample lands beyond `tail_frames`, it rejects the trace rather than
  reporting an earlier sidelobe.
- Try `--tail-frames 32` on `hidden37` above. Both channels are truncated:
  expect exit **2** (`unavailable_sweep`) with diagnostic JSON and, if
  requested, a plot. This also applies if excitation is too weak to
  reconstruct any channel. Non-finite audio still exits **1**. For more
  tail, increase both the tail and total duration to keep the same sweep.
  A quiet end cannot exclude a later echo. Padding cannot recover missing audio.

This assumes a **linear, time-invariant** effect. Harmonics from a nonlinear
effect can land at frequencies the sweep visits elsewhere, creating apparent
taps or a misleading phase slope. Repeat at a lower level and compare with
a direct impulse before interpreting those features.

## Read phase and group delay

For a sweep use `sweep.outputs[].response`; for [noise](noise.md) use
`spectrum.outputs[].response`. Match `frequency_hz`, not the array index.
Here 2250 Hz is sweep bin 96, but noise bin 225 in the handbook’s 10 Hz
grid. With that pink noise the same filter gave −0.6569 rad and
**0.025273 ms** at 2250 Hz. The two estimates need not match exactly: noise averages
windowed segments, and differentiation amplifies small phase errors.
[Stepped gain](curves.md) alone supplies no phase.

`phase_rad` is output phase relative to input, using a negative-exponent
FFT. A pure delay gives a negative slope. Each reliable region starts with
the principal angle and unwraps separately. Don't compare absolute turns
across a gap. Group delay is **−dφ/dω**, with ω = 2πf in rad/s. dspr takes
the phase difference between the next and previous bins, divides by
−4π times the bin spacing in Hz and applies no smoothing. Multiply
`group_delay_seconds` by 1000 for the plot’s milliseconds.

Check `unavailable` first, then `timing_unavailable`:

- `no_transfer`: no usable complex estimate, for example low noise coherence.
- `below_gain_floor`: gain below −80 dB makes phase unreliable near a null.
- `ambiguous_step`: both sides of a principal phase step of π/2 or more
  are excluded. Whole turns between bins can be invisible. Check a finer
  grid (longer sweep or larger noise FFT with enough segments) if in doubt.
- `derivative_edge`: phase is available, but a neighbor is missing or outside
  the region. No one-sided estimate or line bridges the gap.
- `uncertain_delay`: phase is available, but at least one of the three
  [noise bins](noise.md#when-a-bin-is-missing) falls below the stricter
  coherence threshold for the derivative.

A completed measurement can have gaps. A null delay is **not** zero seconds.
