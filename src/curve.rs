//! Stepped-tone measurements. Plan the complete request before loading code,
//! then keep only the report (not the audio or plugin state) from each point.

mod fit;
pub use fit::{FLOOR_DBFS_PEAK, Unavailable, fundamental_gain_db};

use crate::artifacts::plot;
use crate::controls::Overrides;
use crate::host::Diagnostic;
use crate::probe::{self, Plan, Probe, Settings};
use clap::Subcommand;
use serde::Serialize;
use std::path::Path;

const MAX_POINTS: usize = 256;
const STIMULUS_BUDGET: usize = 28_800_000;

#[derive(clap::Args, Debug)]
pub struct Response {
    /// Comma-separated frequencies in Hz, in measurement order.
    #[arg(long, value_delimiter = ',', conflicts_with_all = ["from_hz", "to_hz", "points"])]
    pub frequencies_hz: Vec<f64>,
    /// First frequency in Hz (positive, inclusive).
    #[arg(long, required_unless_present = "frequencies_hz")]
    pub from_hz: Option<f64>,
    /// Last frequency in Hz (inclusive, above --from-hz and below Nyquist).
    #[arg(long, required_unless_present = "frequencies_hz")]
    pub to_hz: Option<f64>,
    /// Number of logarithmically spaced frequencies including both endpoints.
    #[arg(long, required_unless_present = "frequencies_hz")]
    pub points: Option<usize>,
    /// Fixed sine peak relative to full scale, at most 0 dBFS.
    #[arg(long, allow_hyphen_values = true, default_value_t = probe::DEFAULT_LEVEL_DBFS_PEAK)]
    pub level_dbfs_peak: f64,
}

#[derive(clap::Args, Debug)]
pub struct Distortion {
    /// Comma-separated sine peaks in dBFS (at most 0), in measurement order.
    #[arg(
        long,
        required = true,
        value_delimiter = ',',
        allow_hyphen_values = true
    )]
    pub levels_dbfs_peak: Vec<f64>,
    /// Fixed sine frequency at an exact in-band bin center.
    #[arg(long, default_value_t = probe::DEFAULT_FREQUENCY_HZ)]
    pub frequency_hz: f64,
    /// Include bin centers from this frequency in Hz (DC always excluded).
    #[arg(long, default_value_t = 20.0)]
    pub band_from_hz: f64,
    /// Include bin centers through this frequency in Hz (default: Nyquist).
    #[arg(long)]
    pub band_to_hz: Option<f64>,
    #[arg(long, default_value_t = 5, help = format!("Highest candidate order (2–{}). Exclude lines outside the band or at/above Nyquist.", crate::lines::MAX_HARMONIC_ORDER))]
    pub max_order: usize,
}

#[derive(Subcommand, Debug)]
pub enum Measurement {
    #[command(flatten)]
    Single(probe::Single),
    /// Trace stereo echo routes and low/high band changes per repeat.
    ///
    /// Send an impulse left, then right, with a silent opposite input and
    /// a fresh instance each time. Allow at least three isolated, decaying
    /// returns, with 1 ms quiet on either side. Fit the merged timeline, not
    /// the dry path or every other echo. An alternating route is consistent
    /// with ping-pong; it doesn't prove a feedback loop.
    #[command(
        after_help = "Example: dspr measure ./Delay.vst3 delay --measure-ms 1600 --threshold 0.00001 --artifacts paths --json"
    )]
    Delay(crate::delay::Delay),
    /// Fit fundamental gain at a fixed peak level, one fresh tone per frequency.
    ///
    /// Use --frequencies-hz or all three logarithmic grid options. At most 256
    /// points and 28,800,000 stimulus frames including settling. Fits below
    /// −120 dBFS peak are unavailable (exit 2; other points are still measured).
    #[command(
        after_help = "Example: dspr measure ./Filter.vst3 response --from-hz 20 --to-hz 20000 --points 61 --json"
    )]
    Response(Response),
    /// Measure harmonics, THD and THD+N at each drive relative to the output fundamental.
    ///
    /// Use a coherent carrier: one even rectangular FFT of the complete
    /// measurement (up to 65536 frames). Include H2 below Nyquist.
    /// Up to 256 points and 28,800,000 stimulus frames including settling.
    #[command(
        after_help = format!("{} Reject foldback onto measured lines through H{}.\n\nExample: dspr measure ./Shaper.vst3 distortion --levels-dbfs-peak=-24,-12,-6 --band-to-hz 20000 --json",
            crate::lines::resolution_help(), crate::lines::MAX_HARMONIC_ORDER)
    )]
    Distortion(Distortion),
    /// Measure settled RMS gain at a fixed frequency, one fresh tone per level.
    ///
    /// Increase --settle-ms for slow controls. At most 256 points and
    /// 28,800,000 stimulus frames including settling. A silent output has no
    /// finite RMS gain (exit 2; other points are still measured).
    #[command(
        after_help = "Example: dspr measure ./Compressor.vst3 transfer --levels-dbfs-peak=-36,-24,-18,-12,-6 --json"
    )]
    Transfer {
        /// Comma-separated sine peaks in dBFS (at most 0), in measurement order.
        #[arg(
            long,
            required = true,
            value_delimiter = ',',
            allow_hyphen_values = true
        )]
        levels_dbfs_peak: Vec<f64>,
        /// Fixed sine frequency, strictly between zero and half the sample rate.
        #[arg(long, default_value_t = probe::DEFAULT_FREQUENCY_HZ)]
        frequency_hz: f64,
    },
}

impl Measurement {
    /// Expand and validate every point, including low-frequency window extensions.
    pub fn plans(&self, options: impl Into<probe::Options>) -> Result<Vec<Plan>, Diagnostic> {
        let options = options.into();
        let settings = options.generated();
        let invalid = || {
            Diagnostic::invalid(
                "invalid_grid",
                format!(
                    "expected 1–{MAX_POINTS} listed points or 2–{MAX_POINTS} log points with 0 < from-hz < to-hz"
                ),
            )
        };
        let tone = |frequency_hz, level_dbfs_peak| {
            Plan::new(
                settings,
                Probe::Tone {
                    frequency_hz,
                    level_dbfs_peak,
                },
            )
        };
        let plans = match self {
            Self::Single(single) => vec![single.clone().plan(options)?],
            Self::Delay(pulse) => pulse.plans(settings)?.into(),
            Self::Response(Response {
                frequencies_hz,
                from_hz,
                to_hz,
                points,
                level_dbfs_peak,
            }) => {
                let at = |hz| tone(hz, *level_dbfs_peak);
                match (*from_hz, *to_hz, *points) {
                    (None, None, None) if (1..=MAX_POINTS).contains(&frequencies_hz.len()) => {
                        frequencies_hz
                            .iter()
                            .copied()
                            .map(at)
                            .collect::<Result<Vec<_>, _>>()?
                    }
                    (Some(lo), Some(hi), Some(n))
                        if frequencies_hz.is_empty()
                            && (2..=MAX_POINTS).contains(&n)
                            && lo > 0.0
                            && hi > lo =>
                    {
                        let mut grid = Vec::with_capacity(n);
                        grid.push(at(lo)?);
                        let last = at(hi)?;
                        let mut previous = lo;
                        for i in 1..n - 1 {
                            let hz = lo * (hi / lo).powf(i as f64 / (n - 1) as f64);
                            if hz <= previous || hz >= hi {
                                return Err(invalid());
                            }
                            grid.push(at(hz)?);
                            previous = hz;
                        }
                        grid.push(last);
                        grid
                    }
                    _ => return Err(invalid()),
                }
            }
            Self::Transfer {
                levels_dbfs_peak,
                frequency_hz,
            }
            | Self::Distortion(Distortion {
                levels_dbfs_peak,
                frequency_hz,
                ..
            }) => {
                if !(1..=MAX_POINTS).contains(&levels_dbfs_peak.len()) {
                    return Err(invalid());
                }
                levels_dbfs_peak
                    .iter()
                    .map(|&level| {
                        let mut plan = tone(*frequency_hz, level)?;
                        if let Self::Distortion(Distortion {
                            band_from_hz,
                            band_to_hz,
                            max_order,
                            ..
                        }) = self
                        {
                            plan.distortion = Some(Box::new(crate::distortion::AnalysisPlan::new(
                                &plan,
                                *band_from_hz,
                                *band_to_hz,
                                *max_order,
                            )?));
                        }
                        Ok(plan)
                    })
                    .collect::<Result<Vec<_>, Diagnostic>>()?
            }
        };
        if plans.iter().map(|p| p.measurement.end).sum::<usize>() > STIMULUS_BUDGET {
            return Err(Diagnostic::invalid(
                "frame_budget",
                format!("total settling + measurement exceeds {STIMULUS_BUDGET} frames"),
            ));
        }
        Ok(plans)
    }
}

#[derive(Serialize)]
pub(crate) struct Fundamental {
    pub channel: &'static str,
    pub fundamental_gain_db: Option<f64>,
    pub unavailable: Option<Unavailable>,
}

#[derive(Serialize)]
struct Point {
    #[serde(flatten)]
    tone: probe::Report,
    #[serde(skip_serializing_if = "Option::is_none")]
    fundamental: Option<Vec<Fundamental>>,
}

pub(crate) fn fit_channels(tone: &probe::Report, audio: &probe::Audio) -> Vec<Fundamental> {
    let plan = &tone.plan;
    let Probe::Tone { frequency_hz, .. } = plan.probe else {
        unreachable!()
    };
    let input = &audio.input[0][plan.measurement.clone()];
    let window = plan.output_window(tone.latency_frames as usize);
    let analysis = tone
        .analysis
        .as_ref()
        .expect("rendered audio was validated");
    analysis
        .channels
        .iter()
        .zip(&audio.output)
        .map(|(row, samples)| {
            // A fault anywhere in the raw channel invalidates even a clean fit window.
            let result = if row.output.is_some() {
                fundamental_gain_db(
                    input,
                    &samples[window.clone()],
                    plan.settings.sample_rate_hz,
                    frequency_hz,
                )
            } else {
                Err(Unavailable::InvalidAudio)
            };
            Fundamental {
                channel: row.channel,
                fundamental_gain_db: result.as_ref().ok().copied(),
                unavailable: result.err(),
            }
        })
        .collect()
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Curve {
    Response,
    Transfer,
    Distortion,
}

impl std::fmt::Display for Curve {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Response => "response",
            Self::Transfer => "transfer",
            Self::Distortion => "distortion",
        })
    }
}

#[derive(Serialize)]
pub struct Report {
    curve: Curve,
    #[serde(skip_serializing_if = "Option::is_none")]
    floor_dbfs_peak: Option<f64>,
    points: Vec<Point>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Diagnostic>,
}

// Compare by ID, not parameter order, display text or read-only meters.
pub(crate) fn verify_point(
    tone: &probe::Report,
    first: Option<&probe::Report>,
) -> Result<(), Diagnostic> {
    if tone.analysis.is_none() {
        return Err(Diagnostic::invalid(
            "unavailable_window",
            "no audio returned",
        ));
    }
    let mut positions = probe::editable_controls(&tone.parameters)?;
    let Some(first) = first else { return Ok(()) };
    let plugin = &first.plugin;
    if plugin.binary_sha256 != tone.plugin.binary_sha256 || plugin.class_id != tone.plugin.class_id
    {
        return Err(Diagnostic::invalid(
            "plugin_changed",
            "binary or class differs from point 1",
        ));
    }
    for p in first.parameters.iter().filter(|p| p.editable) {
        if positions
            .remove(&p.id)
            .and_then(|current| current.effective_normalized)
            != p.effective_normalized
        {
            return Err(Diagnostic::invalid(
                "readback_mismatch",
                format!(
                    "effective position for #{} {} differs from point 1",
                    p.id, p.title
                ),
            ));
        }
    }
    if let Some(id) = positions.keys().next() {
        return Err(Diagnostic::invalid(
            "readback_mismatch",
            format!("control #{id} absent at point 1"),
        ));
    }
    Ok(())
}

// Non-finite samples are reported separately as invalid audio. A clean
// distortion point needs a reference but need not have any resolved harmonics.
pub(crate) fn unavailable_channel(
    tone: &probe::Report,
    fundamental: Option<&[Fundamental]>,
) -> Option<&'static str> {
    let analysis = tone.analysis.as_ref()?;
    if let Some(outputs) = &analysis.distortion {
        return outputs
            .iter()
            .zip(&analysis.channels)
            .find(|(o, row)| row.output.is_some() && o.fundamental_dbfs_peak.is_none())
            .map(|(o, _)| o.channel);
    }
    match fundamental {
        Some(fits) => fits
            .iter()
            .find(|fit| {
                matches!(
                    fit.unavailable,
                    Some(Unavailable::BelowFloor | Unavailable::IllConditioned)
                )
            })
            .map(|fit| fit.channel),
        None => analysis
            .channels
            .iter()
            .find(|row| row.non_finite_count == 0 && row.gain_db.is_none())
            .map(|row| row.channel),
    }
}

pub fn run(
    path: &Path,
    class_id: Option<&str>,
    settings: Settings,
    measurement: Measurement,
    controls: Overrides,
) -> Result<Report, Diagnostic> {
    run_with_artifacts(
        path,
        class_id,
        settings,
        measurement,
        controls,
        &mut Default::default(),
    )
}

pub fn run_with_artifacts(
    path: &Path,
    class_id: Option<&str>,
    settings: Settings,
    measurement: Measurement,
    controls: Overrides,
    artifacts: &mut crate::artifacts::Artifacts,
) -> Result<Report, Diagnostic> {
    let plans = measurement.plans(settings)?;
    let requests = controls.requests()?;
    let (curve, floor_dbfs_peak) = match measurement {
        Measurement::Response(_) => (Curve::Response, Some(FLOOR_DBFS_PEAK)),
        Measurement::Transfer { .. } => (Curve::Transfer, None),
        Measurement::Distortion(_) => (Curve::Distortion, None),
        Measurement::Single(_) | Measurement::Delay(_) => {
            return Err(Diagnostic::invalid("usage", "expected a curve"));
        }
    };
    let mut report = Report {
        curve,
        floor_dbfs_peak,
        points: Vec::with_capacity(plans.len()),
        error: None,
    };
    let mut failed_probe = None;
    for (index, plan) in plans.into_iter().enumerate() {
        let stimulus = plan.probe;
        let (mut tone, audio) = match probe::render(path, class_id, plan, &requests) {
            Ok(rendered) => rendered,
            Err(mut error) => {
                error.message = format!("point {}: {}", index + 1, error.message);
                if index == 0 {
                    return Err(error);
                }
                failed_probe = Some(stimulus);
                report.error = Some(error);
                break;
            }
        };
        if tone.rejection.is_none() {
            tone.rejection = verify_point(&tone, report.points.first().map(|p| &p.tone)).err();
        }
        artifacts.invalid_audio(index + 1, &tone, audio.as_ref());
        let fundamental = match (&measurement, audio) {
            (Measurement::Response(_), Some(audio)) => Some(fit_channels(&tone, &audio)),
            _ => None,
        };
        report.error = tone.rejection.as_ref().map(|error| Diagnostic {
            kind: error.kind,
            message: format!("point {}: {}", index + 1, error.message),
            exit: error.exit,
        });
        report.points.push(Point { tone, fundamental });
        if report.error.is_some() {
            break;
        }
    }
    // A floor or a silent output doesn't invalidate the other points. Finish
    // the grid, but never report success for an unavailable primary metric.
    if report.error.is_none() {
        for (index, point) in report.points.iter().enumerate() {
            if let Some(channel) = unavailable_channel(&point.tone, point.fundamental.as_deref()) {
                let (kind, reason) = match curve {
                    Curve::Distortion => (
                        "unavailable_fundamental",
                        "output fundamental unresolved or below floor",
                    ),
                    Curve::Response => ("unavailable_gain", "response gain unavailable"),
                    Curve::Transfer => ("unavailable_gain", "transfer gain unavailable"),
                };
                report.error = Some(Diagnostic::invalid(
                    kind,
                    format!("point {}: {channel} {reason}", index + 1),
                ));
                break;
            }
        }
    }
    artifacts.plot(
        1,
        curve,
        report
            .points
            .iter()
            .map(|p| plot::Point::Measured {
                tone: &p.tone,
                fundamental: p.fundamental.as_deref(),
                checks: &[],
            })
            .chain(failed_probe.map(plot::Point::Gap)),
    );
    Ok(report)
}

impl Report {
    pub fn resolved(&self) -> Vec<crate::artifacts::Resolved<'_>> {
        self.points
            .iter()
            .enumerate()
            .map(|(i, point)| crate::artifacts::Resolved::new(1, i + 1, &point.tone))
            .collect()
    }

    pub fn exit_code(&self) -> u8 {
        if let Some(error) = &self.error {
            return error.exit;
        }
        u8::from(self.points.iter().any(|p| {
            p.tone
                .analysis
                .as_ref()
                .is_some_and(|a| a.first_non_finite.is_some())
        }))
    }

    pub fn print(&self) {
        let first = &self.points[0].tone;
        println!(
            "{}  {}  {}  {}",
            self.curve,
            first.plugin.name,
            first.plugin.class_id,
            first.plugin.bundle.display()
        );
        if let Some(floor) = self.floor_dbfs_peak {
            println!("Sine/cosine/DC fit, floor {floor} dBFS peak");
        }
        if let Some(error) = &self.error {
            eprintln!("{}: {}", error.kind, error.message);
        }
        for point in &self.points {
            let tone = &point.tone;
            let Probe::Tone {
                frequency_hz,
                level_dbfs_peak,
            } = tone.plan.probe
            else {
                unreachable!()
            };
            let window = &tone.plan.measurement;
            println!(
                "{frequency_hz} Hz at {level_dbfs_peak} dBFS peak  frames [{}, {}) at {} Hz  latency {} frames",
                window.start, window.end, tone.plan.settings.sample_rate_hz, tone.latency_frames
            );
            for p in &tone.parameters {
                if let Some(setting) = &p.setting {
                    println!(
                        "  {} → {}, effective {} ({})",
                        setting.original.request,
                        setting.resolved_normalized,
                        p.effective_normalized
                            .map_or_else(|| "unknown".into(), |v| v.to_string()),
                        p.display.as_deref().unwrap_or("unknown")
                    );
                }
            }
            for message in &tone.diagnostics {
                eprintln!("{message}");
            }
            let Some(analysis) = &tone.analysis else {
                println!("  Not rendered: rejected settings");
                continue;
            };
            if let Some(fault) = &analysis.first_non_finite {
                eprintln!(
                    "non_finite_output: {} at frame {} (raw frame {})",
                    fault.channel, fault.frame, fault.raw_frame
                );
            }
            if let (Some(plan), Some(outputs)) = (&tone.plan.distortion, &analysis.distortion) {
                plan.print(outputs);
            }
            for (i, row) in analysis.channels.iter().enumerate() {
                print!(
                    "  {}: input RMS {:.3} dBFS  ",
                    row.channel, row.input.rms_dbfs
                );
                match row.output {
                    Some(output) => print!("output RMS {:.3} dBFS", output.rms_dbfs),
                    None => print!(
                        "invalid output ({} non-finite samples)",
                        row.non_finite_count
                    ),
                }
                if let Some(gain) = row.gain_db {
                    print!("  RMS gain {gain:+.3} dB");
                } else {
                    print!("  RMS gain unavailable");
                }
                if let Some(fits) = &point.fundamental {
                    let fit = &fits[i];
                    if let Some(gain) = fit.fundamental_gain_db {
                        print!("  fundamental gain {gain:+.3} dB");
                    } else if let Some(reason) = &fit.unavailable {
                        let message = match reason {
                            Unavailable::BelowFloor => "below floor",
                            Unavailable::IllConditioned => "ill-conditioned fit",
                            Unavailable::InvalidAudio => "invalid audio",
                        };
                        print!("  fundamental gain unavailable ({message})");
                    }
                }
                println!();
            }
        }
    }
}
