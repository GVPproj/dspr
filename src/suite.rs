//! Version 1 regression suites. Resolve all stimulus windows and expand channel
//! selectors before rendering. A failed case never short-circuits its siblings.

mod spec;
#[cfg(test)]
mod tests;

use crate::controls::Request;
use crate::host::Diagnostic;
use crate::probe::{self, Channel, Plan, Probe};
use serde::{Deserialize, Serialize};
use std::fmt::{self, Display};
use std::path::{Path, PathBuf};

struct Suite {
    path: PathBuf,
    class_id: Option<String>,
    requests: Vec<Request>,
    cases: Vec<Case>,
}

struct Case {
    id: String,
    plan: Plan,
    assertions: Vec<Assertion>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Metric {
    GainDb,
    RmsDbfs,
    PeakDbfs,
    Rms,
    Peak,
    DcOffset,
}

impl Metric {
    fn read(self, channel: &Channel) -> Option<f64> {
        let levels = channel.output?;
        let value = match self {
            Self::GainDb => channel.gain_db?,
            Self::RmsDbfs => levels.rms_dbfs,
            Self::PeakDbfs => levels.peak_dbfs,
            Self::Rms => levels.rms,
            Self::Peak => levels.peak,
            Self::DcOffset => levels.dc_offset,
        };
        value.is_finite().then_some(value)
    }
}

impl Display for Metric {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::GainDb => "gain_db",
            Self::RmsDbfs => "rms_dbfs",
            Self::PeakDbfs => "peak_dbfs",
            Self::Rms => "rms",
            Self::Peak => "peak",
            Self::DcOffset => "dc_offset",
        })
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(untagged)]
enum Expected {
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
    // For bounds, the reference is the nearest allowed value, so a passing
    // point has zero error. For targets, retain the error even within tolerance.
    fn compare(self, actual: f64) -> (bool, f64) {
        match self {
            Self::Target { target, tolerance } => (
                (target - tolerance..=target + tolerance).contains(&actual),
                actual - target,
            ),
            Self::Bounds { min: Some(lo), .. } if actual < lo => (false, actual - lo),
            Self::Bounds { max: Some(hi), .. } if actual > hi => (false, actual - hi),
            Self::Bounds { .. } => (true, 0.0),
        }
    }
}

impl Display for Expected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Target { target, tolerance } => write!(f, "{target} ± {tolerance}"),
            Self::Bounds { min, max } => {
                if let Some(min) = min {
                    write!(f, "min {min}")?;
                }
                if min.is_some() && max.is_some() {
                    f.write_str(", ")?;
                }
                if let Some(max) = max {
                    write!(f, "max {max}")?;
                }
                Ok(())
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Status {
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
    metric: Metric,
    expected: Expected,
}

#[derive(Serialize)]
struct Check {
    #[serde(flatten)]
    assertion: Assertion,
    status: Status,
    actual: Option<f64>,
    signed_error: Option<f64>,
}

impl Assertion {
    fn evaluate(self, analysis: Option<&probe::Analysis>) -> Check {
        let channel = analysis.and_then(|a| a.channels.iter().find(|c| c.channel == self.channel));
        let actual = channel.and_then(|c| self.metric.read(c));
        let (status, signed_error) = match actual {
            Some(value) => {
                let (pass, error) = self.expected.compare(value);
                (if pass { Status::Pass } else { Status::Fail }, Some(error))
            }
            None if analysis.is_none() => (Status::NotRun, None),
            None if channel.is_some_and(|c| c.non_finite_count > 0) => (Status::InvalidAudio, None),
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

// The nested document is also a standalone `measure --json` result, including
// readback and invalid sample evidence even when we cannot judge assertions.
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
    window_frames: Option<[usize; 2]>,
    assertions: Vec<Check>,
    observation: Observation,
}

impl Case {
    fn run(self, render: impl FnOnce(Plan) -> Result<probe::Report, Diagnostic>) -> CaseResult {
        let observation = match render(self.plan) {
            Ok(data) if data.analysis.is_none() && data.rejection.is_none() => Observation::Error {
                version: 1,
                error: Diagnostic::invalid("unavailable_window", "no audio returned"),
            },
            Ok(data) => Observation::Measured {
                version: 1,
                data: Box::new(data),
            },
            Err(error) => Observation::Error { version: 1, error },
        };
        let (analysis, rejection, window_frames) = match &observation {
            Observation::Error { error, .. } => (None, Some(error), None),
            Observation::Measured { data, .. } => {
                let window = &data.plan.measurement;
                let frames = data.analysis.as_ref().map(|_| [window.start, window.end]);
                (data.analysis.as_ref(), data.rejection.as_ref(), frames)
            }
        };
        let mut status = match rejection {
            Some(e) if e.exit == 3 => Status::ExecutionError,
            Some(_) => Status::EnvironmentError,
            None if analysis.is_some_and(|a| a.first_non_finite.is_some()) => Status::InvalidAudio,
            None => Status::Pass,
        };
        let mut assertions = Vec::new();
        for rule in self.assertions {
            let check = rule.evaluate(analysis.filter(|_| rejection.is_none()));
            if check.status.exit_code() > status.exit_code() {
                status = check.status;
            }
            assertions.push(check);
        }
        CaseResult {
            test_id: self.id,
            status,
            window_frames,
            assertions,
            observation,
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
        mut render: impl FnMut(
            &Path,
            Option<&str>,
            Plan,
            &[Request],
        ) -> Result<probe::Report, Diagnostic>,
    ) -> Report {
        let mut exit_code = 0;
        let mut results = Vec::new();
        for case in self.cases {
            let result =
                case.run(|plan| render(&self.path, self.class_id.as_deref(), plan, &self.requests));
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
    let source = std::fs::read_to_string(path)
        .map_err(|e| Diagnostic::invalid("invalid_suite", format!("{}: {e}", path.display())))?;
    let suite = Suite::parse(&source, path.parent().unwrap_or(Path::new("")), plugin)?;
    Ok(suite.execute(|path, class_id, plan, controls| {
        probe::render(path, class_id, plan, controls).map(|(report, _audio)| report)
    }))
}

impl Report {
    pub fn print(&self) {
        println!("{}", self.plugin.display());
        for case in &self.results {
            println!("{:?}  {}", case.status, case.test_id);
            let error = match &case.observation {
                Observation::Error { error, .. } => Some(error),
                Observation::Measured { data, .. } => {
                    match data.plan.probe {
                        Probe::Tone {
                            frequency_hz,
                            level_dbfs_peak,
                        } => print!("  tone {frequency_hz} Hz at {level_dbfs_peak} dBFS peak"),
                        Probe::Silence => print!("  silence"),
                    }
                    if let Some([start, end]) = case.window_frames {
                        print!("  frames [{start}, {end})");
                    }
                    println!(
                        "  class {}  sha256 {}",
                        data.plugin.class_id, data.plugin.binary_sha256
                    );
                    if let Some(fault) = data
                        .analysis
                        .as_ref()
                        .and_then(|a| a.first_non_finite.as_ref())
                    {
                        eprintln!(
                            "{}: non-finite output on {} at frame {}",
                            case.test_id, fault.channel, fault.frame
                        );
                    }
                    data.rejection.as_ref()
                }
            };
            if let Some(error) = error {
                eprintln!("{}: {}: {}", case.test_id, error.kind, error.message);
            }
            for check in &case.assertions {
                let a = &check.assertion;
                print!("  {:?}  {} {}", check.status, a.channel, a.metric);
                if let (Some(actual), Some(delta)) = (check.actual, check.signed_error) {
                    if matches!(
                        a.metric,
                        Metric::GainDb | Metric::RmsDbfs | Metric::PeakDbfs
                    ) {
                        print!(" {actual:.6} (error {delta:+.6})");
                    } else {
                        print!(" {actual:.6e} (error {delta:+.6e})");
                    }
                }
                println!("  expected {}", a.expected);
            }
        }
    }
}
