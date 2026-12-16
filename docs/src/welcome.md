# What changed in the sound?

You turn a plugin down by 6 dB. After a rebuild it only turns down by 5 dB.
How do you catch that extra decibel?

**dspr** sends a signal through your audio effect and measures what comes
out. You don’t need a DAW, an audio device or a recording.

[Install dspr](install.md) on an Apple Silicon Mac running macOS 15 or later.
Then point it at a VST3 or Audio Unit effect you trust:

```sh
dspr measure ./build/MyPlugin.vst3 tone
```

Replace the path with your own `.vst3` or `.component` bundle.
Look for **gain** on each channel. A negative number means the tone got
quieter. Zero means its level stayed the same.

- [Measure a setting](measure.md) to see what a control actually does.
- [Save a test](test.md) to catch changes the next time you build.
- [Plot a curve](curves.md) to see which frequencies a filter cuts.

No plugin handy? [Try a sine wave from source](gain.md).
