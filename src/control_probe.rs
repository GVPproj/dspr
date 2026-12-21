//! Independent control edits, not a sequence of settings on one instance.

use crate::controls::{Overrides, Setting};
use crate::host::{self, Diagnostic, Parameter};
use crate::probe::{
    BoundaryReading, Channel, DEFAULT_SETTINGS, EffectiveParameter, Layout, Plan, Plugin, Probe,
    SampleFault, Settings,
};
use clap::Args;
use serde::Serialize;
use std::path::PathBuf;

#[derive(Args)]
pub struct Options {
    /// Path to a .vst3 or .component bundle.
    plugin: PathBuf,
    /// Effect to load (required for multiple effects; see dspr inspect).
    #[arg(long)]
    class_id: Option<String>,
    /// Suggest a stable rounded position and identify any independently verified sample.
    #[arg(long)]
    suggest_retry: bool,
    /// Matching input and output layout.
    #[arg(long, value_enum, default_value = "stereo")]
    layout: Layout,
    #[command(flatten)]
    controls: Overrides,
}

#[derive(Serialize)]
pub struct Report {
    tool_version: &'static str,
    os: &'static str,
    cpu: &'static str,
    settings: Settings,
    stimulus: &'static str,
    sampling_limit: &'static str,
    samples: Vec<Sample>,
}

#[derive(Serialize)]
pub(crate) struct Sample {
    pub host_version: &'static str,
    pub plugin: Plugin,
    pub latency_frames: u32,
    pub starting_parameters: Vec<EffectiveParameter>,
    pub control: Parameter,
    pub setting: Setting,
    pub resolved_display: Option<String>,
    pub resolved_plain: Option<f64>,
    pub initial: BoundaryReading,
    pub first_mismatch: Option<BoundaryReading>,
    pub first_change: Option<BoundaryReading>,
    pub first_unavailable_frame: Option<usize>,
    pub final_readback: BoundaryReading,
    pub channels: Vec<Channel>,
    pub first_non_finite: Option<SampleFault>,
    pub diagnostics: Vec<String>,
    pub same_initial_as: Option<usize>,
    pub same_display_as: Option<usize>,
    pub linear_reference: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry: Option<Retry>,
}

/// The normalized sample is independent evidence, never an implicit edit.
#[derive(Serialize)]
pub(crate) struct Retry {
    normalized: f64,
    verified_sample: Option<usize>,
}

impl Options {
    pub fn run(self) -> Result<Report, Diagnostic> {
        if !(1..=32).contains(&self.controls.0.len()) {
            return Err(Diagnostic::invalid(
                "invalid_parameter",
                "probe requires 1–32 independent --set or --set-normalized requests",
            ));
        }
        let settings = Settings {
            layout: self.layout,
            settle_ms: 0.0,
            measure_ms: 100.0,
            ..DEFAULT_SETTINGS
        };
        let plan = Plan::new(settings, Probe::Silence)?;
        let mut samples = Vec::new();
        for request in self.controls.requests()? {
            samples.push(host::probe_control(
                &self.plugin,
                self.class_id.as_deref(),
                &plan,
                &request,
            )?);
        }
        compare_samples(&mut samples, self.suggest_retry);
        Ok(Report {
            tool_version: env!("CARGO_PKG_VERSION"),
            os: std::env::consts::OS,
            cpu: std::env::consts::ARCH,
            settings,
            stimulus: "silence",
            sampling_limit: "Only requested positions and block boundaries; not a complete range or exact resolution.",
            samples,
        })
    }
}

// Report equal readings and the straight line between sampled native values.
// Neither a repeated display string nor a host-quantized step proves a plateau.
fn compare_samples(samples: &mut [Sample], suggest_retry: bool) {
    for i in 0..samples.len() {
        let sample = &samples[i];
        let comparable = |other: &Sample| {
            sample.plugin.binary_sha256 == other.plugin.binary_sha256
                && sample.plugin.class_id == other.plugin.class_id
                && sample.control.id == other.control.id
                && sample.control.title == other.control.title
                && sample.control.units == other.control.units
                && sample.control.discrete == other.control.discrete
                && sample.control.intervals == other.control.intervals
        };
        let x = sample.setting.resolved_normalized;
        let mut earlier = samples[..i]
            .iter()
            .enumerate()
            .filter(|(_, s)| comparable(s) && s.setting.resolved_normalized != x);
        let same = earlier.clone().find_map(|(index, s)| {
            (sample.initial.effective_normalized.is_some()
                && sample.initial.effective_normalized == s.initial.effective_normalized)
                .then_some(index + 1)
        });
        let same_display = earlier.find_map(|(index, s)| {
            (sample.initial.display.is_some() && sample.initial.display == s.initial.display)
                .then_some(index + 1)
        });
        let reference = if !sample.control.discrete && sample.resolved_plain.is_some() {
            linear_reference(
                x,
                samples
                    .iter()
                    .filter(|s| comparable(s))
                    .filter_map(|s| Some((s.setting.resolved_normalized, s.resolved_plain?))),
            )
        } else {
            None
        };
        let stable = |s: &Sample| {
            s.first_change.is_none()
                && s.first_unavailable_frame.is_none()
                && s.first_non_finite.is_none()
        };
        let retry = sample
            .initial
            .effective_normalized
            .filter(|&position| {
                (0.0..=1.0).contains(&position)
                    && stable(sample)
                    && (sample.setting.quantized
                        || (sample.first_mismatch.is_some() && position != x))
            })
            .map(|normalized| Retry {
                normalized,
                verified_sample: samples.iter().enumerate().find_map(|(j, s)| {
                    (j != i
                        && comparable(s)
                        && stable(s)
                        && s.first_mismatch.is_none()
                        && s.setting.original.mode == crate::controls::Mode::Normalized
                        && !s.setting.quantized
                        && s.setting.resolved_normalized == normalized
                        && s.initial.effective_normalized == Some(normalized))
                    .then_some(j + 1)
                }),
            });
        if suggest_retry {
            samples[i].retry = retry;
        }
        samples[i].same_initial_as = same;
        samples[i].same_display_as = same_display;
        samples[i].linear_reference = reference;
    }
}

fn linear_reference(x: f64, mut points: impl Iterator<Item = (f64, f64)>) -> Option<f64> {
    let mut low = points.next()?;
    let mut high = low;
    for point in points {
        if point.0 < low.0 {
            low = point;
        }
        if point.0 > high.0 {
            high = point;
        }
    }
    if !(low.0 < x && x < high.0) {
        return None;
    }
    let t = (x - low.0) / (high.0 - low.0);
    let value = low.1 * (1.0 - t) + high.1 * t;
    value.is_finite().then_some(value)
}

impl Report {
    pub fn exit_code(&self) -> u8 {
        self.samples
            .iter()
            .map(|s| {
                if s.first_unavailable_frame.is_some() {
                    2
                } else {
                    u8::from(s.first_non_finite.is_some())
                }
            })
            .max()
            .unwrap_or(0)
    }

    pub fn print(&self) {
        println!("{}", self.sampling_limit);
        println!(
            "{:?}, 100 ms silence at 48000 Hz, 512 frames/block plus declared latency",
            self.settings.layout
        );
        for (index, s) in self.samples.iter().enumerate() {
            if index == 0 || self.samples[index - 1].plugin.binary_sha256 != s.plugin.binary_sha256
            {
                println!(
                    "{}  {}  sha256 {}",
                    s.plugin.bundle.display(),
                    s.plugin.class_id,
                    s.plugin.binary_sha256
                );
            }
            let p = &s.control;
            println!(
                "{}. {} #{} {} [{}], declared {}: start {}",
                index + 1,
                s.plugin.name,
                p.id,
                p.title,
                p.units.as_deref().unwrap_or("no units"),
                if p.discrete {
                    format!("{} intervals", p.intervals)
                } else {
                    "continuous".into()
                },
                number(p.normalized)
            );
            println!(
                "   {} → {}{} ({}), native {}",
                s.setting.original.request,
                s.setting.resolved_normalized,
                if s.setting.quantized {
                    " (quantized)"
                } else {
                    ""
                },
                s.resolved_display.as_deref().unwrap_or("no display"),
                number(s.resolved_plain)
            );
            println!(
                "   initial {}, final {} after {} frames",
                s.initial, s.final_readback, s.final_readback.processed_frames
            );
            if let Some(r) = &s.first_mismatch {
                println!("   first mismatch at frame {}: {r}", r.processed_frames);
            }
            if let Some(r) = &s.first_change
                && s.first_mismatch
                    .as_ref()
                    .is_none_or(|m| m.processed_frames != r.processed_frames)
            {
                println!(
                    "   changed from initial at frame {}: {r}",
                    r.processed_frames
                );
            }
            if let Some(retry) = &s.retry {
                let evidence = retry.verified_sample.map_or_else(
                    || "verify with probe".to_owned(),
                    |i| format!("verified by sample {i}"),
                );
                println!(
                    "   retry --set-normalized id:{}={} ({evidence})",
                    p.id, retry.normalized
                );
            }
            if let Some(n) = s.same_initial_as {
                println!("   same initial position as sample {n} at a different request");
            }
            if let Some(n) = s.same_display_as {
                println!("   same initial display as sample {n} at a different request");
            }
            if let Some(value) = s.linear_reference {
                println!("   linear interpolation between sampled endpoints: {value}");
            }
            if let Some(frame) = s.first_unavailable_frame {
                println!("   unavailable readback at frame {frame}");
            }
            for c in &s.channels {
                if let Some(output) = c.output {
                    println!(
                        "   {} output: peak {}, RMS {}",
                        c.channel, output.peak, output.rms
                    );
                } else {
                    println!(
                        "   {}: {} non-finite samples",
                        c.channel, c.non_finite_count
                    );
                }
            }
            if let Some(fault) = &s.first_non_finite {
                println!(
                    "   non-finite {} at raw frame {}",
                    fault.channel, fault.raw_frame
                );
            }
            for message in &s.diagnostics {
                eprintln!("{message}");
            }
        }
    }
}

fn number(value: Option<f64>) -> String {
    value.map_or_else(|| "unknown".into(), |v| v.to_string())
}

#[test]
fn interpolate_only_between_distinct_sampled_positions() {
    let points = [(0.5, 25.0), (0.75, 56.25), (0.25, 6.25)];
    assert_eq!(linear_reference(0.5, points.into_iter()), Some(31.25));
    assert_eq!(linear_reference(0.25, points.into_iter()), None);
    assert_eq!(linear_reference(0.5, [(0.5, 25.0); 3].into_iter()), None);
}
