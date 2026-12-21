//! Preflight the whole suite, then run every case even after a failure.

mod metric;
mod spec;
pub(crate) use metric::DistortionMetric;
pub use metric::RequiredSignal;
use metric::{Metric, Scalar};
#[cfg(test)]
mod tests;

use crate::artifacts::{Artifacts, plot};
use crate::controls::Request;
use crate::curve::{self, Curve, Fundamental};
use crate::host::Diagnostic;
use crate::probe::{self, Plan, Probe};
use serde::Serialize;
use std::fmt::{self, Display};
use std::path::{Path, PathBuf};

struct Suite {
    path: PathBuf,
    class_id: Option<String>,
    requests: Vec<Request>,
    cases: Vec<Case>,
}

enum Case {
    Single {
        id: String,
        point: Box<Point>,
    },
    Delay {
        id: String,
        points: Box<[Point; 2]>,
    },
    Curve {
        id: String,
        curve: Curve,
        points: Vec<Point>,
    },
}

struct Point {
    plan: Plan,
    assertions: Vec<Assertion>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(untagged)]
pub(crate) enum Expected {
    Target {
        target: f64,
        tolerance: f64,
    },
    Bounds {
        #[serde(skip_serializing_if = "Option::is_none")]
        min: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        max: Option<f64>,
    },
}

impl Expected {
    pub(crate) fn bounds(self) -> (Option<f64>, Option<f64>) {
        match self {
            Self::Target { target, tolerance } => {
                (Some(target - tolerance), Some(target + tolerance))
            }
            Self::Bounds { min, max } => (min, max),
        }
    }

    // More observations can only increase a lower bound. It can already
    // exceed a ceiling or satisfy a minimum-only rule, but not prove a ceiling.
    fn decided_by_lower_bound(self, observed: f64) -> bool {
        match self.bounds() {
            (_, Some(max)) => observed > max,
            (Some(min), None) => observed >= min,
            (None, None) => unreachable!("at least one bound"),
        }
    }

    // A passing bound has zero error; a passing target can still have an offset.
    fn compare(self, actual: f64) -> (bool, f64) {
        let (min, max) = self.bounds();
        let lo = min.unwrap_or(f64::NEG_INFINITY);
        let hi = max.unwrap_or(f64::INFINITY);
        let reference = match self {
            Self::Target { target, .. } => target,
            Self::Bounds { .. } => actual.clamp(lo, hi),
        };
        ((lo..=hi).contains(&actual), actual - reference)
    }

    pub(crate) fn format_with<T: Display>(self, number: impl Fn(f64) -> T) -> String {
        match self {
            Self::Target { target, tolerance } => {
                format!("{} ± {}", number(target), number(tolerance))
            }
            Self::Bounds {
                min: Some(lo),
                max: Some(hi),
            } => {
                format!("min {}, max {}", number(lo), number(hi))
            }
            Self::Bounds { min: Some(lo), .. } => format!("min {}", number(lo)),
            Self::Bounds { max: Some(hi), .. } => format!("max {}", number(hi)),
            Self::Bounds {
                min: None,
                max: None,
            } => unreachable!("at least one bound"),
        }
    }
}

impl Display for Expected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format_with(|value| value))
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Pass,
    Fail,
    InvalidAudio,
    Unavailable,
    EnvironmentError,
    ExecutionError,
    NotRun,
}

impl Status {
    fn exit_code(self) -> u8 {
        match self {
            Self::Pass => 0,
            Self::Fail | Self::InvalidAudio => 1,
            Self::Unavailable | Self::EnvironmentError | Self::NotRun => 2,
            Self::ExecutionError => 3,
        }
    }
}

#[derive(Serialize)]
struct Assertion {
    channel: &'static str,
    #[serde(flatten)]
    metric: Metric,
    expected: Expected,
}

#[derive(Serialize)]
pub(crate) struct Check {
    #[serde(flatten)]
    assertion: Assertion,
    status: Status,
    actual: Option<f64>,
    signed_error: Option<f64>,
}

pub(crate) struct DistortionCheck {
    pub channel: &'static str,
    pub metric: DistortionMetric,
    pub actual: Option<f64>,
    pub expected: Expected,
    pub status: Status,
}

impl Check {
    pub(crate) fn distortion(&self) -> Option<DistortionCheck> {
        let a = &self.assertion;
        let Metric::Distortion(metric) = a.metric else {
            return None;
        };
        Some(DistortionCheck {
            channel: a.channel,
            metric,
            actual: self.actual,
            expected: a.expected,
            status: self.status,
        })
    }

    pub(crate) fn marker(&self, channel: &str) -> Option<(Expected, bool)> {
        (self.assertion.channel == channel && self.actual.is_some())
            .then_some((self.assertion.expected, self.status == Status::Pass))
    }
}

impl Assertion {
    fn evaluate(
        self,
        analysis: Option<&probe::Analysis>,
        fundamental: Option<&[Fundamental]>,
    ) -> Check {
        let channel = analysis.and_then(|a| a.channels.iter().find(|c| c.channel == self.channel));
        let actual =
            channel.and_then(|c| self.metric.read(c, analysis?, fundamental, self.expected));
        let (status, signed_error) = match actual {
            Some(value) => {
                let (pass, error) = self.expected.compare(value);
                (if pass { Status::Pass } else { Status::Fail }, Some(error))
            }
            None if analysis.is_none() => (Status::NotRun, None),
            None if channel.is_some_and(|c| c.non_finite_count > 0)
                || matches!(self.metric, Metric::Delay { .. })
                    && analysis.is_some_and(|a| a.first_non_finite.is_some()) =>
            {
                (Status::InvalidAudio, None)
            }
            None => (Status::Unavailable, None),
        };
        Check {
            assertion: self,
            status,
            actual,
            signed_error,
        }
    }
}

// Preserve standalone measurement evidence even when assertions cannot run.
#[derive(Serialize)]
#[serde(untagged)]
enum Observation {
    Measured {
        version: u8,
        #[serde(flatten)]
        data: Box<probe::Report>,
    },
    Error {
        version: u8,
        error: Diagnostic,
    },
}

#[derive(Serialize)]
struct CaseResult {
    test_id: String,
    status: Status,
    #[serde(flatten)]
    detail: Detail,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Detail {
    Single(Reading),
    Delay {
        captures: Vec<DelayPoint>,
    },
    Curve {
        curve: Curve,
        points: Vec<CurvePoint>,
        worst_error: Option<WorstError>,
    },
}

#[derive(Serialize)]
struct Reading {
    window_frames: Option<[usize; 2]>,
    assertions: Vec<Check>,
    observation: Observation,
    #[serde(skip_serializing_if = "Option::is_none")]
    fundamental: Option<Vec<Fundamental>>,
}

#[derive(Serialize)]
struct DelayPoint {
    status: Status,
    #[serde(flatten)]
    reading: Reading,
}

#[derive(Serialize)]
struct CurvePoint {
    frequency_hz: f64,
    level_dbfs_peak: f64,
    status: Status,
    #[serde(flatten)]
    reading: Reading,
}

#[derive(Serialize)]
struct WorstError {
    frequency_hz: f64,
    level_dbfs_peak: f64,
    channel: &'static str,
    #[serde(flatten)]
    metric: Metric,
    signed_error: f64,
}

type Render = Result<(probe::Report, Option<probe::Audio>), Diagnostic>;

impl Point {
    fn run(
        self,
        render: impl FnOnce(Plan) -> Render,
        curve: Option<Curve>,
        first: Option<&probe::Report>,
        record: impl FnOnce(&probe::Report, &probe::Audio, bool),
    ) -> (Status, Reading) {
        let (mut data, audio) = match render(self.plan) {
            Ok((data, audio))
                if data.rejection.is_some() || (data.analysis.is_some() && audio.is_some()) =>
            {
                (data, audio)
            }
            result => {
                let error = result.err().unwrap_or_else(|| {
                    Diagnostic::invalid("unavailable_window", "no audio returned")
                });
                let status = if error.exit == 3 {
                    Status::ExecutionError
                } else {
                    Status::EnvironmentError
                };
                return (
                    status,
                    Reading {
                        assertions: self
                            .assertions
                            .into_iter()
                            .map(|a| a.evaluate(None, None))
                            .collect(),
                        window_frames: None,
                        observation: Observation::Error { version: 1, error },
                        fundamental: None,
                    },
                );
            }
        };
        if curve.is_some() || data.plan.strict_controls {
            data.verify_point(first);
        }
        if !self.assertions.iter().any(|a| {
            matches!(
                a.metric,
                Metric::Scalar {
                    metric: Scalar::PitchHz | Scalar::PitchCents
                }
            )
        }) {
            data.omit_pitch_json();
        }
        let analysis = data.analysis.as_ref();
        let fundamental = match (curve, &audio, analysis) {
            (Some(Curve::Response), Some(audio), Some(_)) => {
                Some(curve::fit_channels(&data, audio))
            }
            _ => None,
        };
        let invalid_audio = analysis.is_some_and(|a| a.first_non_finite.is_some());
        let mut status = match &data.rejection {
            Some(e) if e.exit == 3 => Status::ExecutionError,
            Some(_) => Status::EnvironmentError,
            None if curve.is_some()
                && curve::unavailable_channel(&data, fundamental.as_deref()).is_some() =>
            {
                Status::Unavailable
            }
            None if invalid_audio => Status::InvalidAudio,
            None => Status::Pass,
        };
        let mut assertions = Vec::new();
        for rule in self.assertions {
            let check = rule.evaluate(
                analysis.filter(|_| data.rejection.is_none()),
                fundamental.as_deref(),
            );
            if check.status.exit_code() > status.exit_code() {
                status = check.status;
            }
            assertions.push(check);
        }
        if let Some(audio) = &audio {
            let failed = invalid_audio || assertions.iter().any(|c| c.status == Status::Fail);
            record(&data, audio, failed);
        }
        let window = &data.plan.measurement;
        (
            status,
            Reading {
                window_frames: analysis.map(|_| [window.start, window.end]),
                assertions,
                observation: Observation::Measured {
                    version: 1,
                    data: Box::new(data),
                },
                fundamental,
            },
        )
    }
}

impl Case {
    fn run(
        self,
        mut render: impl FnMut(Plan) -> Render,
        mut record: impl FnMut(usize, &probe::Report, &probe::Audio, bool),
    ) -> CaseResult {
        let (test_id, curve, planned) = match self {
            Self::Single { id, point } => {
                let (status, reading) = point.run(render, None, None, |report, audio, failed| {
                    record(1, report, audio, failed)
                });
                return CaseResult {
                    test_id: id,
                    status,
                    detail: Detail::Single(reading),
                };
            }
            Self::Delay { id, points } => {
                let mut status = Status::Pass;
                let mut captures: Vec<DelayPoint> = Vec::new();
                for (i, point) in (*points).into_iter().enumerate() {
                    let first = captures.first().and_then(|c| c.reading.measured());
                    let (current, reading) =
                        point.run(&mut render, None, first, |report, audio, failed| {
                            record(i + 1, report, audio, failed)
                        });
                    captures.push(DelayPoint {
                        status: current,
                        reading,
                    });
                    // A failed second render must report the host error even if the
                    // first capture was unavailable (both exit 2).
                    if current.exit_code() >= status.exit_code() {
                        status = current;
                    }
                    if matches!(current, Status::EnvironmentError | Status::ExecutionError) {
                        break;
                    }
                }
                return CaseResult {
                    test_id: id,
                    status,
                    detail: Detail::Delay { captures },
                };
            }
            Self::Curve { id, curve, points } => (id, curve, points),
        };
        let mut status = Status::Pass;
        let mut points: Vec<CurvePoint> = Vec::with_capacity(planned.len());
        let mut worst_error: Option<WorstError> = None;
        for (i, point) in planned.into_iter().enumerate() {
            let probe = point.plan.probe;
            let first = points.first().and_then(|p| p.reading.measured());
            let (point_status, reading) =
                point.run(&mut render, Some(curve), first, |report, audio, failed| {
                    record(i + 1, report, audio, failed)
                });
            if point_status.exit_code() > status.exit_code() {
                status = point_status;
            }
            let Probe::Tone {
                frequency_hz,
                level_dbfs_peak,
            } = probe
            else {
                unreachable!()
            };
            for check in &reading.assertions {
                // Don't rank dB, dBc and percentage-point errors together.
                if !matches!(curve, Curve::Distortion)
                    && let Some(signed_error) = check.signed_error
                    && worst_error
                        .as_ref()
                        .is_none_or(|w| signed_error.abs() > w.signed_error.abs())
                {
                    worst_error = Some(WorstError {
                        frequency_hz,
                        level_dbfs_peak,
                        channel: check.assertion.channel,
                        metric: check.assertion.metric,
                        signed_error,
                    });
                }
            }
            points.push(CurvePoint {
                frequency_hz,
                level_dbfs_peak,
                status: point_status,
                reading,
            });
            // A bad reading leaves a gap; a host or settings failure ends the curve.
            if matches!(
                point_status,
                Status::EnvironmentError | Status::ExecutionError
            ) {
                break;
            }
        }
        CaseResult {
            test_id,
            status,
            detail: Detail::Curve {
                curve,
                points,
                worst_error,
            },
        }
    }
}

#[derive(Serialize)]
pub struct Report {
    pub exit_code: u8,
    plugin: PathBuf,
    class_id: Option<String>,
    results: Vec<CaseResult>,
}

impl Suite {
    fn execute(
        self,
        mut render: impl FnMut(&Path, Option<&str>, Plan, &[Request]) -> Render,
        artifacts: &mut Artifacts,
    ) -> Report {
        let mut exit_code = 0;
        let mut results = Vec::new();
        for (i, case) in self.cases.into_iter().enumerate() {
            let result = case.run(
                |plan| render(&self.path, self.class_id.as_deref(), plan, &self.requests),
                |point, report, audio, failed| {
                    if failed {
                        artifacts.failure(i + 1, point, report, audio);
                    }
                    artifacts.single_plot(i + 1, report, audio);
                },
            );
            if let Detail::Curve { curve, points, .. } = &result.detail {
                artifacts.plot(
                    i + 1,
                    *curve,
                    points.iter().map(|p| match &p.reading.observation {
                        Observation::Measured { data, .. } => plot::Point::Measured {
                            tone: data,
                            fundamental: p.reading.fundamental.as_deref(),
                            checks: &p.reading.assertions,
                        },
                        Observation::Error { .. } => plot::Point::Gap(Probe::Tone {
                            frequency_hz: p.frequency_hz,
                            level_dbfs_peak: p.level_dbfs_peak,
                        }),
                    }),
                );
            }
            exit_code = exit_code.max(result.status.exit_code());
            results.push(result);
        }
        Report {
            exit_code,
            plugin: self.path,
            class_id: self.class_id,
            results,
        }
    }
}

pub fn run(path: &Path, plugin: Option<&Path>) -> Result<Report, Diagnostic> {
    run_with_artifacts(path, plugin, &mut Artifacts::default())
}

pub fn run_with_artifacts(
    path: &Path,
    plugin: Option<&Path>,
    artifacts: &mut Artifacts,
) -> Result<Report, Diagnostic> {
    let source = std::fs::read_to_string(path)
        .map_err(|e| Diagnostic::invalid("invalid_suite", format!("{}: {e}", path.display())))?;
    let suite = Suite::parse(&source, path.parent().unwrap_or(Path::new("")), plugin)?;
    Ok(suite.execute(probe::render, artifacts))
}

impl Report {
    pub fn resolved<'a>(&'a self) -> Vec<crate::artifacts::Resolved<'a>> {
        let mut settings = Vec::new();
        for (i, case) in self.results.iter().enumerate() {
            let mut collect = |point, reading: &'a Reading| {
                if let Observation::Measured { data, .. } = &reading.observation {
                    settings.push(crate::artifacts::Resolved::new(i + 1, point, data));
                }
            };
            match &case.detail {
                Detail::Single(reading) => collect(1, reading),
                Detail::Delay { captures } => {
                    for (j, capture) in captures.iter().enumerate() {
                        collect(j + 1, &capture.reading);
                    }
                }
                Detail::Curve { points, .. } => {
                    for (j, point) in points.iter().enumerate() {
                        collect(j + 1, &point.reading);
                    }
                }
            }
        }
        settings
    }

    pub fn print(&self) {
        println!("{}", self.plugin.display());
        for case in &self.results {
            println!("{:?}  {}", case.status, case.test_id);
            match &case.detail {
                Detail::Single(reading) => reading.print(&case.test_id),
                Detail::Delay { captures } => {
                    for capture in captures {
                        print!("  {:?}", capture.status);
                        capture.reading.print(&case.test_id);
                    }
                }
                Detail::Curve {
                    curve,
                    points,
                    worst_error,
                } => {
                    println!(
                        "  {}",
                        match curve {
                            Curve::Response => "response (fundamental gain)",
                            Curve::Transfer => "transfer (RMS gain)",
                            Curve::Distortion => "distortion (output fundamental reference)",
                        }
                    );
                    for point in points {
                        print!("  {:?}", point.status);
                        if matches!(point.reading.observation, Observation::Error { .. }) {
                            println!(
                                "  tone {} Hz at {} dBFS peak",
                                point.frequency_hz, point.level_dbfs_peak
                            );
                        }
                        point.reading.print(&case.test_id);
                    }
                    if let Some(w) = worst_error {
                        println!(
                            "  worst {} error {:+.6} dB on {} at {} Hz, {} dBFS peak",
                            w.metric, w.signed_error, w.channel, w.frequency_hz, w.level_dbfs_peak
                        );
                    }
                }
            }
        }
    }
}

impl Reading {
    fn measured(&self) -> Option<&probe::Report> {
        match &self.observation {
            Observation::Measured { data, .. } => Some(data),
            Observation::Error { .. } => None,
        }
    }

    fn print(&self, test_id: &str) {
        let error = match &self.observation {
            Observation::Error { error, .. } => Some(error),
            Observation::Measured { data, .. } => {
                match data.plan.probe {
                    Probe::Tone {
                        frequency_hz,
                        level_dbfs_peak,
                    } => print!("  tone {frequency_hz} Hz at {level_dbfs_peak} dBFS peak"),
                    Probe::Silence => print!("  silence"),
                    Probe::Wav | Probe::Imd(_) | Probe::Foldback(_) | Probe::Sweep(_) => {
                        unreachable!("measure-only probes")
                    }
                    Probe::Impulse(pulse) => print!("  {pulse}"),
                    Probe::Delay { input, .. } => print!("  delay · {input} input only"),
                    Probe::Step(step) => print!("  {step}"),
                    Probe::Steps => print!("  continuous stepped tones"),
                    Probe::Modulation(p) => print!("  {p}"),
                    Probe::Motion(p) => print!("  {p}"),
                    Probe::Envelope(envelope) => print!("  {envelope}"),
                    Probe::Noise(n) => print!(
                        "  {:?} noise seed {} at {} dBFS RMS",
                        n.color, n.seed, n.level_dbfs_rms
                    ),
                }
                if let Some([start, end]) = self.window_frames {
                    print!("  frames [{start}, {end})");
                }
                println!(
                    "  class {}  sha256 {}",
                    data.plugin.class_id, data.plugin.binary_sha256
                );
                if data.rejection.is_none()
                    && let Some(analysis) = &data.analysis
                {
                    analysis.print_timing();
                    if let (Some(plan), Some(outputs)) =
                        (&data.plan.distortion, &analysis.distortion)
                    {
                        plan.print(outputs);
                    }
                }
                if let Some(fault) = data
                    .analysis
                    .as_ref()
                    .and_then(|a| a.first_non_finite.as_ref())
                {
                    eprintln!(
                        "{}: non-finite output on {} at frame {}",
                        test_id, fault.channel, fault.frame
                    );
                }
                data.rejection.as_ref()
            }
        };
        if let Some(error) = error {
            eprintln!("{}: {}: {}", test_id, error.kind, error.message);
        }
        for check in &self.assertions {
            let a = &check.assertion;
            print!("  {:?}  {} {}", check.status, a.channel, a.metric);
            a.metric.print_selector();
            if let (Some(actual), Some(delta)) = (check.actual, check.signed_error) {
                a.metric.print_value(actual, delta);
            }
            println!("  expected {}", a.expected);
        }
    }
}
