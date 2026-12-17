# Build an audio measurement lab in your terminal

Send a 1 kHz tone through an effect you trust. **dspr** measures the change
in level on each channel. Try 10 kHz at the same input level and compare.
You don’t need a DAW, an audio device or a recording.

[Install dspr](install.md) on an Apple Silicon Mac running macOS 15 or later.
No plugin handy? [Try the sine wave example](gain.md).

Replace `./path/to/YourFilter.vst3` with the path to your VST3 (`.vst3`)
or Audio Unit (`.component`) effect:

```sh
dspr measure "./path/to/YourFilter.vst3" tone --frequency-hz 1000
```

Look for **gain** at the end of each channel’s line. Negative means quieter,
positive means louder, and 0 dB means the level stayed the same.

Change `1000` to `10000` and run it again. Does your filter cut more at
10 kHz? In [this low-pass filter plot](recipes/response/case-1-response.svg),
gain drops from −0.81 dB at 1 kHz to −12.74 dB at 10 kHz.

[Plot your filter’s response](curves.md) to see which frequencies it boosts
or cuts. Want to check the same readings after a rebuild?
[Save a regression test](test.md).
