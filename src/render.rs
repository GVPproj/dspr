//! Publish only a complete, validated WAV render. Diagnostic recordings use
//! the separate artifacts path and deliberately retain raw, even invalid, audio.

use crate::controls::Overrides;
use crate::host::Diagnostic;
use crate::probe::{self, Layout, Options, Plan, Source};
use clap::Args;
use serde::Serialize;
use std::fs::{self, File};
use std::io::{self, BufWriter};
use std::ops::Range;
use std::path::{Path, PathBuf};

#[derive(Args)]
pub struct Render {
    /// Path to a trusted .vst3 or .component bundle.
    plugin: PathBuf,
    /// Local PCM16 or finite float32 WAV, played once from frame zero.
    input: PathBuf,
    /// New WAV path in an existing directory. Never overwrite a file or link.
    #[arg(long, value_name = "FILE", value_parser = clap::builder::NonEmptyStringValueParser::new())]
    output: String,
    /// Effect to load (required for multiple effects; see dspr inspect).
    #[arg(long)]
    class_id: Option<String>,
    /// Require this input rate in Hz instead of accepting any supported rate.
    #[arg(long)]
    sample_rate_hz: Option<u32>,
    /// Require this input and output layout.
    #[arg(long)]
    layout: Option<Layout>,
    /// Maximum processing block size, 1–8192 frames.
    #[arg(long, default_value_t = probe::DEFAULT_SETTINGS.block_frames)]
    block_frames: u32,
    #[command(flatten)]
    controls: Overrides,
    #[command(flatten)]
    schedule: crate::schedule::Schedule,
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum Report {
    Saved {
        #[serde(flatten)]
        observation: Box<probe::Report>,
        destination: String,
        output: Box<Source>,
    },
    Failed {
        error: Diagnostic,
        #[serde(skip_serializing_if = "Option::is_none")]
        first_non_finite: Option<probe::SampleFault>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        schedule: Vec<crate::schedule::Event>,
    },
}

impl Render {
    pub fn run(self) -> Result<Report, Diagnostic> {
        let destination = Path::new(&self.output);
        // Reject even dangling symlinks before loading a plugin. Publication
        // below must still be exclusive if the path appears during processing.
        match destination.symlink_metadata() {
            Ok(_) => return Err(conflict(destination)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(write_error(destination, e)),
        }
        let requests = self.controls.requests()?;
        let mut plan = Plan::wav(
            &self.input,
            Options {
                sample_rate_hz: self.sample_rate_hz,
                layout: self.layout,
                block_frames: self.block_frames,
                settle_ms: None,
                measure_ms: None,
            },
        )?;
        // Ask for the same block-boundary checks as a strict comparison,
        // including unedited controls and the latency flush.
        plan.strict_controls = true;
        plan.changes = self
            .schedule
            .plan(plan.source.as_ref().unwrap().frames, self.block_frames)?;
        let (mut observation, audio) =
            probe::render(&self.plugin, self.class_id.as_deref(), plan, &requests)?;
        observation.parameters.retain(|p| p.editable);
        let rejection = observation
            .rejection
            .take()
            .or_else(|| probe::editable_controls(&observation.parameters).err());
        // A control rejection outranks invalid audio but must not hide it.
        if let Some(fault) = observation
            .analysis
            .as_mut()
            .and_then(|a| a.first_non_finite.take())
        {
            let message = format!(
                "non-finite sample on {} at raw frame {}",
                fault.channel, fault.raw_frame
            );
            let error = match rejection {
                Some(mut error) => {
                    error.message.push_str(&format!("; {message}"));
                    error
                }
                None => Diagnostic {
                    kind: "non_finite_output",
                    message,
                    exit: 1,
                },
            };
            return Ok(Report::Failed {
                error,
                first_non_finite: Some(fault),
                schedule: observation.plan.schedule,
            });
        }
        if let Some(error) = rejection {
            return Ok(Report::Failed {
                error,
                first_non_finite: None,
                schedule: observation.plan.schedule,
            });
        }
        let (Some(audio), Some(_)) = (audio, &observation.analysis) else {
            return Err(Diagnostic::invalid(
                "unavailable_window",
                "no audio returned",
            ));
        };
        // probe::render validated the full raw buffers, not just this slice.
        let window = observation
            .plan
            .output_window(observation.latency_frames as usize);
        let output = save(
            destination,
            observation.plan.settings,
            window,
            &audio.output,
        )?;
        Ok(Report::Saved {
            observation: Box::new(observation),
            destination: self.output,
            output,
        })
    }
}

impl Report {
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Saved { .. } => 0,
            Self::Failed { error, .. } => error.exit,
        }
    }

    pub fn print(&self) {
        let (r, destination, output) = match self {
            Self::Saved {
                observation,
                destination,
                output,
            } => (observation, destination, output),
            Self::Failed {
                error, schedule, ..
            } => {
                crate::schedule::print(schedule);
                eprintln!("{}: {}", error.kind, error.message);
                return;
            }
        };
        let settings = r.plan.settings;
        println!(
            "{}  {}  {}",
            r.plugin.name,
            r.plugin.class_id,
            r.plugin.bundle.display()
        );
        r.print_settings();
        println!(
            "Saved {}  float32 WAV  {} Hz  {:?}  {} frames  latency {} frames removed",
            destination, settings.sample_rate_hz, settings.layout, output.frames, r.latency_frames
        );
        println!("Output sample sha256 {}", output.sample_sha256);
        for diagnostic in &r.diagnostics {
            eprintln!("{diagnostic}");
        }
    }
}

fn conflict(path: &Path) -> Diagnostic {
    Diagnostic::invalid(
        "output_exists",
        format!("{} already exists", path.display()),
    )
}

fn write_error(path: &Path, error: impl std::fmt::Display) -> Diagnostic {
    Diagnostic {
        kind: "output_io",
        message: format!("{}: {error}", path.display()),
        exit: 3,
    }
}

fn save(
    path: &Path,
    settings: probe::Settings,
    window: Range<usize>,
    channels: &[Vec<f32>],
) -> Result<Box<Source>, Diagnostic> {
    // Stage alongside the destination. Unlike rename, linking a completed file
    // cannot replace an existing directory entry, even in a publication race.
    use std::hash::{BuildHasher, RandomState};
    let nonce = RandomState::new().hash_one(path);
    let temp = path.with_file_name(format!(".dspr-render-{nonce:016x}.tmp"));
    let file = File::create_new(&temp).map_err(|e| write_error(path, e))?;
    let result = (|| {
        write_wav(file, settings.sample_rate_hz, window.clone(), channels)
            .map_err(|e| write_error(path, e))?;

        // Fingerprint the actual file with the same decoder used for input.
        let verified = Plan::wav(
            &temp,
            Options {
                measure_ms: None,
                ..settings.into()
            },
        )
        .map_err(|e| write_error(path, e.message))?;
        let expected: Vec<_> = channels.iter().map(|c| &c[window.clone()]).collect();
        if !verified.matches_prepared(&expected) {
            return Err(write_error(path, "output samples differ from the render"));
        }
        let output = verified.source.expect("WAV plan has a source");
        if output.format != "float32" {
            return Err(write_error(path, "unexpected output format"));
        }
        fs::hard_link(&temp, path).map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => conflict(path),
            _ => write_error(path, e),
        })?;
        Ok(output)
    })();
    let _ = fs::remove_file(temp);
    result
}

fn write_wav(
    file: File,
    sample_rate: u32,
    window: Range<usize>,
    channels: &[Vec<f32>],
) -> hound::Result<()> {
    let spec = hound::WavSpec {
        channels: channels.len() as u16,
        sample_rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut wav = hound::WavWriter::new(BufWriter::new(&file), spec)?;
    for frame in window {
        for channel in channels {
            wav.write_sample(channel[frame])?;
        }
    }
    wav.finalize()?;
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONO: probe::Settings = probe::Settings {
        layout: Layout::Mono,
        sample_rate_hz: 96_000,
        settle_ms: 0.,
        ..probe::DEFAULT_SETTINGS
    };

    #[test]
    fn mono_keeps_float_bits_and_excludes_the_latency_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mono.wav");
        let raw = vec![0.5, -0.0, 1.25, f32::MAX];
        let output = save(&path, MONO, 1..4, &[raw]).unwrap();
        assert_eq!(output.frames, 3);
        let reader = hound::WavReader::open(path).unwrap();
        assert_eq!(reader.spec().channels, 1);
        assert_eq!(reader.spec().sample_rate, 96_000);
        let bits: Vec<_> = reader
            .into_samples::<f32>()
            .map(|s| s.unwrap().to_bits())
            .collect();
        assert_eq!(bits, [-0.0, 1.25, f32::MAX].map(f32::to_bits));
    }

    #[test]
    fn failed_verification_and_late_conflicts_leave_no_staged_audio() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wet.wav");
        let error = save(&path, MONO, 0..1, &[vec![f32::NAN]]).unwrap_err();
        assert_eq!((error.kind, error.exit), ("output_io", 3));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        // Simulate another writer claiming the name after preflight.
        fs::write(&path, b"already claimed").unwrap();
        let error = save(&path, MONO, 0..1, &[vec![0.5]]).unwrap_err();
        assert_eq!((error.kind, error.exit), ("output_exists", 2));
        assert_eq!(fs::read(&path).unwrap(), b"already claimed");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
