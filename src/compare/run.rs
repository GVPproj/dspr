//! One prepared input, two independent host lifetimes. A failed side remains
//! visible, but only a complete, compatible pair can produce differences.

use super::mapping::{self, Mapping, Role, Row};
use super::{Channel, ChannelComparison, Observation, compare};
use crate::artifacts::{Artifacts, Resolved};
use crate::controls::Overrides;
use crate::host::Diagnostic;
use crate::probe::{self, EffectiveParameter, Single};
use clap::{Args, Subcommand};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Args)]
pub struct Comparison {
    /// Trusted reference .vst3 or .component bundle.
    reference: PathBuf,
    /// Trusted candidate .vst3 or .component bundle.
    candidate: PathBuf,
    /// Effect to load from the reference (required for multiple effects).
    #[arg(long, global = true)]
    reference_class_id: Option<String>,
    /// Effect to load from the candidate (required for multiple effects).
    #[arg(long, global = true)]
    candidate_class_id: Option<String>,
    /// Save report, settings and any non-finite audio pairs in a new or empty directory.
    #[arg(long, global = true, value_name = "DIR")]
    pub artifacts: Option<PathBuf>,
    #[command(flatten)]
    settings: probe::Options,
    #[command(flatten)]
    controls: Overrides,
    #[command(flatten)]
    mapping: Mapping,
    #[command(subcommand)]
    input: Input,
}

#[derive(Subcommand)]
enum Input {
    /// Share one phase-zero sine, measuring at least ten cycles.
    #[group(id = "ComparisonTone")]
    Tone {
        #[command(flatten)]
        tone: probe::Tone,
        #[command(flatten)]
        mapping: Mapping,
    },
    /// Decode a local PCM16 or float32 WAV once, without conversion.
    ///
    /// Play all mono or stereo frames on both builds. Rate and layout must
    /// match. The measurement must fit in the file after settling. Non-finite
    /// output with --artifacts saves a copy of the input audio.
    Wav {
        path: PathBuf,
        #[command(flatten)]
        mapping: Mapping,
    },
}

#[derive(Serialize)]
pub struct Report {
    reference: Side,
    candidate: Side,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    control_map: Vec<Row>,
    #[serde(flatten)]
    outcome: Outcome,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Outcome {
    Compared { channels: Vec<ChannelComparison> },
    Failed { error: Diagnostic },
}

#[derive(Serialize)]
#[serde(untagged)]
enum Side {
    Observed {
        sample_sha256: String,
        frames: usize,
        editable_ids: std::collections::BTreeSet<u64>,
        #[serde(flatten)]
        report: Box<probe::Report>,
    },
    Failed {
        error: Diagnostic,
    },
}

// Keep each output tied to its own metadata until subtraction. Only the
// report, never the audio buffers, survives the comparison.
struct Attempt {
    side: Side,
    output: Option<Vec<Vec<f32>>>,
}

// Keep both diagnostics when independent checks fail; highest exit wins.
fn both<A, B>(a: Result<A, Diagnostic>, b: Result<B, Diagnostic>) -> Result<(A, B), Diagnostic> {
    match (a, b) {
        (Ok(a), Ok(b)) => Ok((a, b)),
        (Err(a), Err(b)) => Err(Diagnostic {
            kind: if b.exit > a.exit { b.kind } else { a.kind },
            message: format!("{}; {}", a.message, b.message),
            exit: a.exit.max(b.exit),
        }),
        (Err(e), _) | (_, Err(e)) => Err(e),
    }
}

impl Comparison {
    pub fn run(self, artifacts: &mut Artifacts) -> Result<Report, Diagnostic> {
        let (input, mapping) = match self.input {
            Input::Tone { tone, mapping } => (Single::Tone(tone), mapping),
            Input::Wav { path, mapping } => (Single::Wav { path }, mapping),
        };
        let (([a, b], digest), (requests, mut control_map)) = both(
            input.pair(self.settings),
            self.mapping.prepare(mapping, self.controls),
        )?;
        let mut render = |role: Role, path: &Path, class: Option<&str>, plan: probe::Plan| {
            let frames = plan
                .source
                .as_ref()
                .map_or(plan.measurement.end, |s| s.frames);
            match probe::render(path, class, plan, &requests[role as usize]) {
                Err(error) => Attempt {
                    side: Side::Failed { error },
                    output: None,
                },
                Ok((report, audio)) => {
                    artifacts.invalid_audio(role.point(), &report, audio.as_ref());
                    mapping::record(&mut control_map, role, &report.parameters);
                    let side = Side::Observed {
                        sample_sha256: digest.clone(),
                        frames,
                        editable_ids: report
                            .parameters
                            .iter()
                            .filter(|p| p.editable)
                            .map(|p| p.id)
                            .collect(),
                        report: Box::new(report),
                    };
                    Attempt {
                        side,
                        output: audio.map(|a| a.output),
                    }
                }
            }
        };
        let reference = render(
            Role::Reference,
            &self.reference,
            self.reference_class_id.as_deref(),
            a,
        );
        let candidate = render(
            Role::Candidate,
            &self.candidate,
            self.candidate_class_id.as_deref(),
            b,
        );
        let result = both(
            reference.observation("reference"),
            candidate.observation("candidate"),
        )
        .and_then(|((a, first), (b, second))| {
            if control_map.is_empty() {
                verify_controls(first, second)?;
            } else {
                mapping::verify(&control_map, first, second)?;
            }
            compare(&a, &b)
        });
        let outcome = match result {
            Ok(channels) => Outcome::Compared { channels },
            Err(error) => Outcome::Failed { error },
        };
        Ok(Report {
            reference: reference.side,
            candidate: candidate.side,
            control_map,
            outcome,
        })
    }
}

// Match controls by host ID, not enumeration order. A new build can reuse an
// ID for a different control or resolve the same display request differently.
fn verify_controls(
    first: &[EffectiveParameter],
    second: &[EffectiveParameter],
) -> Result<(), Diagnostic> {
    let mut candidate = probe::editable_controls(second)?;
    let mismatch = |p: &EffectiveParameter| {
        Diagnostic::invalid(
            "readback_mismatch",
            format!(
                "unknown or different editable control #{} {} between builds",
                p.id, p.title
            ),
        )
    };
    fn resolved(p: &EffectiveParameter) -> Option<(&str, f64)> {
        p.setting
            .as_ref()
            .map(|s| (s.original.request.as_str(), s.resolved_normalized))
    }
    for a in probe::editable_controls(first)?.into_values() {
        let b = candidate.remove(&a.id).ok_or_else(|| mismatch(a))?;
        if a.title != b.title
            || a.effective_normalized != b.effective_normalized
            || !crate::controls::same_display(a.display.as_deref(), b.display.as_deref())
            || resolved(a) != resolved(b)
        {
            return Err(mismatch(a));
        }
    }
    if let Some(extra) = candidate.values().next() {
        return Err(mismatch(extra));
    }
    Ok(())
}

impl Attempt {
    fn observation(
        &self,
        name: &str,
    ) -> Result<(Observation<'_>, &[EffectiveParameter]), Diagnostic> {
        let failure = |error: &Diagnostic| Diagnostic {
            kind: error.kind,
            message: format!("{name}: {}", error.message),
            exit: error.exit,
        };
        let (sample_sha256, frames, report) = match &self.side {
            Side::Failed { error } => return Err(failure(error)),
            Side::Observed {
                sample_sha256,
                frames,
                report,
                ..
            } => (sample_sha256, *frames, report),
        };
        if let Some(error) = &report.rejection {
            return Err(failure(error));
        }
        let missing =
            || Diagnostic::invalid("unavailable_window", format!("{name}: missing output"));
        let (analysis, output) = report
            .analysis
            .as_ref()
            .zip(self.output.as_deref())
            .ok_or_else(missing)?;
        // Keep raw fault counts, even for the discarded prefix. compare checks
        // them after compatibility, so an invalid setup still takes precedence.
        let plan = &report.plan;
        let channels = analysis
            .channels
            .iter()
            .zip(output)
            .map(|(metrics, samples)| Channel {
                metrics,
                // probe analysis has already validated the full raw buffer.
                output: &samples[report.latency_frames as usize..],
            })
            .collect();
        Ok((
            Observation {
                sample_sha256,
                frames,
                sample_rate_hz: plan.settings.sample_rate_hz,
                layout: plan.settings.layout,
                settling: plan.settling.clone(),
                measurement: plan.measurement.clone(),
                channels,
            },
            &report.parameters,
        ))
    }
}

impl Side {
    fn print(&self, name: &str) {
        let Self::Observed {
            sample_sha256,
            frames,
            report,
            ..
        } = self
        else {
            return;
        };
        let plugin = &report.plugin;
        let settings = report.plan.settings;
        let window = &report.plan.measurement;
        println!(
            "{name}: {}  {:?} {}  binary sha256 {}",
            plugin.bundle.display(),
            plugin.format,
            plugin.class_id,
            plugin.binary_sha256
        );
        if let probe::Probe::Tone {
            frequency_hz,
            level_dbfs_peak,
        } = report.plan.probe
        {
            println!("  tone {frequency_hz} Hz at {level_dbfs_peak} dBFS peak");
        } else if let Some(source) = &report.plan.source {
            println!(
                "  WAV {}  file sha256 {}",
                source.format, source.file_sha256
            );
        }
        println!(
            "  {frames} frames  {} Hz {:?}  blocks of {}  sample sha256 {sample_sha256}",
            settings.sample_rate_hz, settings.layout, settings.block_frames
        );
        println!(
            "  frames [{}, {})  declared latency {} frames",
            window.start, window.end, report.latency_frames
        );
        report.print_settings();
        for diagnostic in &report.diagnostics {
            eprintln!("{name}: {diagnostic}");
        }
        if let Some(analysis) = &report.analysis {
            if let Some(fault) = &analysis.first_non_finite {
                eprintln!(
                    "{name}: non-finite {} output at raw frame {}",
                    fault.channel, fault.raw_frame
                );
            }
            if report.rejection.is_some() {
                return;
            }
            for row in &analysis.channels {
                if let Some(out) = row.output {
                    println!("  {}: output RMS {:.3} dBFS", row.channel, out.rms_dbfs);
                }
            }
        }
    }
}

impl Report {
    pub fn resolved(&self) -> Vec<Resolved<'_>> {
        [&self.reference, &self.candidate]
            .into_iter()
            .enumerate()
            .filter_map(|(i, side)| match side {
                Side::Observed { report, .. } => Some(Resolved::new(1, i + 1, report)),
                Side::Failed { .. } => None,
            })
            .collect()
    }

    pub fn exit_code(&self) -> u8 {
        match &self.outcome {
            Outcome::Compared { .. } => 0,
            Outcome::Failed { error } => error.exit,
        }
    }

    pub fn print(&self) {
        self.reference.print("reference");
        self.candidate.print("candidate");
        for (i, row) in self.control_map.iter().enumerate() {
            println!("map row {}: {}", i + 1, row.describe());
        }
        match &self.outcome {
            Outcome::Failed { error } => eprintln!("{}: {}", error.kind, error.message),
            Outcome::Compared { channels } => {
                if self.control_map.is_empty() {
                    println!("Matched controls. Candidate minus reference:");
                } else {
                    println!("Verified control map. Candidate minus reference:");
                }
                for row in channels {
                    let r = row.residual;
                    println!(
                        "{}: residual peak {:.6e} ({:.3} dBFS)  RMS {:.6e} ({:.3} dBFS)",
                        row.channel, r.peak, r.peak_dbfs, r.rms, r.rms_dbfs
                    );
                    for d in &row.deltas {
                        match d.value {
                            Some(value) if d.unit == "dB" => {
                                println!("  Δ{} {value:+.4} dB", d.metric)
                            }
                            Some(value) => println!("  Δ{} {value:+.6e} {}", d.metric, d.unit),
                            None => println!("  Δ{} unavailable", d.metric),
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn compare_all_editable_positions_even_without_overrides() {
    let gain = |value| EffectiveParameter {
        id: 0,
        title: "Gain".into(),
        editable: true,
        effective_normalized: value,
        display: None,
        setting: None,
        first_mismatch: None,
    };
    let first = [gain(Some(0.5))];
    for other in [
        gain(None),
        gain(Some(0.25)),
        EffectiveParameter {
            title: "Mix".into(),
            ..gain(Some(0.5))
        },
    ] {
        assert_eq!(
            verify_controls(&first, &[other]).unwrap_err().kind,
            "readback_mismatch"
        );
    }
    let labelled = |label: &str| EffectiveParameter {
        display: Some(label.into()),
        ..gain(Some(0.5))
    };
    verify_controls(&[labelled("-6 dB")], &[labelled("-6.00 dB")]).unwrap();
    assert_eq!(
        verify_controls(&[labelled("-6 dB")], &[labelled("-12 dB")])
            .unwrap_err()
            .kind,
        "readback_mismatch"
    );
    let meter = EffectiveParameter {
        id: 1,
        editable: false,
        ..gain(None)
    };
    verify_controls(&first, &[meter, gain(Some(0.5))]).unwrap();
}
