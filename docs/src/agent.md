# Ask an agent to measure your plugin

Want to know whether a knob actually changed the audio? Try this prompt in
your plugin project. Substitute your control and units, or ask for inspection
only if you’re unsure. Only authorize a trusted build: even inspection runs
plugin code, and the helper isn’t a sandbox.

> Use dspr to inspect my trusted `./build/MyPlugin.vst3`. Set Gain to 25 units.
> At 1 kHz and −18 dBFS peak, how much does each channel change? Show the
> commands, build identity and effective setting. Ask before guessing at a
> class or control. Separate measurements from possible explanations.

## Give the agent access

[Install dspr](install.md) on Apple Silicon macOS 15+ and start the agent
from a shell with `dspr` on `PATH`. For reusable instructions, save
[dspr-analyze](https://github.com/GVPproj/dspr/blob/main/skills/dspr-analyze/SKILL.md)
or [dspr-compare](https://github.com/GVPproj/dspr/blob/main/skills/dspr-compare/SKILL.md)
as `.agents/skills/NAME/SKILL.md` in your project, replacing `NAME` with the
skill name. Ask the agent to read it if it doesn’t discover skills automatically.

If you see `no_host`, nothing was measured. You can give the agent a saved
JSON report instead. Ask it to label those readings as captured, not reproduced.

## Ask what changed between builds

With the [comparison fixtures and asymmetric WAV](compare.md#try-a-custom-signal),
substitute the path to your file:

> Use dspr-compare on my trusted `target/fixtures/zero/plughost-test-delay.vst3`
> (reference) and `target/fixtures/right-half/plughost-test-delay.vst3`
> (candidate). Run the default tone, then `/path/to/pulses.wav` in blocks
> of three frames. Before interpreting either result, verify both bundle
> paths, classes, binary hashes and effective controls. Match the two input
> sample fingerprints, frame counts and windows within each run. Which
> channel changed? Show gain and RMS deltas separately from residual RMS
> and signed DC. Explain the sign of the WAV residual. Don’t save audio.

## Ask for a filter regression

With the [example suite](noise.md#assert-two-bins-without-replaying-the-filter)
and trusted fixtures built, try:

> Run examples/noise.yaml on the low-pass fixture, then override the plugin
> with the flat delay. Keep both exit codes. Compare build hashes, Gain
> readback, seeds and stimulus fingerprints. Show the gain and coherence
> on each channel at 10 kHz, locate failures in JSON and cross-check the
> low-pass gain with stepped sines. Don't edit the limits.

To investigate [residual delay](sweep.md), try:

> Compare the delay37 and hidden37 fixtures with the same 375–18000 Hz
> log sweep. Show the usable band, declared latency, peak lag and group
> delay at 2250 Hz on each channel. Do the impulse and phase slope agree?
> Keep the two plots separate and don't shift the traces.

## Ask for a timing regression

With the [timing suite](dynamics.md) and both example builds, try:

> Run examples/timing.yaml on the timing and slow fixtures. Do the static
> gains match? Compare the detector windows and effective controls first.
> For each failure, show the channel, repetition, plateau gains, crossing
> times and signed error. Repeat the original experiment in fresh artifact
> directories. Do not change the limits or treat missing evidence as zero.

## Ask about distortion

Try the [distortion suite](distortion.md) with the three fixture builds:

> Compare cubic, cubic-strong and cubic-noise at −6.0206 dBFS peak. Match
> settings, windows, references and bands. Which checks fail on each channel?
> Show H3 in dBFS peak and dBc alongside THD and THD+N. If only the residual
> exceeds its limit, what else besides added noise could explain it?

For a [foldback check](lines.md), try:

> Send a 10 kHz sine at −6.0206 dBFS peak through the cubic fixture at
> 48 and 96 kHz. Use a 100 ms measurement and predict through H3. Compare
> the actual input and output bins on each channel. What supports a
> foldback explanation, and what can't a frequency match tell us?

## Check the answer

Match the resolved bundle, format, class ID, plugin version and `binary_sha256`
to your build. Look for the requested setting **and** its readback.

For example, the test delay displayed `25.000 units`. The resolved and
effective positions were both **0.5**. At 48 kHz stereo over frames
`[24000, 48000)`, left and right each measured −21.01 dBFS RMS in and
−27.03 dBFS RMS out. That’s **−6.02 dB** at this frequency and level.
The audio establishes that result, not the label.

**Don’t accept a rounded guess.** The same plugin parsed `25.0001 units`
but formatted it as `25.000 units`. dspr returned `invalid_parameter`;
Gain still read `100.000 units`. No audio was rendered. The agent should ask
“Did you mean 25.000 units?” rather than reuse the earlier reading.
