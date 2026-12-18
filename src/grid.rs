//! Independent fixed-control noise measurements. The same prepared samples and
//! analysis grid apply to every point. Only one point's spectra per worker need
//! to be resident; stdout carries the evidence and compact H1 rows instead.

mod checkpoint;

use crate::controls::{Mode, Origin, Request};
use crate::host::{self, Diagnostic};
use crate::noise::{Noise, Stimulus};
use crate::probe::{self, BoundaryReading, EffectiveParameter, Plan, Plugin};
use crate::spectrum::{self, Spectrum, Unavailable};
use clap::Args;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

#[derive(Args)]
#[group(skip)]
pub struct Options {
    /// Path to a trusted .vst3 or .component bundle.
    plugin: PathBuf,
    /// Effect to load (required for multiple effects; see dspr inspect).
    #[arg(long)]
    class_id: Option<String>,
    /// Display values for one control, in order. Repeat for up to 16 distinct controls.
    /// Prefix CONTROL with normalized: for positions in [0,1]. One value pins a control.
    /// Each CONTROL=VALUE must fit in 4096 bytes.
    #[arg(long, required = true, value_name = "CONTROL=VALUE,...")]
    axis: Vec<String>,
    /// Maximum simultaneous fresh helpers (1–4).
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=4))]
    jobs: u8,
    /// Save the experiment and full spectra per point in a new or empty directory.
    #[arg(long, value_name = "DIR")]
    checkpoint: Option<PathBuf>,
    /// Verify an existing checkpoint; run missing points and retry failed points once.
    #[arg(long, requires = "checkpoint")]
    resume: bool,
    #[command(flatten)]
    settings: probe::Options,
    #[command(flatten)]
    noise: Noise,
    #[command(flatten)]
    fft: spectrum::Options,
}

fn invalid(message: impl Into<String>) -> Diagnostic {
    Diagnostic::invalid("invalid_grid", message)
}

fn product(axes: &[String], plan: &Plan) -> Result<Vec<Vec<Request>>, Diagnostic> {
    if !(1..=16).contains(&axes.len()) {
        return Err(invalid("expected 1–16 axes"));
    }
    let mut lists: Vec<Vec<Request>> = Vec::new();
    let mut count = 1;
    for axis in axes {
        let (mode, axis) = Mode::inline(axis);
        let (control, values) = axis
            .split_once('=')
            .ok_or_else(|| invalid("expected CONTROL=VALUE,..."))?;
        let control = control.trim();
        let mut list = Vec::new();
        for value in values.split(',') {
            if (list.len() + 1) * count > 256 {
                return Err(invalid("grid exceeds 256 points"));
            }
            let edit = format!("{control}={}", value.trim());
            if edit.len() > 4096 {
                return Err(invalid("each control request must fit in 4096 bytes"));
            }
            let request = Request::parse(mode, edit, Origin::Axis)?;
            if list.is_empty() && lists.iter().any(|axis| request.same_selector(&axis[0])) {
                return Err(invalid(format!("duplicate axis: {control}")));
            }
            if list.iter().any(|earlier| request.same_value(earlier)) {
                return Err(invalid(format!("duplicate value: {}", request.request)));
            }
            list.push(request);
        }
        count *= list.len();
        lists.push(list);
    }
    if count * plan.measurement.end > 28_800_000 {
        return Err(invalid("grid exceeds 28,800,000 input frames"));
    }
    let bins = plan.fft.as_ref().unwrap().bins.len();
    if count * bins * plan.settings.layout.channels().len() > 1_000_000 {
        return Err(invalid(
            "grid exceeds 1,000,000 channel-bins; narrow the analysis band",
        ));
    }
    // Expand only after bounding the entire product, including singleton axes.
    let mut points = vec![Vec::new()];
    for list in lists {
        let mut next = Vec::with_capacity(points.len() * list.len());
        for prefix in points {
            for request in &list {
                let mut point = prefix.clone();
                point.push(request.clone());
                next.push(point);
            }
        }
        points = next;
    }
    Ok(points)
}

#[derive(Serialize)]
pub(crate) struct Identity {
    pub host_version: &'static str,
    pub plugin: Plugin,
    pub starting_parameters: Vec<EffectiveParameter>,
}

#[derive(Serialize)]
struct Experiment {
    tool_version: &'static str,
    tool_sha256: String,
    os: &'static str,
    cpu: &'static str,
    #[serde(flatten)]
    identity: Identity,
    sample_format: &'static str,
    #[serde(flatten)]
    plan: Plan,
    stimulus: Stimulus,
}

#[derive(Serialize)]
struct Spec {
    index: usize,
    id: String,
    requests: Vec<Request>,
}

#[derive(Serialize)]
struct Point {
    #[serde(flatten)]
    spec: Spec,
    #[serde(flatten)]
    outcome: Outcome,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Outcome {
    exit_code: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    observation: Option<Observation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Failure>,
}

#[derive(Serialize, Deserialize)]
struct Observation {
    parameters: Vec<Readback>,
    latency_frames: u32,
    diagnostics: Vec<String>,
    #[serde(flatten)]
    capture: Option<Capture>,
}

impl Observation {
    fn verifies(&self, requests: &[Request]) -> bool {
        requests.iter().all(|request| {
            self.parameters.iter().any(|p| {
                p.setting
                    .as_ref()
                    .is_some_and(|s| s.request == request.request && s.mode == request.mode)
                    && p.effective_normalized.is_some()
                    && p.first_mismatch.is_none()
            })
        })
    }
}

// Retain the measurement's channel levels and estimator verbatim. The
// checkpoint only needs to inspect the channel identity and fault count.
#[derive(Serialize, Deserialize)]
struct Capture {
    channels: Vec<Value>,
    first_non_finite: Value,
    estimator: Value,
}

#[derive(Serialize, Deserialize)]
struct Readback {
    id: u64,
    title: String,
    effective_normalized: Option<f64>,
    display: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    setting: Option<Applied>,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_mismatch: Option<BoundaryReading>,
}

#[derive(Serialize, Deserialize)]
struct Applied {
    mode: Mode,
    request: String,
    resolved_normalized: f64,
    quantized: bool,
    units: Option<String>,
}

impl From<EffectiveParameter> for Readback {
    fn from(p: EffectiveParameter) -> Self {
        Self {
            id: p.id,
            title: p.title,
            effective_normalized: p.effective_normalized,
            display: p.display,
            setting: p.setting.map(|s| Applied {
                mode: s.original.mode,
                request: s.original.request,
                resolved_normalized: s.resolved_normalized,
                quantized: s.quantized,
                units: s.units,
            }),
            first_mismatch: p.first_mismatch,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Failure {
    kind: String,
    message: String,
}

impl Outcome {
    fn failed(error: Diagnostic) -> Self {
        Self {
            exit_code: error.exit,
            observation: None,
            error: Some(Failure {
                kind: error.kind.into(),
                message: error.message,
            }),
        }
    }
}

const COLUMNS: [&str; 9] = [
    "point_index",
    "channel",
    "bin",
    "frequency_hz",
    "real",
    "imaginary",
    "gain_db",
    "coherence",
    "unavailable",
];

/// A compact grid v1 row in report column order.
#[derive(Serialize)]
pub struct Row(
    usize,
    &'static str,
    usize,
    f64,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<Unavailable>,
);

/// Project one channel's H1 response into the rows used by both fresh
/// and resumed reports. Point indices are one-based.
pub fn rows(
    index: usize,
    channel: &'static str,
    bins: &[spectrum::ResponseBin],
) -> impl Iterator<Item = Row> {
    bins.iter().map(move |b| {
        Row(
            index,
            channel,
            b.bin,
            b.frequency_hz,
            b.real,
            b.imaginary,
            b.gain_db,
            b.coherence,
            b.unavailable,
        )
    })
}

#[derive(Serialize)]
pub struct Report {
    experiment: Experiment,
    points: Vec<Point>,
    columns: [&'static str; 9],
    rows: Vec<Row>,
    pub exit_code: u8,
}

fn tool_sha256() -> Result<String, Diagnostic> {
    let failure = |e: std::io::Error| Diagnostic {
        kind: "tool_identity",
        message: e.to_string(),
        exit: 3,
    };
    let mut file =
        std::fs::File::open(std::env::current_exe().map_err(failure)?).map_err(failure)?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash).map_err(failure)?;
    Ok(format!("{:x}", hash.finalize()))
}

impl Options {
    pub fn run(self) -> Result<Report, Diagnostic> {
        let mut plan = probe::Single::Noise {
            noise: self.noise,
            fft: self.fft,
        }
        .plan(self.settings)?;
        let requests = product(&self.axis, &plan)?;
        let layout = plan.settings.layout;
        let stimulus = Stimulus::measure(&plan.prepare_shared()?[0], layout)?;
        let identity = host::grid_identity(&self.plugin, self.class_id.as_deref(), &plan)?;
        // A program can enable or rename later controls. Resolve selectors
        // and reject aliases on each instance, after the preceding edits.
        let experiment = Experiment {
            tool_version: env!("CARGO_PKG_VERSION"),
            tool_sha256: tool_sha256()?,
            os: std::env::consts::OS,
            cpu: std::env::consts::ARCH,
            identity,
            sample_format: "float32",
            plan,
            stimulus,
        };
        let specs = experiment.specs(requests);
        let store = self
            .checkpoint
            .map(|dir| checkpoint::Store::open(dir, self.resume, &experiment, &specs))
            .transpose()?;
        experiment.run(specs, self.jobs as usize, store.as_ref())
    }
}

impl Experiment {
    fn specs(&self, requests: Vec<Vec<Request>>) -> Vec<Spec> {
        // Position and scheduling aren't inputs. Moving an unchanged point to
        // another list position changes its short join key but not its identity.
        let mut base = Sha256::new();
        base.update(b"dspr grid v1\0");
        serde_json::to_writer(&mut base, self).unwrap();
        requests
            .into_iter()
            .enumerate()
            .map(|(i, requests)| {
                let mut digest = base.clone();
                serde_json::to_writer(&mut digest, &requests).unwrap();
                Spec {
                    index: i + 1,
                    id: format!("{:x}", digest.finalize()),
                    requests,
                }
            })
            .collect()
    }

    fn run(
        self,
        specs: Vec<Spec>,
        jobs: usize,
        store: Option<&checkpoint::Store>,
    ) -> Result<Report, Diagnostic> {
        // Verify the whole checkpoint before starting even the first missing
        // point. Each worker publishes its result before reporting completion.
        let total = specs.len();
        let mut results = Vec::with_capacity(total);
        for spec in &specs {
            let saved = match store {
                Some(store) => store.load(spec, &self.plan)?,
                None => None,
            };
            results.push(saved);
        }
        for (specs, slots) in specs.chunks(jobs).zip(results.chunks_mut(jobs)) {
            std::thread::scope(|scope| {
                for (spec, slot) in specs.iter().zip(slots) {
                    let index = spec.index;
                    if slot.is_some() {
                        eprintln!("grid {index}/{total}: reused");
                        continue;
                    }
                    let experiment = &self;
                    scope.spawn(move || {
                        let result = experiment.run_point(spec, store);
                        eprintln!("grid {index}/{total}: exit {}", result.0.exit_code);
                        *slot = Some(result);
                    });
                }
            });
        }
        let capacity = results.iter().flatten().map(|(_, rows)| rows.len()).sum();
        let mut rows = Vec::with_capacity(capacity);
        let mut points = Vec::with_capacity(total);
        let mut exit_code = 0;
        for (spec, result) in specs.into_iter().zip(results) {
            let (outcome, readings) = result.unwrap();
            exit_code = exit_code.max(outcome.exit_code);
            points.push(Point { spec, outcome });
            rows.extend(readings);
        }
        Ok(Report {
            experiment: self,
            points,
            columns: COLUMNS,
            rows,
            exit_code,
        })
    }

    fn run_point(&self, spec: &Spec, store: Option<&checkpoint::Store>) -> (Outcome, Vec<Row>) {
        let (outcome, spectrum) = self.measure(spec);
        if let Some(store) = store
            && let Err(mut error) = store.save(spec, &outcome, spectrum.as_ref())
        {
            if let Some(previous) = &outcome.error {
                error
                    .message
                    .push_str(&format!("; {}: {}", previous.kind, previous.message));
            }
            let mut failed = Outcome::failed(error);
            failed.observation = outcome.observation;
            return (failed, vec![]);
        }
        let mut readings = Vec::new();
        if outcome.exit_code == 0 {
            for output in &spectrum.unwrap().outputs {
                readings.extend(rows(
                    spec.index,
                    output.channel,
                    output.response.as_ref().unwrap(),
                ));
            }
        }
        (outcome, readings)
    }

    fn measure(&self, spec: &Spec) -> (Outcome, Option<Spectrum>) {
        let plugin = &self.identity.plugin;
        let rendered = host::render(
            &plugin.bundle,
            Some(&plugin.class_id),
            &self.plan,
            &spec.requests,
            Some(&self.identity),
        );
        let report = match rendered.and_then(|render| probe::observe(self.plan.clone(), render)) {
            Ok((report, _)) => report,
            Err(error) => return (Outcome::failed(error), None),
        };
        let mut rejection = report.rejection;
        let mut capture = None;
        let spectrum = report.analysis.and_then(|analysis| {
            if let Some(fault) = &analysis.first_non_finite {
                let message = format!(
                    "non-finite sample on {} at raw frame {}",
                    fault.channel, fault.raw_frame
                );
                if let Some(error) = &mut rejection {
                    error.message.push_str(&format!("; {message}"));
                } else {
                    rejection = Some(Diagnostic {
                        kind: "non_finite_output",
                        message,
                        exit: 1,
                    });
                }
            }
            let spectrum = analysis.spectrum?;
            capture = Some(Capture {
                channels: analysis
                    .channels
                    .iter()
                    .map(|channel| json!(channel))
                    .collect(),
                first_non_finite: json!(analysis.first_non_finite),
                estimator: json!(spectrum.estimator),
            });
            Some(spectrum)
        });
        if spectrum.is_none() && rejection.is_none() {
            rejection = Some(Diagnostic::invalid(
                "unavailable_window",
                "no noise analysis returned",
            ));
        }
        let mut outcome = rejection.map_or_else(Outcome::default, Outcome::failed);
        outcome.observation = Some(Observation {
            parameters: report.parameters.into_iter().map(Readback::from).collect(),
            latency_frames: report.latency_frames,
            diagnostics: report.diagnostics,
            capture,
        });
        (outcome, spectrum)
    }
}

impl Report {
    pub fn print(&self) {
        let plugin = &self.experiment.identity.plugin;
        println!(
            "{}  {}  sha256 {}",
            plugin.bundle.display(),
            plugin.class_id,
            plugin.binary_sha256
        );
        println!(
            "{} points, {} H1 rows; use --json for readings",
            self.points.len(),
            self.rows.len()
        );
        for point in &self.points {
            let requests = point
                .spec
                .requests
                .iter()
                .map(|r| match r.mode {
                    Mode::Normalized => format!("normalized:{}", r.request),
                    Mode::Display => r.request.clone(),
                })
                .collect::<Vec<_>>()
                .join(", ");
            println!(
                "{}. {requests}: exit {}",
                point.spec.index, point.outcome.exit_code
            );
            if let Some(error) = &point.outcome.error {
                eprintln!("{}: {}", error.kind, error.message);
            }
        }
    }
}
