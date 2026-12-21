//! Independent fixed-control measurements. Every point uses the same prepared
//! samples. Only one full capture per worker needs to be resident.

mod checkpoint;

use crate::controls::{Mode, Origin, Request};
use crate::host::{self, Diagnostic};
use crate::modulation::{Modulation, Pitch, PitchUnavailable};
use crate::noise::{self, Noise};
use crate::probe::{self, BoundaryReading, EffectiveParameter, Plan, Plugin};
use crate::spectrum::{self, Unavailable};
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
    /// Measure scalar rows on one sine instead of noise H1. Pitch requires a stable
    /// shift; gain is total RMS. Comma-separated, in row order. No FFT/noise flags.
    #[arg(long, value_enum, value_delimiter = ',', conflicts_with_all = [
        "color", "seed", "from_hz", "to_hz", "level_dbfs_rms", "fft_length", "window",
        "overlap_frames", "band_from_hz", "band_to_hz"
    ])]
    scalar: Vec<Scalar>,
    /// Scalar grid carrier, at least 800 Hz from DC and Nyquist (default 1000).
    #[arg(long, requires = "scalar")]
    frequency_hz: Option<f64>,
    /// Scalar grid carrier peak in dBFS (default −18).
    #[arg(long, requires = "scalar", allow_hyphen_values = true)]
    level_dbfs_peak: Option<f64>,
    /// Save the experiment and full spectra or modulation traces in a new or empty directory.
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

#[derive(Clone, Copy, PartialEq, clap::ValueEnum, Serialize)]
#[serde(rename_all = "snake_case")]
enum Scalar {
    PitchHz,
    PitchCents,
    GainDb,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Stimulus {
    Noise(noise::Stimulus),
    Carrier {
        channels: &'static [&'static str],
        sample_sha256: String,
    },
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
    let bins = plan.fft.as_ref().map_or(0, |fft| fft.bins.len());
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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    scalars: Vec<Scalar>,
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
    fn positions(&self, requests: &[Request]) -> Option<Vec<f64>> {
        requests
            .iter()
            .map(|request| {
                self.parameters.iter().find_map(|p| {
                    let s = p.setting.as_ref()?;
                    let value = p.effective_normalized?;
                    (s.request == request.request
                        && s.mode == request.mode
                        && (0.0..=1.0).contains(&value)
                        && (value - s.resolved_normalized).abs() <= 1e-6
                        && p.first_mismatch.is_none())
                    .then_some(value)
                })
            })
            .collect()
    }
}

#[derive(Serialize, Deserialize)]
struct Capture {
    channels: Vec<Channel>,
    first_non_finite: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    estimator: Option<Value>,
}

#[derive(Serialize, Deserialize)]
struct Channel {
    channel: String,
    non_finite_count: usize,
    input: Value,
    output: Value,
    gain_db: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pitch: Option<Pitch>,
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

const SCALAR_COLUMNS: [&str; 6] = [
    "point_index",
    "channel",
    "metric",
    "value",
    "unavailable",
    "effective_normalized",
];

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Gap {
    SilentOutput,
    #[serde(untagged)]
    Pitch(PitchUnavailable),
}

/// A compact grid v1 row in report column order.
#[derive(Serialize)]
pub struct Row(Reading);

#[derive(Serialize)]
#[serde(untagged)]
enum Reading {
    Response(
        usize,
        &'static str,
        usize,
        f64,
        Option<f64>,
        Option<f64>,
        Option<f64>,
        Option<f64>,
        Option<Unavailable>,
    ),
    Scalar(
        usize,
        &'static str,
        Scalar,
        Option<f64>,
        Option<Gap>,
        Vec<f64>,
    ),
}

/// Project one channel's H1 response into the rows used by both fresh
/// and resumed reports. Point indices are one-based.
pub fn rows(
    index: usize,
    channel: &'static str,
    bins: &[spectrum::ResponseBin],
) -> impl Iterator<Item = Row> {
    bins.iter().map(move |b| {
        Row(Reading::Response(
            index,
            channel,
            b.bin,
            b.frequency_hz,
            b.real,
            b.imaginary,
            b.gain_db,
            b.coherence,
            b.unavailable,
        ))
    })
}

#[derive(Serialize)]
pub struct Report {
    experiment: Experiment,
    points: Vec<Point>,
    columns: &'static [&'static str],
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
        let signal = if self.scalar.is_empty() {
            probe::Single::Noise {
                noise: self.noise,
                fft: self.fft,
            }
        } else {
            for (i, scalar) in self.scalar.iter().enumerate() {
                if self.scalar[..i].contains(scalar) {
                    return Err(invalid("duplicate scalar"));
                }
            }
            probe::Single::Modulation(Modulation {
                frequency_hz: self.frequency_hz.unwrap_or(probe::DEFAULT_FREQUENCY_HZ),
                level_dbfs_peak: self
                    .level_dbfs_peak
                    .unwrap_or(probe::DEFAULT_LEVEL_DBFS_PEAK),
            })
        };
        let mut plan = signal.plan(self.settings)?;
        let requests = product(&self.axis, &plan)?;
        let layout = plan.settings.layout;
        let stimulus = if self.scalar.is_empty() {
            Stimulus::Noise(noise::Stimulus::measure(
                &plan.prepare_shared()?[0],
                layout,
            )?)
        } else {
            let ([shared, _], sample_sha256) = plan.pair()?;
            plan = shared;
            Stimulus::Carrier {
                channels: layout.channels(),
                sample_sha256,
            }
        };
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
            scalars: self.scalar,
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
                Some(store) => store.load(spec, &self)?,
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
            columns: if self.scalars.is_empty() {
                &COLUMNS
            } else {
                &SCALAR_COLUMNS
            },
            experiment: self,
            points,
            rows,
            exit_code,
        })
    }

    fn run_point(&self, spec: &Spec, store: Option<&checkpoint::Store>) -> (Outcome, Vec<Row>) {
        let (mut outcome, analysis) = self.measure(spec);
        let spectrum = analysis.as_ref().and_then(|a| a.spectrum.as_ref());
        let mut readings = Vec::new();
        if outcome.exit_code == 0 {
            if let Some(spectrum) = spectrum {
                for output in &spectrum.outputs {
                    readings.extend(rows(
                        spec.index,
                        output.channel,
                        output.response.as_ref().unwrap(),
                    ));
                }
            } else if let Some(rows) = self.scalar_rows(spec, outcome.observation.as_ref().unwrap())
            {
                readings = rows;
            } else {
                let mut failed = Outcome::failed(invalid("missing pitch or control evidence"));
                failed.observation = outcome.observation;
                outcome = failed;
            }
        }
        if let Some(store) = store
            && let Err(mut error) = store.save(spec, &outcome, analysis.as_ref())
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
        (outcome, readings)
    }

    fn scalar_rows(&self, spec: &Spec, observation: &Observation) -> Option<Vec<Row>> {
        let positions = observation.positions(&spec.requests)?;
        let capture = observation.capture.as_ref()?;
        let mut rows = vec![];
        for (&name, channel) in self
            .plan
            .settings
            .layout
            .channels()
            .iter()
            .zip(&capture.channels)
        {
            let pitch = channel.pitch?;
            if pitch.stable.is_some() == pitch.unavailable.is_some() {
                return None;
            }
            for &metric in &self.scalars {
                let (value, reason) = match metric {
                    Scalar::PitchHz => (
                        pitch.stable.map(|s| s.hz),
                        pitch.unavailable.map(Gap::Pitch),
                    ),
                    Scalar::PitchCents => (
                        pitch.stable.map(|s| s.cents),
                        pitch.unavailable.map(Gap::Pitch),
                    ),
                    Scalar::GainDb => (
                        channel.gain_db,
                        channel.gain_db.is_none().then_some(Gap::SilentOutput),
                    ),
                };
                rows.push(Row(Reading::Scalar(
                    spec.index,
                    name,
                    metric,
                    value,
                    reason,
                    positions.clone(),
                )));
            }
        }
        Some(rows)
    }

    fn measure(&self, spec: &Spec) -> (Outcome, Option<probe::Analysis>) {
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
        let capture = report.analysis.as_ref().map(|analysis| {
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
            Capture {
                channels: analysis
                    .channels
                    .iter()
                    .map(|c| Channel {
                        channel: c.channel.into(),
                        input: json!(c.input),
                        output: json!(c.output),
                        gain_db: c.gain_db,
                        non_finite_count: c.non_finite_count,
                        pitch: analysis
                            .modulation
                            .as_ref()
                            .and_then(|m| m.output(c.channel))
                            .map(|o| o.pitch),
                    })
                    .collect(),
                first_non_finite: json!(analysis.first_non_finite),
                estimator: analysis.spectrum.as_ref().map(|s| json!(s.estimator)),
            }
        });
        if capture.is_none() && rejection.is_none() {
            rejection = Some(Diagnostic::invalid(
                "unavailable_window",
                "no grid analysis returned",
            ));
        }
        let mut outcome = rejection.map_or_else(Outcome::default, Outcome::failed);
        outcome.observation = Some(Observation {
            parameters: report.parameters.into_iter().map(Readback::from).collect(),
            latency_frames: report.latency_frames,
            diagnostics: report.diagnostics,
            capture,
        });
        (outcome, report.analysis)
    }
}

impl Row {
    fn print_scalar(&self, last: bool) {
        let Reading::Scalar(_, _, metric, value, gap, positions) = &self.0 else {
            return;
        };
        let unit = match metric {
            Scalar::PitchHz => "Hz",
            Scalar::PitchCents => "cents",
            Scalar::GainDb => "dB",
        };
        match gap {
            Some(Gap::Pitch(reason)) => print!(" {unit}: {reason}"),
            Some(Gap::SilentOutput) => print!(" dB: silent output"),
            None => print!(" {:+.5} {unit}", value.unwrap()),
        }
        if last {
            print!("  effective {positions:?}");
        }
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
        let scalars = self.experiment.scalars.len();
        if scalars == 0 {
            println!(
                "{} points, {} H1 rows; use --json for readings",
                self.points.len(),
                self.rows.len()
            );
        }
        let mut rows = self.rows.iter();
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
            } else if scalars > 0 {
                for name in self.experiment.plan.settings.layout.channels() {
                    print!("  {name}:");
                    for (i, row) in rows.by_ref().take(scalars).enumerate() {
                        row.print_scalar(i + 1 == scalars);
                    }
                    println!();
                }
            }
        }
    }
}
