# Render a WAV

Use `dspr render` to listen to a trusted effect or open its output in another analyzer.
Choose a **new file** with `--output`. The plugin runs in a helper, not a sandbox.

```sh
dspr render ./Filter.vst3 dry.wav --output wet.wav --json
```

The parent directory must exist and support hard links. An existing file, directory
or symlink at the destination is an error, even if it points to the input. Choose
another name to run again. `render` doesn't accept `--artifacts`: diagnostic WAVs
from `measure` can contain invalid samples and aren't for listening.

## Listen to a known gain change

After [building the example plugins](gain.md#try-the-example-plugins), make a
one-second stereo A at 440 Hz. Start with your playback volume low. The second
file should sound quieter, with the same pitch and duration.

```sh
out=$(mktemp -d)
python3 - "$out/dry.wav" <<'PY'
import math, struct, sys, wave
with wave.open(sys.argv[1], "wb") as w:
    w.setparams((2, 2, 48000, 0, "NONE", ""))
    for i in range(48000):
        x = round(4096 * math.sin(2 * math.pi * 440 * i / 48000))
        w.writeframesraw(struct.pack("<hh", x, x))
PY
dspr render target/fixtures/delay37/plughost-test-delay.vst3 "$out/dry.wav" \
  --set-normalized Gain=0.5 --output "$out/wet.wav" --json &&
  afplay "$out/dry.wav" && afplay "$out/wet.wav"
```

For this fixture, each output sample is half the decoded input (about −6.02 dB).
The output still has 48,000 frames. Other plugins can map the same normalized
position differently. Use `dspr inspect` to find controls and `--class-id` to
select one effect in a multi-effect bundle.

## Step a control during playback

Use the stereo WAV above. Start muted, pass both channels unchanged for
half a second, then mute again. Use a fresh output path:

```sh
dspr render target/fixtures/pre-gain37/plughost-test-delay.vst3 "$out/dry.wav" \
  --block-frames 480 --set-normalized Gain=0 \
  --at 12000 'Gain=100 units' --at 36000 normalized:Gain=0 \
  --output "$out/step.wav" --json > "$out/step.json"
jq '.schedule[] | {requested_frame, dispatched_frame, id, setting, readback}' "$out/step.json"
```

At 48 kHz, expect the original samples in **[12000, 36000)** and zeros
elsewhere. This fixture applies gain **before** its 37-frame delay. Try
`delay37` with a new output path: it applies gain **after** the delay, so
the same dispatches pass **[11963, 35963)** in the compensated file.
Neither render resets the delay line. An effect can also smooth or ignore
a change. Measure the output rather than inferring timing from readback.

- Repeat `--at FRAME EDIT` for discrete steps, not ramps. Use an inspected
  automatable control with `NAME=TEXT`, `id:ID=TEXT` or a `normalized:`
  prefix for a position in [0, 1]. Initial settings apply before frame zero.
  The entire schedule resolves against that configured instance before audio.
- Count from the first WAV frame, including any pre-roll. Each frame must
  be a multiple of `--block-frames` and strictly less than the file length.
  A partial last block can receive a change at its start. Nothing is rounded
  to a nearby block or scheduled in the latency flush.
- Steps run in frame order. Different controls at one frame are sent together
  in command order. Two changes to the same ID at one frame are invalid,
  even through different selectors. Unsupported targets and bad plans exit 2.

## What gets saved

- Use the [same input subset as measure](measure.md#measure-a-local-wav): a
  regular RIFF/WAVE file with only `fmt ` and `data`, signed PCM16 (divided by
  32768) or finite IEEE float32. `--sample-rate-hz` and `--layout` must match
  the file. The effect must support that rate (8000–384000 Hz) and layout.
- The new WAV stores **IEEE float32** at that rate, mono or interleaved left
  then right. No resampling, mixing, normalization or clipping. Finite values
  above full scale survive; your playback device may clip them.
- A fresh instance processes all **N** frames once, then **L** zeros for the
  declared latency. N + L must fit in 2,880,000 frames. The file contains raw
  output frames **[L, L + N)**. Undeclared delay stays in the file. There’s no
  settling trim or extra tail: `render` accepts neither `--settle-ms` nor
  `--measure-ms`. To hear a longer decay, include silence at the end of the input.

## Check the result

On exit 0 the [v1 JSON report](render-v1.schema.json) identifies the plugin
class and binary, editable `parameters` and effective positions, `settings`,
`measurement` (always `[0, N)`) and `latency_frames`. `source` and `output` each
record `frames`, format, SHA-256 of all file bytes (`file_sha256`) and SHA-256
of all decoded interleaved little-endian float32 samples (`sample_sha256`). Check
rate and layout too: the sample hash doesn't cover the header. `destination` is
the path you supplied.

dspr reads the staged file back and checks the sample bits against the render
before publishing it. NaN or infinity anywhere in the input or
raw output, even the discarded prefix, fails (exit 1). Invalid requests, an
existing destination or unexpected control changes at block boundaries fail
with exit 2. Even a small drift from a verified position counts, whether
or not the display changes.

With steps, `parameters` describes the initial state. Each `schedule` entry
records the resolved setting, the requested and dispatched input frames,
and `readback` at the end of the dispatch block. A null display is not a
missing position. A missing or mismatched position fails verification;
check `first_mismatch` for a later drift, even if another event restores
the control. Helper and write failures exit 3.

On failure `--json` reports `error` instead of a saved output. If both a
control and the audio fail, exit 2 takes precedence, but `first_non_finite`
still identifies the channel and raw frame. Don't play a pre-existing file
after an error.
