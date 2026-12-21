//! A bounded RIFF subset. Validate the container as well as the decoded samples:
//! a decoder stopping at the first data chunk alone could miss a truncated file
//! or a second region of audio.

use super::{FRAME_BUDGET, Layout, Options, Plan, Probe, SAMPLE_RATES, Settings, duration_frames};
use crate::host::Diagnostic;
use hound::{SampleFormat, WavReader};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::{self, Read};
use std::path::Path;

#[derive(Clone, Debug, Serialize)]
pub struct Source {
    pub format: &'static str,
    pub frames: usize,
    pub file_sha256: String,
    pub encoding: &'static str,
    pub sample_sha256: String,
}

fn io_error(path: &Path, error: io::Error) -> Diagnostic {
    use io::ErrorKind::*;
    let message = format!("{}: {error}", path.display());
    match error.kind() {
        NotFound | NotADirectory | PermissionDenied | InvalidInput | IsADirectory
        | InvalidFilename => invalid(message),
        _ => Diagnostic {
            kind: "wav_io",
            message,
            exit: 3,
        },
    }
}

fn invalid(message: impl Into<String>) -> Diagnostic {
    Diagnostic::invalid("invalid_wav", message)
}

impl Plan {
    /// Decode once, before loading a plugin. Render every frame, even if the
    /// selected analysis window ends early. No generated pre-roll or padding.
    pub fn wav(path: &Path, options: Options) -> Result<Self, Diagnostic> {
        const LIMIT: u64 = (FRAME_BUDGET * 8 + 68) as u64;
        let io = |e| io_error(path, e);
        if !path.metadata().map_err(io)?.is_file() {
            return Err(invalid("expected a regular WAV file"));
        }
        let file = std::fs::File::open(path).map_err(io)?;
        if file.metadata().map_err(io)?.len() > LIMIT {
            return Err(super::budget_error());
        }
        let mut bytes = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut bytes).map_err(io)?;
        decode(&bytes, options)
    }

    fn wav_window(
        options: Options,
        sample_rate_hz: u32,
        layout: Layout,
        frames: usize,
    ) -> Result<Self, Diagnostic> {
        if options.sample_rate_hz.is_some_and(|r| r != sample_rate_hz)
            || options.layout.is_some_and(|l| l != layout)
        {
            return Err(Diagnostic::invalid(
                "source_mismatch",
                format!(
                    "expected WAV rate {sample_rate_hz} Hz and layout {layout:?}; no conversion available"
                ),
            ));
        }
        let rate = f64::from(sample_rate_hz);
        let settle_ms = options.settle_ms.unwrap_or(0.0);
        let start = duration_frames(settle_ms, rate) as usize;
        let remaining = frames.saturating_sub(start);
        let measure_ms = options
            .measure_ms
            .unwrap_or(remaining as f64 * 1000.0 / rate);
        let settings = Settings {
            sample_rate_hz,
            layout,
            block_frames: options.block_frames,
            settle_ms,
            measure_ms,
        };
        if remaining == 0 {
            return Err(Diagnostic::invalid(
                "unavailable_window",
                "settling leaves no WAV frames to measure",
            ));
        }
        settings.validate()?;
        // Never round-trip the default end through floating-point milliseconds.
        let length = options
            .measure_ms
            .map_or(remaining, |ms| duration_frames(ms, rate) as usize);
        if length == 0 || length > remaining {
            return Err(Diagnostic::invalid(
                "unavailable_window",
                "measurement must fit entirely in the WAV",
            ));
        }
        Ok(Self::base(settings, Probe::Wav, start..start + length))
    }
}

fn decode(bytes: &[u8], options: Options) -> Result<Plan, Diagnostic> {
    let malformed = || invalid("expected complete RIFF/WAVE with one fmt and one data chunk");
    if bytes.len() < 44 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(malformed());
    }
    let unexpected = |offset: usize| {
        let Some(id) = bytes.get(offset..offset + 4) else {
            return malformed();
        };
        let name = String::from_utf8_lossy(id);
        invalid(format!(
            "unexpected RIFF chunk {name:?} at byte {offset}; expected only fmt then data"
        ))
    };
    if &bytes[12..16] != b"fmt " {
        return Err(unexpected(12));
    }
    let word = |i| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
    let fmt_len = word(16);
    if word(4) != bytes.len() - 8
        || !matches!(fmt_len, 16 | 18 | 40)
        || bytes.len() < 28 + fmt_len
        || (fmt_len == 40 && bytes[20..22] != 0xfffe_u16.to_le_bytes())
        || (fmt_len == 18 && bytes[36..38] != [0, 0])
    {
        return Err(malformed());
    }
    if &bytes[20 + fmt_len..24 + fmt_len] != b"data" {
        return Err(unexpected(20 + fmt_len));
    }
    let end = 28 + fmt_len + word(24 + fmt_len);
    if end != bytes.len() {
        return Err(if end + 8 <= bytes.len() {
            unexpected(end)
        } else {
            malformed()
        });
    }
    let mut reader = WavReader::new(bytes).map_err(|e| invalid(e.to_string()))?;
    let spec = reader.spec();
    let layout = match spec.channels {
        1 => Layout::Mono,
        2 => Layout::Stereo,
        _ => return Err(invalid("expected mono or stereo WAV")),
    };
    let format = match (spec.sample_format, spec.bits_per_sample) {
        (SampleFormat::Int, 16) => "pcm16",
        (SampleFormat::Float, 32) => "float32",
        _ => return Err(invalid("expected PCM16 or IEEE float32 WAV")),
    };
    let stride = spec.channels * (spec.bits_per_sample / 8);
    if !SAMPLE_RATES.contains(&i64::from(spec.sample_rate))
        || bytes[32..34] != stride.to_le_bytes()
        || bytes[34..36] != spec.bits_per_sample.to_le_bytes()
        || (fmt_len == 40
            && !matches!(
                (layout, word(40)),
                (_, 0) | (Layout::Mono, 1 | 4) | (Layout::Stereo, 3)
            ))
    {
        return Err(invalid(
            "unsupported WAV rate, channel mask or sample packing",
        ));
    }
    let frames = reader.duration() as usize;
    if frames == 0 || frames * usize::from(stride) != word(24 + fmt_len) {
        return Err(malformed());
    }
    super::check_budget(frames, 0)?;
    // Reject incompatible requests (exit 2) before checking samples (exit 1).
    let mut plan = Plan::wav_window(options, spec.sample_rate, layout, frames)?;
    let mut samples: Vec<_> = layout
        .channels()
        .iter()
        .map(|_| Vec::with_capacity(frames))
        .collect();
    let mut push = |index: usize, value: f32| -> Result<(), Diagnostic> {
        if !value.is_finite() {
            return Err(Diagnostic {
                kind: "non_finite_input",
                message: format!(
                    "non-finite WAV sample on {} at frame {}",
                    layout.channels()[index % samples.len()],
                    index / samples.len()
                ),
                exit: 1,
            });
        }
        samples[index % usize::from(spec.channels)].push(value);
        Ok(())
    };
    match spec.sample_format {
        SampleFormat::Int => {
            for (index, sample) in reader.samples::<i16>().enumerate() {
                push(index, f32::from(sample.map_err(|_| malformed())?) / 32768.0)?;
            }
        }
        SampleFormat::Float => {
            for (index, sample) in reader.samples::<f32>().enumerate() {
                push(index, sample.map_err(|_| malformed())?)?;
            }
        }
    }
    let source = Source {
        format,
        frames,
        file_sha256: format!("{:x}", Sha256::digest(bytes)),
        encoding: "float32_le_interleaved",
        sample_sha256: super::sample_sha256(&samples),
    };
    plan.prepared = Some(samples.into());
    plan.source = Some(Box::new(source));
    Ok(plan)
}

#[test]
fn failed_io_is_not_a_malformed_wav() {
    let error = io_error(
        Path::new("input.wav"),
        io::Error::other("device read failed"),
    );
    assert_eq!((error.kind, error.exit), ("wav_io", 3));
}
