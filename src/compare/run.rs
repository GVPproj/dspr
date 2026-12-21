//! One prepared input, two independent host lifetimes. A failed side remains
//! visible, but only a complete, compatible pair can produce differences.

use super::mapping::{self, Mapping, Role, Row};
use super::{
    Channel, ChannelComparison, Observation, Response, WindowSpec, Windows, compare, distortion,
    plot, response, validate_pair, window,
};
use crate::artifacts::{Artifacts, Resolved};
use crate::controls::Overrides;
use crate::curve::{self, Measurement};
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
    /// Save report, settings, comparison SVGs and any non-finite audio pairs in a new or empty directory.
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

#[derive(Args)]
#[group(skip)]
struct WindowArgs {
    /// Also report residuals, both levels and stereo M/S by input window (up to 8192 windows; retain partial ends).
    #[arg(long)]
    window_frames: Option<usize>,
    /// Window start spacing in frames, at most the window length (default: nonoverlapping).
    #[arg(long, requires = "window_frames")]
    hop_frames: Option<usize>,
    /// Locate the first residual RMS strictly above this dBFS value (default: -60). Not a pass/fail limit.
    #[arg(long, requires = "window_frames", allow_hyphen_values = true)]
    residual_threshold_dbfs: Option<f64>,
}

impl WindowArgs {
    fn spec(&self) -> Option<WindowSpec> {
        self.window_frames.map(|window_frames| WindowSpec {
            window_frames,
            hop_frames: self.hop_frames.unwrap_or(window_frames),
            residual_threshold_dbfs: self.residual_threshold_dbfs.unwrap_or(-60.),
        })
    }
}

#[derive(Subcommand)]
enum Input {
    /// Share one phase-zero sine, measuring at least ten cycles.
    #[group(id = "ComparisonTone")]
    Tone {
        #[command(flatten)]
        tone: probe::Tone,
        #[command(flatten)]
        windows: WindowArgs,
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
        windows: WindowArgs,
        #[command(flatten)]
        mapping: Mapping,
    },
    /// Compare signed pitch deviation, amplitude and wrapped phase at the same carrier timestamps.
    /// Up to 60 seconds. Below 95% matched eligible rows on any trace, keep partial evidence and exit 2.
    #[group(id = "ComparisonModulation")]
    Modulation {
        #[command(flatten)]
        modulation: crate::modulation::Modulation,
        #[command(flatten)]
        mapping: Mapping,
    },
    /// Compare dominant absolute pulse peak lags (including prompt), not track IDs.
    /// Near-ties are gaps. Less than 95% coverage on any output exits 2.
    #[group(id = "ComparisonMotion")]
    Motion {
        #[command(flatten)]
        motion: crate::motion::Motion,
        #[command(flatten)]
        options: crate::motion::Options,
        #[command(flatten)]
        mapping: Mapping,
    },
    /// Compare supported delay lags at identical timestamps on seeded noise or --wav.
    /// Ambiguous rows remain gaps. Below 95% eligible coverage, exit 2.
    Trajectory {
        #[command(flatten)]
        request: crate::trajectory::Request,
        /// Also compare residual and stereo levels with the same window and hop, retaining partial ends.
        #[arg(long)]
        residual: bool,
        /// Locate the first residual RMS strictly above this dBFS value (default: -60).
        #[arg(long, requires = "residual", allow_hyphen_values = true)]
        residual_threshold_dbfs: Option<f64>,
        #[command(flatten)]
        mapping: Mapping,
    },
    /// Compare fundamental gain on a list or logarithmic grid of fresh tones.
    ///
    /// Equal weight per requested frequency. Missing fits (floor −120 dBFS
    /// peak) leave gaps and exit 2. Up to 256 points, 28,800,000 frames per build.
    #[group(id = "ComparisonResponse")]
    Response {
        #[command(flatten)]
        args: curve::Response,
        #[command(flatten)]
        mapping: Mapping,
    },
    /// Compare H1 gain on matched FFT bins of one seeded noise render per build.
    ///
    /// Equal weight per bin. Set --band-from-hz and --band-to-hz inside the
    /// source band. Missing gains leave gaps and exit 2. Phase and delay
    /// differences require reliable estimates on both sides.
    #[command(
        mut_arg("band_from_hz", |a| a.default_value("20")),
        mut_arg("band_to_hz", |a| a.default_value("20000").help("Include bin centers through this frequency in Hz."))
    )]
    Noise {
        #[command(flatten)]
        noise: crate::noise::Noise,
        #[command(flatten)]
        fft: crate::spectrum::Options,
        #[command(flatten)]
        mapping: Mapping,
    },
    /// Compare coherent fundamental gain, THD, THD+N and harmonics by drive.
    ///
    /// One rectangular FFT per point. Include H2 below Nyquist. Unresolved
    /// lines are unavailable, not zero. Up to 256 levels, 28,800,000 frames
    /// per build. Percentages differ in percentage points, levels in dB.
    #[group(id = "ComparisonDistortion")]
    Distortion {
        #[command(flatten)]
        args: curve::Distortion,
        #[command(flatten)]
        mapping: Mapping,
    },
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Kind {
    Response,
    Noise,
    Distortion,
}

#[derive(Serialize)]
pub struct Report(Results);

#[derive(Serialize)]
#[serde(untagged)]
enum Results {
    Samples(Box<Point>),
    Series {
        comparison: Kind,
        points: Vec<Point>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        summary: Vec<response::Summary>,
    },
}

#[derive(Serialize)]
pub(super) struct Point {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency_hz: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level_dbfs_peak: Option<f64>,
    reference: Side,
    candidate: Side,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    control_map: Vec<Row>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    channels: Vec<ChannelComparison>,
    #[serde(skip_serializing_if = "Option::is_none")]
    windows: Option<Windows>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    traces: Vec<super::Trace>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub response: Vec<Response>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub distortion: Vec<distortion::Channel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Diagnostic>,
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
    audio: Option<probe::Audio>,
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
        let windows = match &self.input {
            Input::Tone { windows, .. } | Input::Wav { windows, .. } => windows.spec(),
            Input::Trajectory {
                request,
                residual: true,
                residual_threshold_dbfs,
                ..
            } => Some(WindowSpec {
                window_frames: request.options.window_frames,
                hop_frames: request.options.hop_frames,
                residual_threshold_dbfs: residual_threshold_dbfs.unwrap_or(-60.),
            }),
            _ => None,
        };
        let (kind, measurement, mapping) = match self.input {
            Input::Tone { tone, mapping, .. } => {
                (None, Measurement::Single(Single::Tone(tone)), mapping)
            }
            Input::Wav { path, mapping, .. } => {
                (None, Measurement::Single(Single::Wav { path }), mapping)
            }
            Input::Modulation {
                modulation,
                mapping,
            } => (
                None,
                Measurement::Single(Single::Modulation(modulation)),
                mapping,
            ),
            Input::Motion {
                motion,
                options,
                mapping,
            } => (
                None,
                Measurement::Single(Single::Motion { motion, options }),
                mapping,
            ),
            Input::Trajectory {
                request, mapping, ..
            } => (
                None,
                Measurement::Single(Single::Trajectory(request)),
                mapping,
            ),
            Input::Noise {
                noise,
                fft,
                mapping,
            } => (
                Some(Kind::Noise),
                Measurement::Single(Single::Noise { noise, fft }),
                mapping,
            ),
            Input::Response { args, mapping } => {
                (Some(Kind::Response), Measurement::Response(args), mapping)
            }
            Input::Distortion { args, mapping } => (
                Some(Kind::Distortion),
                Measurement::Distortion(args),
                mapping,
            ),
        };
        let (plans, (requests, rows)) = both(
            measurement.plans(self.settings),
            self.mapping.prepare(mapping, self.controls),
        )?;
        if matches!(plans[0].probe, probe::Probe::Modulation(_))
            && plans[0].measurement.len() > 60 * plans[0].settings.sample_rate_hz as usize
        {
            return Err(Diagnostic::invalid(
                "frame_budget",
                "compare modulation supports up to 60 seconds of measurements",
            ));
        }
        if let Some(spec) = windows {
            spec.validate(plans[0].measurement.len())?;
        }
        let mut summary = match kind {
            Some(Kind::Response | Kind::Noise) => response::grid(&plans),
            _ => vec![],
        };
        let mut points = Vec::with_capacity(plans.len());
        for (i, plan) in plans.into_iter().enumerate() {
            let stimulus = plan.probe;
            let ([a, b], digest) = plan.pair()?;
            let mut control_map = rows.clone();
            let mut render = |role: Role, path: &Path, class: Option<&str>, plan: probe::Plan| {
                let frames = plan
                    .source
                    .as_ref()
                    .map_or(plan.measurement.end, |s| s.frames);
                match probe::render(path, class, plan, &requests[role as usize]) {
                    Err(error) => Attempt {
                        side: Side::Failed { error },
                        audio: None,
                    },
                    Ok((report, audio)) => {
                        artifacts.invalid_audio(2 * i + role.point(), &report, audio.as_ref());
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
                        Attempt { side, audio }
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
            let mut point = Point {
                frequency_hz: None,
                level_dbfs_peak: None,
                reference: reference.side,
                candidate: candidate.side,
                control_map,
                channels: vec![],
                windows: None,
                traces: vec![],
                response: vec![],
                distortion: vec![],
                error: None,
            };
            if kind.is_some()
                && let probe::Probe::Tone {
                    frequency_hz,
                    level_dbfs_peak,
                } = stimulus
            {
                point.frequency_hz = Some(frequency_hz);
                point.level_dbfs_peak = Some(level_dbfs_peak);
            }
            point.error = point
                .analyze(
                    kind,
                    windows,
                    &points,
                    reference.audio.as_ref(),
                    candidate.audio.as_ref(),
                )
                .err();
            if kind.is_none() {
                plot::time(artifacts, &point.traces, point.windows.as_ref());
                return Ok(Report(Results::Samples(Box::new(point))));
            }
            points.push(point);
        }
        let comparison = kind.expect("non-empty sample plans return after one pair");
        for channel in &mut summary {
            channel.score(points.iter().flat_map(|p| &p.response));
        }
        plot::save(artifacts, comparison, &points);
        Ok(Report(Results::Series {
            comparison,
            points,
            summary,
        }))
    }
}

impl Point {
    fn analyze(
        &mut self,
        kind: Option<Kind>,
        windows: Option<WindowSpec>,
        previous: &[Point],
        first: Option<&probe::Audio>,
        second: Option<&probe::Audio>,
    ) -> Result<(), Diagnostic> {
        // Each side is anchored independently to its first rendered observation.
        // A failed point must never reset the identity or control baseline.
        let baseline = |side: fn(&Point) -> &Side| previous.iter().find_map(|p| side(p).rendered());
        let (reference, candidate) = both(
            self.reference
                .check("reference", first, baseline(|p| &p.reference), kind),
            self.candidate
                .check("candidate", second, baseline(|p| &p.candidate), kind),
        )?;
        let (a, b) = (reference.report, candidate.report);
        if self.control_map.is_empty() {
            verify_controls(&a.parameters, &b.parameters)?;
        } else {
            mapping::verify(&self.control_map, &a.parameters, &b.parameters)?;
        }
        let (left, right) = (&reference.observation, &candidate.observation);
        let Some(kind) = kind else {
            self.channels = compare(left, right)?;
            self.windows = windows.map(|spec| window::measure_valid_pair(left, right, spec));
            self.traces =
                super::compare_traces(a.analysis.as_ref().unwrap(), b.analysis.as_ref().unwrap())?;
            if let Some(t) = self.traces.iter().find(|t| !t.coverage_ok) {
                return Err(Diagnostic::invalid(
                    "low_coverage",
                    format!(
                        "{} → {} {}: matched {}/{} eligible timestamps; require at least one and 95% coverage",
                        t.input,
                        t.channel,
                        t.metric.label(),
                        t.matched,
                        t.eligible
                    ),
                ));
            }
            return Ok(());
        };

        // A finite channel can lack a primary reading even when another channel
        // has invalid audio. Check each side independently, but never subtract
        // an invalid pair. Missing readings alone still allow partial rows.
        let readings = both(
            reference.check_primary(kind, "reference"),
            candidate.check_primary(kind, "candidate"),
        );
        let comparison = validate_pair(left, right).and_then(|()| {
            match kind {
                Kind::Response => {
                    self.response = response::stepped(
                        self.frequency_hz.unwrap(),
                        reference.fits,
                        candidate.fits,
                    )
                }
                Kind::Noise => self.response = response::noise(a, b)?,
                Kind::Distortion => self.distortion = distortion::compare(a, b)?,
            }
            Ok(())
        });
        both(comparison, readings).map(|_| ())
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

struct Render<'a> {
    report: &'a probe::Report,
    observation: Observation<'a>,
    // Only stepped tones need an additional fit beyond the probe analysis.
    fits: Vec<curve::Fundamental>,
}

impl Render<'_> {
    fn check_primary(&self, kind: Kind, side: &str) -> Result<(), Diagnostic> {
        let missing_gain = |channel: &str, hz: f64| {
            Diagnostic::invalid(
                "unavailable_gain",
                format!("{side} {channel}: incomplete coverage; gain unavailable at {hz} Hz"),
            )
        };
        match kind {
            Kind::Response => {
                if let Some(channel) = curve::unavailable_channel(self.report, Some(&self.fits))
                    && let probe::Probe::Tone { frequency_hz, .. } = self.report.plan.probe
                {
                    return Err(missing_gain(channel, frequency_hz));
                }
            }
            Kind::Noise => {
                // Invalid channels have no response; only actual bins can be unavailable.
                let analysis = self.report.analysis.as_ref().expect("checked render");
                let Some(spectrum) = &analysis.spectrum else {
                    return Err(Diagnostic::invalid(
                        "unavailable_window",
                        "missing H1 analysis",
                    ));
                };
                for output in &spectrum.outputs {
                    if let Some(bins) = &output.response
                        && let Some(bin) = bins.iter().find(|b| b.gain_db.is_none())
                    {
                        return Err(missing_gain(output.channel, bin.frequency_hz));
                    }
                }
            }
            Kind::Distortion => {
                if let Some(channel) = curve::unavailable_channel(self.report, None) {
                    return Err(Diagnostic::invalid(
                        "unavailable_fundamental",
                        format!("{side} {channel}: output fundamental unresolved or below floor"),
                    ));
                }
            }
        }
        Ok(())
    }
}

impl Side {
    fn rendered(&self) -> Option<&probe::Report> {
        match self {
            Self::Observed { report, .. }
                if report.analysis.is_some() && report.rejection.is_none() =>
            {
                Some(report)
            }
            _ => None,
        }
    }

    fn check<'a>(
        &'a self,
        name: &str,
        audio: Option<&'a probe::Audio>,
        baseline: Option<&probe::Report>,
        kind: Option<Kind>,
    ) -> Result<Render<'a>, Diagnostic> {
        let failure = |error: &Diagnostic| Diagnostic {
            kind: error.kind,
            message: format!("{name}: {}", error.message),
            exit: error.exit,
        };
        let report = match self {
            Side::Failed { error } => return Err(failure(error)),
            Side::Observed { report, .. } => report.as_ref(),
        };
        if let Some(error) = &report.rejection {
            return Err(failure(error));
        }
        let audio = audio.filter(|_| report.analysis.is_some()).ok_or_else(|| {
            Diagnostic::invalid("unavailable_window", format!("{name}: missing output"))
        })?;
        if let Some(first) = baseline {
            curve::verify_point(report, Some(first)).map_err(|e| failure(&e))?;
            verify_controls(&first.parameters, &report.parameters).map_err(|e| failure(&e))?;
        }
        Ok(Render {
            report,
            observation: self.observation(report, audio),
            fits: if matches!(kind, Some(Kind::Response)) {
                curve::fit_channels(report, audio)
            } else {
                vec![]
            },
        })
    }

    fn observation<'a>(
        &'a self,
        report: &'a probe::Report,
        audio: &'a probe::Audio,
    ) -> Observation<'a> {
        let Self::Observed {
            sample_sha256,
            frames,
            ..
        } = self
        else {
            unreachable!()
        };
        let plan = &report.plan;
        let channels = report
            .analysis
            .as_ref()
            .unwrap()
            .channels
            .iter()
            .zip(&audio.output)
            .map(|(metrics, samples)| Channel {
                metrics,
                // Raw lengths and every input sample were checked by analyze_channels.
                output: &samples[report.latency_frames as usize..],
            })
            .collect();
        Observation {
            sample_sha256,
            frames: *frames,
            sample_rate_hz: plan.settings.sample_rate_hz,
            layout: plan.settings.layout,
            settling: plan.settling.clone(),
            measurement: plan.measurement.clone(),
            channels,
        }
    }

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
        } else if let probe::Probe::Noise(n) = report.plan.probe {
            println!(
                "  {:?} noise {}–{} Hz  seed {}  {} dBFS RMS",
                n.color, n.from_hz, n.to_hz, n.seed, n.level_dbfs_rms
            );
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
    fn points(&self) -> &[Point] {
        match &self.0 {
            Results::Samples(point) => std::slice::from_ref(point),
            Results::Series { points, .. } => points,
        }
    }

    pub fn resolved(&self) -> Vec<Resolved<'_>> {
        self.points()
            .iter()
            .flat_map(|p| [&p.reference, &p.candidate])
            .enumerate()
            .filter_map(|(i, side)| match side {
                Side::Observed { report, .. } => Some(Resolved::new(1, i + 1, report)),
                Side::Failed { .. } => None,
            })
            .collect()
    }

    pub fn exit_code(&self) -> u8 {
        self.points()
            .iter()
            .filter_map(|p| p.error.as_ref().map(|e| e.exit))
            .max()
            .unwrap_or(0)
    }

    pub fn print(&self) {
        match &self.0 {
            Results::Samples(point) => point.print(),
            Results::Series {
                comparison,
                points,
                summary,
            } => {
                let title = match comparison {
                    Kind::Response => "Stepped fundamental gain",
                    Kind::Noise => "Noise H1 gain",
                    Kind::Distortion => "Coherent distortion",
                };
                println!("{title}: candidate minus reference");
                for (i, point) in points.iter().enumerate() {
                    println!("Point {}/{}", i + 1, points.len());
                    point.print();
                }
                for channel in summary {
                    channel.print();
                }
            }
        }
    }
}

impl Point {
    fn print(&self) {
        self.reference.print("reference");
        self.candidate.print("candidate");
        for (i, row) in self.control_map.iter().enumerate() {
            println!("map row {}: {}", i + 1, row.describe());
        }
        if let Some(error) = &self.error {
            eprintln!("{}: {}", error.kind, error.message);
        }
        for t in &self.traces {
            println!(
                "{} → {} {}: {} matched / {} eligible / {} total",
                t.input,
                t.channel,
                t.metric.label(),
                t.matched,
                t.eligible,
                t.total
            );
            if let Some(e) = &t.errors {
                println!(
                    "  absolute error: median {:.6} · p95 {:.6} · worst {:.6} at frame {}",
                    e.median_abs, e.p95_abs, e.worst_abs, e.worst_frame
                );
                if let Some(row) = t.rows.iter().find(|r| r.frame == e.worst_frame)
                    && let super::Reading {
                        reference: Some(a),
                        candidate: Some(b),
                        delta: Some(delta),
                        ..
                    } = row.reading
                {
                    println!(
                        "  at worst frame: reference {a:.6} · candidate {b:.6} · Δ {delta:+.6}"
                    );
                }
            }
        }
        if let Some(windows) = &self.windows {
            for c in &windows.channels {
                let first = c
                    .first_above_frame
                    .map_or_else(|| "none".into(), |f| f.to_string());
                println!(
                    "{}: first residual RMS above {} dBFS: {} · worst {:.6e} at input frame {}",
                    c.channel,
                    windows.spec.residual_threshold_dbfs,
                    first,
                    c.worst_rms,
                    c.worst_frame
                );
            }
        }
        for row in &self.response {
            row.print();
        }
        for row in &self.distortion {
            row.print();
        }
        if !self.channels.is_empty() {
            if self.control_map.is_empty() {
                println!("Matched controls. Candidate minus reference:");
            } else {
                println!("Verified control map. Candidate minus reference:");
            }
            for row in &self.channels {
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
