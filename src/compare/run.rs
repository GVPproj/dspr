//! One prepared input, two independent host lifetimes. A failed side remains
//! visible, but only a complete, compatible pair can produce differences.

mod grid;
mod scheduled;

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
use std::path::PathBuf;

#[derive(Args)]
pub struct Comparison {
    #[command(flatten)]
    builds: Builds,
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
struct Builds {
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
        schedule: scheduled::Options,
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
    /// Compare every delayed stereo packet by input, output and onset lag.
    ///
    /// Excite left then right in fresh instances. Pair only mutual unique
    /// nearest onsets; never align, match prompts or infer a match by order.
    /// Require a resolved pair per excitation and complete coverage. Missing,
    /// ambiguous or rejected returns retain partial evidence and exit 2.
    #[command(
        mut_arg("pulse_details", |a| a.hide(true)),
        after_help = "Example: dspr compare A.vst3 B.vst3 delay --lag-tolerance-frames 3 --measure-ms 1600 --gate left:left:11990:12090 --json"
    )]
    #[group(id = "ComparisonDelay")]
    Delay {
        #[command(flatten)]
        request: crate::delay::Request,
        /// Maximum absolute onset difference in frames, inclusive (0 for exact).
        #[arg(long)]
        lag_tolerance_frames: usize,
        #[command(flatten)]
        mapping: Mapping,
    },
    /// Compare pulse peak lags (including prompt), gated returns or local spectra.
    ///
    /// Peak ties are gaps. Spectrum weights each matched pulse/bin equally
    /// without requiring a resolved return. Below 95% on any selected output
    /// keep diagnostic results and exit 2. No track matching or alignment.
    #[command(
        after_help = "Example: dspr compare A.vst3 B.vst3 motion --metric spectrum --input left --output left --measure-ms 10000 --band-from-hz 100 --band-to-hz 16000 --json"
    )]
    #[group(id = "ComparisonMotion")]
    Motion {
        #[command(flatten)]
        motion: crate::motion::Motion,
        #[command(flatten)]
        options: crate::motion::Options,
        #[command(flatten)]
        spectral: super::spectrum::Options,
        #[command(flatten)]
        mapping: Mapping,
        #[command(flatten)]
        grid: grid::Options,
    },
    /// Compare supported lags at identical timestamps on seeded noise or --wav.
    /// A negative minimum includes leads after each build’s own latency removal.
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

#[derive(Clone, Copy)]
enum Mode {
    Samples(Option<WindowSpec>),
    Curve(Kind),
    Delay(usize),
    Spectrum(super::spectrum::Band),
}

#[derive(Serialize)]
pub struct Report(Results);

#[derive(Serialize)]
#[serde(untagged)]
enum Results {
    Samples(Box<Point>),
    Grid(grid::Report),
    Delay {
        comparison: &'static str,
        lag_tolerance_frames: usize,
        points: Vec<Point>,
    },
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
    #[serde(skip_serializing_if = "Option::is_none")]
    motion_spectrum: Option<super::spectrum::Summary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    delay: Option<super::DelayComparison>,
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
    pub fn run(mut self, artifacts: &mut Artifacts) -> Result<Report, Diagnostic> {
        if let Input::Motion { grid, .. } = &mut self.input
            && let Some(options) = grid.0.take()
        {
            return grid::run(self, options, artifacts);
        }
        let mut wav_schedule = None;
        let single =
            |probe, mapping, windows| (Mode::Samples(windows), Measurement::Single(probe), mapping);
        let (mode, measurement, mapping) = match self.input {
            Input::Delay {
                mut request,
                lag_tolerance_frames,
                mapping,
            } => {
                request.options.pulse_details = true;
                (
                    Mode::Delay(lag_tolerance_frames),
                    Measurement::Delay(request),
                    mapping,
                )
            }
            Input::Tone {
                tone,
                mapping,
                windows,
            } => single(Single::Tone(tone), mapping, windows.spec()),
            Input::Wav {
                path,
                mapping,
                windows,
                schedule,
            } => {
                wav_schedule = Some(schedule);
                single(Single::Wav { path }, mapping, windows.spec())
            }
            Input::Modulation {
                modulation,
                mapping,
            } => single(Single::Modulation(modulation), mapping, None),
            Input::Motion {
                motion,
                options,
                spectral,
                mapping,
                ..
            } => {
                let band = spectral.select(options.signed())?;
                (
                    band.map_or(Mode::Samples(None), Mode::Spectrum),
                    Measurement::Single(Single::Motion { motion, options }),
                    mapping,
                )
            }
            Input::Trajectory {
                request,
                mapping,
                residual,
                residual_threshold_dbfs,
            } => {
                let windows = residual.then_some(WindowSpec {
                    window_frames: request.options.window_frames,
                    hop_frames: request.options.hop_frames,
                    residual_threshold_dbfs: residual_threshold_dbfs.unwrap_or(-60.),
                });
                single(Single::Trajectory(request), mapping, windows)
            }
            Input::Noise {
                noise,
                fft,
                mapping,
            } => (
                Mode::Curve(Kind::Noise),
                Measurement::Single(Single::Noise { noise, fft }),
                mapping,
            ),
            Input::Response { args, mapping } => (
                Mode::Curve(Kind::Response),
                Measurement::Response(args),
                mapping,
            ),
            Input::Distortion { args, mapping } => (
                Mode::Curve(Kind::Distortion),
                Measurement::Distortion(args),
                mapping,
            ),
        };
        let (plans, (requests, rows)) = both(
            measurement.plans(self.settings),
            self.mapping.prepare(mapping, self.controls),
        )?;
        let changes = wav_schedule
            .map(|schedule| schedule.plan(&plans[0], !rows.is_empty()))
            .transpose()?
            .unwrap_or_default();
        let controls = ControlPlan {
            requests,
            rows,
            changes,
        };
        if matches!(plans[0].probe, probe::Probe::Modulation(_))
            && plans[0].measurement.len() > 60 * plans[0].settings.sample_rate_hz as usize
        {
            return Err(Diagnostic::invalid(
                "frame_budget",
                "compare modulation supports up to 60 seconds of measurements",
            ));
        }
        if let Mode::Spectrum(band) = mode {
            band.prepare(&plans[0])?;
        }
        if let Mode::Samples(Some(spec)) = mode {
            spec.validate(plans[0].measurement.len())?;
        }
        let mut summary = match mode {
            Mode::Curve(Kind::Response | Kind::Noise) => response::grid(&plans),
            _ => vec![],
        };
        let mut points = Vec::with_capacity(plans.len());
        for plan in plans {
            let point = self
                .builds
                .point(mode, plan, &controls, &points, artifacts)?;
            match mode {
                Mode::Spectrum(_) => {
                    if let Some(score) = &point.motion_spectrum {
                        let (plan, reference) = point.reference.motion();
                        let (_, candidate) = point.candidate.motion();
                        score.save(artifacts, plan, [reference, candidate]);
                    }
                    return Ok(Report(Results::Samples(Box::new(point))));
                }
                Mode::Samples(_) => {
                    plot::time(artifacts, &point.traces, point.windows.as_ref());
                    return Ok(Report(Results::Samples(Box::new(point))));
                }
                Mode::Delay(_) => {
                    for (role, side) in [
                        (Role::Reference, &point.reference),
                        (Role::Candidate, &point.candidate),
                    ] {
                        if let Some(report) = side.rendered() {
                            artifacts.delay_comparison_plot(role.name(), report);
                        }
                    }
                }
                Mode::Curve(_) => {}
            }
            points.push(point);
        }
        let comparison = match mode {
            Mode::Curve(kind) => kind,
            Mode::Delay(lag_tolerance_frames) => {
                return Ok(Report(Results::Delay {
                    comparison: "delay",
                    lag_tolerance_frames,
                    points,
                }));
            }
            Mode::Samples(_) | Mode::Spectrum(_) => {
                unreachable!("sample plans return after one pair")
            }
        };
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

struct ControlPlan {
    requests: [Vec<crate::controls::Request>; 2],
    rows: Vec<Row>,
    changes: [Vec<crate::schedule::Change>; 2],
}

impl Builds {
    fn point(
        &self,
        mode: Mode,
        plan: probe::Plan,
        controls: &ControlPlan,
        points: &[Point],
        artifacts: &mut Artifacts,
    ) -> Result<Point, Diagnostic> {
        let i = points.len();
        let stimulus = plan.probe;
        let frames = plan
            .source
            .as_ref()
            .map_or(plan.measurement.end, |s| s.frames);
        let ([mut a, mut b], digest) = plan.pair()?;
        let mut control_map = controls.rows.clone();
        let requests = &controls.requests;
        let [reference, candidate] = if controls.changes[0].is_empty() {
            [
                probe::render(
                    &self.reference,
                    self.reference_class_id.as_deref(),
                    a,
                    &requests[0],
                ),
                probe::render(
                    &self.candidate,
                    self.candidate_class_id.as_deref(),
                    b,
                    &requests[1],
                ),
            ]
        } else {
            [a.changes, b.changes] = controls.changes.clone();
            scheduled::render(self, [a, b], requests, control_map.clone())
        };
        let mut record = |role: Role, result: scheduled::Observation| match result {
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
        };
        let reference = record(Role::Reference, reference);
        let candidate = record(Role::Candidate, candidate);
        let mut point = Point {
            frequency_hz: None,
            level_dbfs_peak: None,
            reference: reference.side,
            candidate: candidate.side,
            control_map,
            channels: vec![],
            windows: None,
            traces: vec![],
            motion_spectrum: None,
            delay: None,
            response: vec![],
            distortion: vec![],
            error: None,
        };
        if matches!(mode, Mode::Curve(_))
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
                mode,
                points,
                reference.audio.as_ref(),
                candidate.audio.as_ref(),
            )
            .err();
        Ok(point)
    }
}

impl Point {
    fn analyze(
        &mut self,
        mode: Mode,
        previous: &[Point],
        first: Option<&probe::Audio>,
        second: Option<&probe::Audio>,
    ) -> Result<(), Diagnostic> {
        // Each side is anchored independently to its first rendered observation.
        // A failed point must never reset the identity or control baseline.
        let baseline = |side: fn(&Point) -> &Side| previous.iter().find_map(|p| side(p).rendered());
        let (reference, candidate) = both(
            self.reference
                .check("reference", first, baseline(|p| &p.reference), mode),
            self.candidate
                .check("candidate", second, baseline(|p| &p.candidate), mode),
        )?;
        let (a, b) = (reference.report, candidate.report);
        verify_initial(&self.control_map, &a.parameters, &b.parameters)?;
        scheduled::verify(
            &self.control_map,
            &a.plan.schedule,
            &b.plan.schedule,
            scheduled::Phase::Observed,
        )?;
        let (left, right) = (&reference.observation, &candidate.observation);
        let kind = match mode {
            Mode::Curve(kind) => kind,
            Mode::Delay(tolerance) => {
                fn capture(report: &probe::Report) -> &crate::delay::Capture {
                    report
                        .analysis
                        .as_ref()
                        .and_then(|a| a.delay.as_ref())
                        .expect("validated delay capture")
                }
                let (a, b) = (capture(a), capture(b));
                validate_pair(left, right).map_err(|e| super::delay::with_gate_error(a, b, e))?;
                let result = super::compare_delay(a, b, tolerance)?;
                let complete = result.complete;
                self.delay = Some(result);
                if !complete {
                    return Err(Diagnostic::invalid(
                        "low_coverage",
                        "incomplete delay comparison: check path coverage, rejected returns and requested gates",
                    ));
                }
                return Ok(());
            }
            Mode::Spectrum(band) => {
                validate_pair(left, right)?;
                let result = super::spectrum::compare(
                    &a.plan,
                    band,
                    a.analysis.as_ref().unwrap(),
                    b.analysis.as_ref().unwrap(),
                )?;
                let error = result.error();
                self.motion_spectrum = Some(result);
                return error.map_or(Ok(()), Err);
            }
            Mode::Samples(windows) => {
                self.channels = compare(left, right)?;
                self.windows = windows.map(|spec| window::measure_valid_pair(left, right, spec));
                self.traces = super::compare_traces(
                    a.analysis.as_ref().unwrap(),
                    b.analysis.as_ref().unwrap(),
                )?;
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
            }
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

fn verify_initial(
    rows: &[Row],
    a: &[EffectiveParameter],
    b: &[EffectiveParameter],
) -> Result<(), Diagnostic> {
    if rows.is_empty() {
        verify_controls(a, b)
    } else {
        mapping::verify(rows, a, b)
    }
}

// Match controls by host ID, not enumeration order. A new build can reuse an
// ID for a different control or resolve the same display request differently.
pub(super) fn verify_controls(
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
    fn motion(&self) -> (&probe::Plan, &crate::motion::Capture) {
        let report = self.rendered().expect("scored pulse pair");
        let capture = report
            .analysis
            .as_ref()
            .and_then(|a| a.motion.as_ref())
            .expect("validated motion capture");
        (&report.plan, capture)
    }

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
        &'a mut self,
        name: &str,
        audio: Option<&'a probe::Audio>,
        baseline: Option<&probe::Report>,
        mode: Mode,
    ) -> Result<Render<'a>, Diagnostic> {
        let failure = |error: &Diagnostic| Diagnostic {
            kind: error.kind,
            message: format!("{name}: {}", error.message),
            exit: error.exit,
        };
        let (report, sample_sha256, frames) = match self {
            Side::Failed { error } => return Err(failure(error)),
            Side::Observed {
                report,
                sample_sha256,
                frames,
                ..
            } => (report.as_mut(), sample_sha256, *frames),
        };
        // Delay retains the capture for diagnostics, but a rejected side
        // must never publish a feedback fit or a plot.
        if matches!(mode, Mode::Delay(_)) {
            report.verify_point(baseline);
        } else if report.rejection.is_none()
            && let Some(first) = baseline
        {
            if matches!(mode, Mode::Spectrum(_)) {
                grid::verify_identity(first, report).map_err(|e| failure(&e))?;
            } else {
                curve::verify_point(report, Some(first)).map_err(|e| failure(&e))?;
            }
        }
        if let Some(error) = &report.rejection {
            return Err(failure(error));
        }
        let audio = audio.filter(|_| report.analysis.is_some()).ok_or_else(|| {
            Diagnostic::invalid("unavailable_window", format!("{name}: missing output"))
        })?;
        if !matches!(mode, Mode::Spectrum(_))
            && let Some(first) = baseline
        {
            verify_controls(&first.parameters, &report.parameters).map_err(|e| failure(&e))?;
        }
        Ok(Render {
            report,
            observation: Self::observation(report, audio, sample_sha256, frames),
            fits: if matches!(mode, Mode::Curve(Kind::Response)) {
                curve::fit_channels(report, audio)
            } else {
                vec![]
            },
        })
    }

    fn observation<'a>(
        report: &'a probe::Report,
        audio: &'a probe::Audio,
        sample_sha256: &'a str,
        frames: usize,
    ) -> Observation<'a> {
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
            frames,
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
            if let Some(delay) = &analysis.delay {
                if report.rejection.is_some() {
                    println!("  rejected capture · diagnostic readings only");
                }
                delay.print();
            }
            if report.rejection.is_some() {
                return;
            }
            if let Some(capture) = &analysis.motion {
                capture.print_signed();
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
    fn points(&self) -> Box<dyn Iterator<Item = &Point> + '_> {
        match &self.0 {
            Results::Samples(point) => Box::new(std::iter::once(point.as_ref())),
            Results::Grid(grid) => Box::new(grid.points()),
            Results::Series { points, .. } | Results::Delay { points, .. } => {
                Box::new(points.iter())
            }
        }
    }

    pub fn resolved(&self) -> Vec<Resolved<'_>> {
        self.points()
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
            .filter_map(|p| p.error.as_ref().map(|e| e.exit))
            .max()
            .unwrap_or(0)
    }

    pub fn print(&self) {
        match &self.0 {
            Results::Samples(point) => point.print(),
            Results::Grid(grid) => grid.print(),
            Results::Delay {
                lag_tolerance_frames,
                points,
                ..
            } => {
                println!(
                    "Stereo delay: candidate minus reference · onset tolerance {lag_tolerance_frames} frames"
                );
                for point in points {
                    point.print();
                }
            }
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
        if let Some(delay) = &self.delay {
            delay.print();
        }
        if let Some(spectrum) = &self.motion_spectrum {
            spectrum.print();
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
