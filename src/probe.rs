//! A single continuous, frame-budgeted observation. All channels share the same
//! input. Validate raw output before measuring in the input timebase.

use crate::host::{self, Diagnostic, Format};
use crate::measurement::{Levels, measure};
use clap::{Args, Subcommand, ValueEnum};
use serde::Serialize;
use std::ops::Range;
use std::path::{Path, PathBuf};

const FRAME_BUDGET: usize = 2_880_000;
const SAMPLE_RATES: std::ops::RangeInclusive<i64> = 8000..=384000;
const BLOCK_SIZES: std::ops::RangeInclusive<i64> = 1..=8192;

#[derive(Clone, Copy, Debug, Serialize, serde::Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    Mono,
    Stereo,
}

impl Layout {
    pub fn channels(self) -> &'static [&'static str] {
        match self {
            Self::Mono => &["mono"],
            Self::Stereo => &["left", "right"],
        }
    }
}

pub(crate) const DEFAULT_SETTINGS: Settings = Settings {
    sample_rate_hz: 48_000,
    block_frames: 512,
    layout: Layout::Stereo,
    settle_ms: 500.0,
    measure_ms: 500.0,
};
pub(crate) const DEFAULT_FREQUENCY_HZ: f64 = 1000.0;
pub(crate) const DEFAULT_LEVEL_DBFS_PEAK: f64 = -18.0;

#[derive(Args, Clone, Copy, Debug, Serialize)]
pub struct Settings {
    /// Offline sample rate, 8000–384000 Hz.
    #[arg(long, global = true, default_value_t = DEFAULT_SETTINGS.sample_rate_hz, value_parser = clap::value_parser!(u32).range(SAMPLE_RATES))]
    pub sample_rate_hz: u32,
    /// Maximum processing block size, 1–8192 frames.
    #[arg(long, global = true, default_value_t = DEFAULT_SETTINGS.block_frames, value_parser = clap::value_parser!(u32).range(BLOCK_SIZES))]
    pub block_frames: u32,
    /// Matching input and output layout.
    #[arg(long, global = true, value_enum, default_value_t = DEFAULT_SETTINGS.layout)]
    pub layout: Layout,
    /// Initial time to discard, rounded up to whole frames.
    #[arg(long, global = true, default_value_t = DEFAULT_SETTINGS.settle_ms)]
    pub settle_ms: f64,
    /// Requested window, rounded up to whole frames.
    #[arg(long, global = true, default_value_t = DEFAULT_SETTINGS.measure_ms)]
    pub measure_ms: f64,
}

#[derive(Subcommand, Clone, Copy, Debug, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Probe {
    /// Render zeros and measure output peak, RMS and signed DC without gain.
    Silence,
    /// Measure peak, RMS, signed DC and RMS gain over at least ten sine cycles.
    Tone {
        /// Sine frequency, strictly between zero and half the sample rate.
        #[arg(long, default_value_t = DEFAULT_FREQUENCY_HZ)]
        frequency_hz: f64,
        /// Sine peak relative to full scale, at most 0 dBFS.
        #[arg(long, allow_hyphen_values = true, default_value_t = DEFAULT_LEVEL_DBFS_PEAK)]
        level_dbfs_peak: f64,
    },
}

#[derive(Debug, Serialize)]
pub struct Plan {
    pub settings: Settings,
    pub probe: Probe,
    pub settling: Range<usize>,
    pub measurement: Range<usize>,
}

fn budget_error() -> Diagnostic {
    Diagnostic::invalid(
        "frame_budget",
        format!("settling + measurement + latency exceeds {FRAME_BUDGET} frames"),
    )
}

impl Plan {
    pub fn new(settings: Settings, probe: Probe) -> Result<Self, Diagnostic> {
        if !SAMPLE_RATES.contains(&i64::from(settings.sample_rate_hz))
            || !BLOCK_SIZES.contains(&i64::from(settings.block_frames))
        {
            return Err(Diagnostic::invalid(
                "invalid_settings",
                "expected 8000–384000 Hz and 1–8192 frames per block",
            ));
        }
        let rate = f64::from(settings.sample_rate_hz);
        if !settings.settle_ms.is_finite()
            || settings.settle_ms < 0.0
            || !settings.measure_ms.is_finite()
            || settings.measure_ms <= 0.0
        {
            return Err(Diagnostic::invalid(
                "invalid_duration",
                "expected finite --settle-ms >= 0 and --measure-ms > 0",
            ));
        }
        let minimum = match probe {
            Probe::Silence => 1.0,
            Probe::Tone {
                frequency_hz,
                level_dbfs_peak,
            } => {
                if !(frequency_hz > 0.0 && frequency_hz < rate / 2.0) {
                    return Err(Diagnostic::invalid(
                        "invalid_frequency",
                        format!("expected 0 < frequency < {} Hz (Nyquist)", rate / 2.0),
                    ));
                }
                if !level_dbfs_peak.is_finite()
                    || level_dbfs_peak > 0.0
                    || (crate::signal::amplitude(level_dbfs_peak) as f32) == 0.0
                {
                    return Err(Diagnostic::invalid(
                        "invalid_level",
                        "expected a nonzero float32 amplitude at or below 0 dBFS peak",
                    ));
                }
                (10.0 * rate / frequency_hz).ceil()
            }
        };
        let start = (settings.settle_ms * rate / 1000.0).ceil();
        let end = start + (settings.measure_ms * rate / 1000.0).ceil().max(minimum);
        if end > FRAME_BUDGET as f64 {
            return Err(budget_error());
        }
        Ok(Self {
            settings,
            probe,
            settling: 0..start as usize,
            measurement: start as usize..end as usize,
        })
    }

    pub(crate) fn output_window(&self, latency: usize) -> Range<usize> {
        self.measurement.start + latency..self.measurement.end + latency
    }

    /// Check the instance's declared latency before allocating audio buffers.
    pub fn stimulus(&self, latency_frames: u32) -> Result<Vec<f32>, Diagnostic> {
        let frames = self.measurement.end;
        if frames.saturating_add(latency_frames as usize) > FRAME_BUDGET {
            return Err(budget_error());
        }
        match self.probe {
            Probe::Silence => Ok(vec![0.0; frames]),
            Probe::Tone {
                frequency_hz,
                level_dbfs_peak,
            } => Ok(crate::signal::sine(
                frames,
                self.settings.sample_rate_hz,
                frequency_hz,
                level_dbfs_peak,
            )),
        }
    }
}

#[derive(Serialize)]
pub struct Plugin {
    pub bundle: PathBuf,
    pub format: Format,
    pub class_id: String,
    pub name: String,
    pub plugin_version: Option<String>,
    pub binary_sha256: String,
}

#[derive(Serialize)]
pub struct EffectiveParameter {
    pub id: u64,
    /// Exclude read-only meters from control comparisons across instances.
    #[serde(skip)]
    pub editable: bool,
    pub title: String,
    pub effective_normalized: Option<f64>,
    pub display: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub setting: Option<crate::controls::Setting>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_mismatch: Option<ReadbackMismatch>,
}

#[derive(Serialize)]
pub struct ReadbackMismatch {
    /// Raw output frames completed when the mismatch was observed, not the instant of change.
    pub processed_frames: usize,
    pub effective_normalized: Option<f64>,
    pub display: Option<String>,
}

pub(crate) struct Audio {
    pub input: Vec<f32>,
    pub output: Vec<Vec<f32>>,
}

pub(crate) struct Rendered {
    pub audio: Option<Audio>,
    pub rejection: Option<Diagnostic>,
    pub plugin: Plugin,
    pub host_version: &'static str,
    pub latency_frames: u32,
    pub parameters: Vec<EffectiveParameter>,
    pub diagnostics: Vec<String>,
}

#[derive(Serialize)]
pub struct Channel {
    pub channel: &'static str,
    pub input: Levels,
    pub non_finite_count: usize,
    pub output: Option<Levels>,
    pub gain_db: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct SampleFault {
    pub channel: &'static str,
    pub raw_frame: usize,
    /// Signed input-time frame; negative in the discarded latency prefix.
    pub frame: i64,
}

#[derive(Serialize)]
pub struct Analysis {
    pub channels: Vec<Channel>,
    pub first_non_finite: Option<SampleFault>,
}

/// Analyze one render. The input never includes latency flush or tail. The
/// output is raw (not latency-trimmed), including any returned tail.
pub fn analyze(
    plan: &Plan,
    input: &[f32],
    output: &[Vec<f32>],
    latency: usize,
    tail: usize,
) -> Result<Analysis, Diagnostic> {
    let names = plan.settings.layout.channels();
    if output.len() != names.len() {
        return Err(Diagnostic::invalid(
            "invalid_layout",
            "unexpected output channel count",
        ));
    }
    let missing = || {
        Diagnostic::invalid(
            "unavailable_window",
            "missing or invalid measurement samples",
        )
    };
    let raw_frames = input
        .len()
        .checked_add(latency)
        .and_then(|n| n.checked_add(tail))
        .ok_or_else(missing)?;
    if output.iter().any(|samples| samples.len() != raw_frames) {
        return Err(missing());
    }
    let input = input
        .get(plan.measurement.clone())
        .and_then(measure)
        .ok_or_else(missing)?;
    let window = plan.output_window(latency);
    let mut channels = Vec::new();
    let mut first_non_finite: Option<SampleFault> = None;
    for (&channel, samples) in names.iter().zip(output) {
        let mut non_finite_count = 0;
        for (raw_frame, sample) in samples.iter().enumerate() {
            if !sample.is_finite() {
                non_finite_count += 1;
                if first_non_finite
                    .as_ref()
                    .is_none_or(|first| raw_frame < first.raw_frame)
                {
                    first_non_finite = Some(SampleFault {
                        channel,
                        raw_frame,
                        frame: raw_frame as i64 - latency as i64,
                    });
                }
            }
        }
        let output = if non_finite_count == 0 {
            Some(measure(&samples[window.clone()]).ok_or_else(missing)?)
        } else {
            None
        };
        let gain_db = output
            .as_ref()
            .and_then(|levels| levels.rms_gain_db_from(&input))
            .filter(|v| v.is_finite());
        channels.push(Channel {
            channel,
            input,
            non_finite_count,
            output,
            gain_db,
        });
    }
    Ok(Analysis {
        channels,
        first_non_finite,
    })
}

#[derive(Serialize)]
pub struct Report {
    pub tool_version: &'static str,
    pub host_version: &'static str,
    pub os: &'static str,
    pub cpu: &'static str,
    pub plugin: Plugin,
    pub parameters: Vec<EffectiveParameter>,
    pub sample_format: &'static str,
    #[serde(flatten)]
    pub plan: Plan,
    pub latency_frames: u32,
    #[serde(flatten)]
    pub analysis: Option<Analysis>,
    #[serde(rename = "error", skip_serializing_if = "Option::is_none")]
    pub rejection: Option<Diagnostic>,
    pub diagnostics: Vec<String>,
}

pub fn run(
    path: &Path,
    class_id: Option<&str>,
    settings: Settings,
    probe: Probe,
    controls: crate::controls::Overrides,
) -> Result<Report, Diagnostic> {
    run_with_artifacts(
        path,
        class_id,
        settings,
        probe,
        controls,
        &mut Default::default(),
    )
}

pub fn run_with_artifacts(
    path: &Path,
    class_id: Option<&str>,
    settings: Settings,
    probe: Probe,
    controls: crate::controls::Overrides,
    artifacts: &mut crate::artifacts::Artifacts,
) -> Result<Report, Diagnostic> {
    let plan = Plan::new(settings, probe)?;
    let (report, audio) = render(path, class_id, plan, &controls.requests()?)?;
    artifacts.invalid_audio(1, &report, audio.as_ref());
    Ok(report)
}

/// Keep this point's buffers for additional analysis only after raw validation.
pub(crate) fn render(
    path: &Path,
    class_id: Option<&str>,
    plan: Plan,
    requests: &[crate::controls::Request],
) -> Result<(Report, Option<Audio>), Diagnostic> {
    let render = host::render(path, class_id, &plan, requests)?;
    let analysis = render
        .audio
        .as_ref()
        .map(|audio| {
            analyze(
                &plan,
                &audio.input,
                &audio.output,
                render.latency_frames as usize,
                0,
            )
        })
        .transpose()?;
    let report = Report {
        tool_version: env!("CARGO_PKG_VERSION"),
        host_version: render.host_version,
        os: std::env::consts::OS,
        cpu: std::env::consts::ARCH,
        plugin: render.plugin,
        parameters: render.parameters,
        sample_format: "float32",
        plan,
        latency_frames: render.latency_frames,
        analysis,
        rejection: render.rejection,
        diagnostics: render.diagnostics,
    };
    Ok((report, render.audio))
}
