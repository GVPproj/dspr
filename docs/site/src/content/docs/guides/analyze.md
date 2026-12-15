---
title: Analyze a plugin with an agent
---

Use `dspr-analyze` in your plugin project to check whether a control took the
requested value and how much the audio level changed. The agent uses the local
`dspr` CLI. It doesn't need a DAW or a dspr checkout.

## Install the skill locally

For live measurements you need Apple Silicon macOS 15+, a `dspr` executable
[built with hosting](/build/) and a trusted `.vst3` or `.component` effect.
Inspection and measurement run plugin code. The helper isn't a sandbox.

For an agent that discovers project skills in `.agents/skills/`, start in your
plugin project. This example assumes the executable is `../bin/dspr` and you
have a local copy of the [dspr-analyze folder](https://github.com/GVPproj/dspr/tree/main/skills/dspr-analyze)
at `../skills/dspr-analyze`.

```sh
mkdir -p .agents/skills
cp -R ../skills/dspr-analyze .agents/skills/
export PATH="$PWD/../bin:$PATH"
dspr --version
dspr --help
```

Start a new agent session here from the same shell so it inherits `PATH`.
If your agent doesn't discover skills, ask it to read
`.agents/skills/dspr-analyze/SKILL.md` first. If inspection returns `no_host`,
help can still work, but no plugin was measured. Supply a hosting-enabled
binary or ask the agent to interpret an existing JSON report instead.

## Ask for a tone measurement

Replace the path and control below with yours. If you don't know the controls,
ask for inspection only first. The example uses a local test effect.

> Use `dspr-analyze` on my trusted `./build/plughost-test-delay.vst3`.
> Set Gain to 25 units. At 1 kHz and −18 dBFS peak, how much does each channel
> change? Show the build, effective setting and commands. Separate the readings
> from possible explanations.

A steady sine with headroom is useful for gain. For an EQ, ask for a tone in
the band you care about. To check level dependence, repeat at a different
input level with the same controls and frequency.

## Check the agent's answer

You can repeat the check in the same shell:

```sh
fx=./build/plughost-test-delay.vst3
dspr inspect "$fx" --json
dspr measure tone --help
```

Match `bundle` and `format` to your build. Choose the intended entry in
`effects` and copy its `class_id`, not just its name. This one supports stereo
and has an editable Gain control (ID 0). Use your own class ID and units for
other builds.

```sh
id=706C7567686F737444656C6179000001
dspr measure "$fx" tone --class-id "$id" --set 'Gain=25 units' \
  --frequency-hz 1000 --level-dbfs-peak -18 --json
```

**Observed on the test build:** The report identifies `plughost test delay`
version `0.0.0`. Under `plugin`, check `bundle`, `class_id` and `binary_sha256`
to distinguish builds with the same name. For Gain, `setting.resolved_normalized`
and `effective_normalized` were both **0.5**. The plugin displayed `25.000 units`.

The 48 kHz stereo render measured frames `[24000, 48000)` after 500 ms of
settling. Expect these levels within 0.01 dB on this fixture:

| Channel | Input peak | Input RMS | Output RMS | Gain |
| --- | ---: | ---: | ---: | ---: |
| Left | −18.00 dBFS | −21.01 dBFS | −27.03 dBFS | −6.02 dB |
| Right | −18.00 dBFS | −21.01 dBFS | −27.03 dBFS | −6.02 dB |

**Interpretation:** Gain compares the two RMS levels, not peak to RMS.
Here, −27.03 − (−21.01) = −6.02 dB. The output RMS was half the input RMS
on both channels.
That's measured from audio, not inferred from “25 units” or the knob position.
It doesn't tell us how the effect behaves at other levels or frequencies.

## When a number isn't a verified setting

Try asking for one more decimal place than this plugin displays:

```sh
dspr measure "$fx" tone --class-id "$id" --set 'Gain=25.0001 units' \
  --frequency-hz 1000 --level-dbfs-peak -18 --json
echo "$?"  # 2
```

Inspection reported `parse_display: supported`. The plugin converted the text
to `0.5000009999989999`, but formatted that position as `25.000 units`.
dspr couldn't verify the request and returned `invalid_parameter`. Here's the
Gain entry from that failed report:

```json
{"id":0,"title":"Gain","effective_normalized":1.0,"display":"100.000 units"}
```

A useful answer calls out the ambiguity instead of rounding the request or
reusing the earlier −6.02 dB:

> I couldn't verify 25.0001 units. Gain still reads 100.000 units, and no
> audio was rendered. Did you mean 25.000 units?

For other failures, check
[readback and measurement errors](/guides/measure/#keep-the-evidence) even
when the report includes channels.
