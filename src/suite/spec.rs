//! Read and validate the entire suite before starting the first helper.

mod distortion;
mod signal;

use super::{Assertion, Case, Curve, DistortionMetric, Expected, Metric, Point, Scalar, Suite};
use crate::controls::{Mode, Overrides, Request};
use crate::curve::Measurement;
use crate::host::Diagnostic;
use crate::probe::{
    DEFAULT_FREQUENCY_HZ, DEFAULT_LEVEL_DBFS_PEAK, DEFAULT_SETTINGS, Layout, Plan, Probe, Settings,
};
use serde::Deserialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use yaml_serde::{Mapping, Value};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    plugin: PathBuf,
    class_id: Option<String>,
    sample_rate_hz: Option<u32>,
    block_frames: Option<u32>,
    layout: Option<Layout>,
    #[serde(default)]
    parameters: Mapping,
    tests: Vec<Test>,
}

#[derive(Deserialize)]
struct Test {
    id: String,
    settle_ms: Option<f64>,
    measure_ms: Option<f64>,
    #[serde(flatten)]
    request: Mapping,
}

#[derive(Deserialize)]
#[serde(tag = "probe", rename_all = "lowercase", deny_unknown_fields)]
enum TestProbe {
    Tone {
        frequency_hz: Option<f64>,
        level_dbfs_peak: Option<f64>,
        expect: Mapping,
    },
    Silence {
        expect: Mapping,
    },
    Delay {
        offset_frames: Option<usize>,
        amplitude: Option<f64>,
        threshold: Option<f32>,
        #[serde(default)]
        preview_thresholds: Vec<f32>,
        expect_delay: Mapping,
    },
    Response {
        frequencies_hz: Vec<f64>,
        level_dbfs_peak: Option<f64>,
        expect_points: Vec<PointRule>,
    },
    Distortion {
        frequency_hz: f64,
        levels_dbfs_peak: Vec<f64>,
        band_from_hz: f64,
        band_to_hz: f64,
        max_order: usize,
        expect_points: Vec<PointRule>,
    },
    Transfer {
        frequency_hz: Option<f64>,
        levels_dbfs_peak: Vec<f64>,
        expect_points: Vec<PointRule>,
    },
}

#[derive(Deserialize)]
struct PointRule {
    frequency_hz: Option<f64>,
    level_dbfs_peak: Option<f64>,
    order: Option<usize>,
    #[serde(flatten)]
    metric: Mapping,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, untagged)]
enum Edit {
    Display { text: String },
    Normalized { normalized: f64 },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    channel: Option<String>,
    target: Option<f64>,
    tolerance: Option<f64>,
    min: Option<f64>,
    max: Option<f64>,
}

fn invalid(reason: impl ToString) -> Diagnostic {
    Diagnostic::invalid("invalid_suite", reason.to_string())
}

// Reject duplicate keys before deserialization. Explicit nulls never mean defaults.
fn check_values(value: &Value) -> Result<(), Diagnostic> {
    match value {
        Value::Null | Value::Tagged(_) => Err(invalid("nulls and YAML tags are not supported")),
        Value::Number(n) if !n.is_finite() => Err(invalid("expected a finite number")),
        Value::Sequence(items) => items.iter().try_for_each(check_values),
        Value::Mapping(map) => map.iter().try_for_each(|(key, value)| {
            check_values(key)?;
            check_values(value)
        }),
        _ => Ok(()),
    }
}

fn controls(parameters: Mapping) -> Result<Vec<Request>, Diagnostic> {
    // Preserve declaration order: a program edit can reset earlier controls.
    let mut edits = Overrides::default();
    for (key, value) in parameters {
        let selector = match key {
            Value::String(s) if !s.contains('=') => s,
            Value::Number(n) if n.is_u64() => n.to_string(),
            _ => return Err(invalid("expected a parameter title or ID")),
        };
        let edit = yaml_serde::from_value(value)
            .map_err(|_| invalid(format!("{selector}: expected text or normalized")))?;
        edits.0.push(match edit {
            Edit::Display { text } => (Mode::Display, format!("{selector}={text}")),
            Edit::Normalized { normalized } => {
                (Mode::Normalized, format!("{selector}={normalized}"))
            }
        });
    }
    edits.requests()
}

impl Rule {
    fn expand(self, metric: Metric, layout: Layout) -> Result<Vec<Assertion>, Diagnostic> {
        let expected = match (self.target, self.tolerance, self.min, self.max) {
            (Some(target), Some(tolerance), None, None)
                if tolerance >= 0.0
                    && (target - tolerance).is_finite()
                    && (target + tolerance).is_finite() =>
            {
                Expected::Target { target, tolerance }
            }
            (None, None, min, max)
                if (min.is_some() || max.is_some())
                    && min.zip(max).is_none_or(|(lo, hi)| lo <= hi) =>
            {
                Expected::Bounds { min, max }
            }
            _ => {
                return Err(invalid(format!(
                    "{metric}: supply a target and nonnegative tolerance or inclusive min/max bounds"
                )));
            }
        };
        let channels = layout.channels();
        if let Some(scope) = self.channel.as_deref()
            && !channels.contains(&scope)
        {
            return Err(invalid(format!(
                "{metric}: unknown channel {scope} for this layout"
            )));
        }
        Ok(channels
            .iter()
            .copied()
            .filter(|&channel| self.channel.as_deref().is_none_or(|scope| channel == scope))
            .map(|channel| Assertion {
                channel,
                metric,
                expected,
            })
            .collect())
    }
}

impl Test {
    fn prepare(self, settings: Settings) -> Result<Case, Diagnostic> {
        let id = self.id;
        if self.request.contains_key("signal") {
            if self.request.contains_key("probe") {
                return Err(invalid("supply either probe or signal, not both"));
            }
            return signal::prepare(id, settings, self.request);
        }
        match yaml_serde::from_value(Value::Mapping(self.request)).map_err(invalid)? {
            TestProbe::Tone {
                frequency_hz,
                level_dbfs_peak,
                expect,
            } => {
                let probe = Probe::Tone {
                    frequency_hz: frequency_hz.unwrap_or(DEFAULT_FREQUENCY_HZ),
                    level_dbfs_peak: level_dbfs_peak.unwrap_or(DEFAULT_LEVEL_DBFS_PEAK),
                };
                single(id, settings, probe, expect)
            }
            TestProbe::Silence { expect } => single(id, settings, Probe::Silence, expect),
            TestProbe::Delay {
                offset_frames,
                amplitude,
                threshold,
                preview_thresholds,
                expect_delay,
            } => {
                let defaults = crate::delay::Delay::DEFAULT;
                let pulse = crate::delay::Delay {
                    offset_frames: offset_frames.unwrap_or(defaults.offset_frames),
                    amplitude: amplitude.unwrap_or(defaults.amplitude),
                    threshold: threshold.unwrap_or(defaults.threshold),
                };
                let rules = expect_delay
                    .into_iter()
                    .map(|(key, value)| {
                        let metric = Metric::Delay {
                            metric: yaml_serde::from_value(key).map_err(invalid)?,
                        };
                        let rule: Rule = yaml_serde::from_value(value).map_err(invalid)?;
                        Ok((metric, rule))
                    })
                    .collect::<Result<Vec<_>, Diagnostic>>()?;
                let request = crate::delay::Request {
                    pulse,
                    options: crate::delay::Options {
                        preview_thresholds,
                        gates: vec![],
                        pulse_details: rules.iter().any(|(m, _)| m.needs_pulse_details()),
                    },
                };
                let mut points = request.plans(settings)?.map(|plan| Point {
                    plan,
                    assertions: Vec::new(),
                });
                if rules.is_empty() {
                    let names = super::metric::DelayMetric::ALL
                        .iter()
                        .map(|m| m.name())
                        .collect::<Vec<_>>();
                    return Err(invalid(format!(
                        "expect_delay requires at least one of {}",
                        names.join(", ")
                    )));
                }
                for (metric, rule) in rules {
                    // The selector is the excited input; both outputs contribute to the reading.
                    for assertion in rule.expand(metric, settings.layout)? {
                        let side = crate::delay::Side::BOTH
                            .into_iter()
                            .find(|side| side.name() == assertion.channel)
                            .expect("validated stereo selector");
                        points[side as usize].assertions.push(assertion);
                    }
                }
                Ok(Case::Delay {
                    id,
                    points: Box::new(points),
                })
            }
            TestProbe::Response {
                frequencies_hz,
                level_dbfs_peak,
                expect_points,
            } => {
                let measurement = Measurement::Response(crate::curve::Response {
                    frequencies_hz,
                    from_hz: None,
                    to_hz: None,
                    points: None,
                    level_dbfs_peak: level_dbfs_peak.unwrap_or(DEFAULT_LEVEL_DBFS_PEAK),
                });
                curve(id, settings, measurement, expect_points)
            }
            TestProbe::Distortion {
                frequency_hz,
                levels_dbfs_peak,
                band_from_hz,
                band_to_hz,
                max_order,
                expect_points,
            } => {
                let measurement = Measurement::Distortion(crate::curve::Distortion {
                    frequency_hz,
                    levels_dbfs_peak,
                    band_from_hz,
                    band_to_hz: Some(band_to_hz),
                    max_order,
                });
                curve(id, settings, measurement, expect_points)
            }
            TestProbe::Transfer {
                levels_dbfs_peak,
                frequency_hz,
                expect_points,
            } => {
                let measurement = Measurement::Transfer {
                    levels_dbfs_peak,
                    frequency_hz: frequency_hz.unwrap_or(DEFAULT_FREQUENCY_HZ),
                };
                curve(id, settings, measurement, expect_points)
            }
        }
    }
}

fn single(
    id: String,
    settings: Settings,
    probe: Probe,
    expect: Mapping,
) -> Result<Case, Diagnostic> {
    let plan = Plan::new(settings, probe)?;
    let assertions = metrics(&plan, expect)?;
    Ok(Case::Single {
        id,
        point: Box::new(Point { plan, assertions }),
    })
}

fn metrics(plan: &Plan, expect: Mapping) -> Result<Vec<Assertion>, Diagnostic> {
    if expect.is_empty() {
        return Err(invalid("expect must contain at least one assertion"));
    }
    let mut assertions = Vec::new();
    for (name, value) in expect {
        let key: Scalar =
            yaml_serde::from_value(name).map_err(|e| invalid(format!("expect: {e}")))?;
        let metric = Metric::Scalar { metric: key };
        match key.analyzer() {
            None if !plan.analyze.is_empty() || !matches!(plan.probe, Probe::Tone { .. }) => {
                return Err(invalid("expect.gain_db requires a named tone probe"));
            }
            Some(a)
                if !(plan.analyze.contains(&a)
                    || plan.analyze.is_empty() && a.required_signal().is_none()) =>
            {
                return Err(invalid(format!(
                    "expect.{metric}: missing analyzer in analyze"
                )));
            }
            _ => {}
        }
        let rule: Rule =
            yaml_serde::from_value(value).map_err(|e| invalid(format!("expect.{metric}: {e}")))?;
        let checks = rule.expand(metric, plan.settings.layout)?;
        if key.analyzer() == Some(crate::probe::Analyzer::Trajectory)
            && let Some(options) = plan.trajectory_plan
        {
            let channel = plan.settings.layout.channels()[options.output_index()];
            if checks.iter().any(|c| c.channel != channel) {
                return Err(invalid(format!(
                    "expect.{metric} requires channel: {channel}"
                )));
            }
        }
        assertions.extend(checks);
    }
    Ok(assertions)
}

fn curve(
    id: String,
    settings: Settings,
    measurement: Measurement,
    rules: Vec<PointRule>,
) -> Result<Case, Diagnostic> {
    if rules.is_empty() {
        return Err(invalid("expect_points must select at least one point"));
    }
    // Select exact drives or frequencies; -0 and 0 are the same point.
    let plans = measurement.plans(settings)?;
    let (curve, grid) = match measurement {
        Measurement::Response(args) => (Curve::Response, args.frequencies_hz),
        Measurement::Transfer {
            levels_dbfs_peak, ..
        } => (Curve::Transfer, levels_dbfs_peak),
        Measurement::Distortion(args) => (Curve::Distortion, args.levels_dbfs_peak),
        Measurement::Single(_) | Measurement::Delay(_) => unreachable!(),
    };
    for (i, value) in grid.iter().enumerate() {
        if grid[..i].contains(value) {
            return Err(invalid(format!(
                "ambiguous curve point: {value} occurs more than once"
            )));
        }
    }
    let mut points: Vec<_> = plans
        .into_iter()
        .map(|plan| Point {
            plan,
            assertions: Vec::new(),
        })
        .collect();
    for rule in rules {
        let value = match (curve, rule.frequency_hz, rule.level_dbfs_peak) {
            (Curve::Response, Some(hz), None) => hz,
            (Curve::Transfer | Curve::Distortion, None, Some(level)) => level,
            (Curve::Response, ..) => {
                return Err(invalid("select response points by frequency_hz only"));
            }
            (Curve::Transfer | Curve::Distortion, ..) => {
                return Err(invalid(format!(
                    "select {curve} points by level_dbfs_peak only"
                )));
            }
        };
        let index = grid
            .iter()
            .position(|&v| v == value)
            .ok_or_else(|| invalid(format!("no curve point matches {value}")))?;
        let point = &mut points[index];
        if rule.metric.len() != 1 {
            return Err(invalid("expect_points requires one metric per selector"));
        }
        let (name, limits) = rule.metric.into_iter().next().unwrap();
        let metric = if let Some(plan) = &point.plan.distortion {
            use DistortionMetric::*;
            let order = rule.order;
            let harmonic = order.is_some_and(|n| (2..=plan.last_order).contains(&n));
            Metric::Distortion(match (name.as_str(), order) {
                (Some("thd_percent"), None) => ThdPercent,
                (Some("thdn_percent"), None) => ThdnPercent,
                (Some("harmonic_dbfs_peak"), Some(order)) if harmonic => HarmonicDbfsPeak { order },
                (Some("harmonic_dbc"), Some(order)) if harmonic => HarmonicDbc { order },
                _ => {
                    return Err(invalid(format!(
                        "expected thd_percent or thdn_percent without order, or harmonic_dbfs_peak or harmonic_dbc with order 2–{}",
                        plan.last_order
                    )));
                }
            })
        } else if name.as_str() == Some("gain_db") && rule.order.is_none() {
            Metric::Scalar {
                metric: Scalar::GainDb,
            }
        } else {
            return Err(invalid("expected gain_db without order"));
        };
        let limits: Rule = yaml_serde::from_value(limits).map_err(invalid)?;
        let checks = limits.expand(metric, settings.layout)?;
        // Gain is unique per point; distortion per metric, order and channel.
        if point.assertions.iter().any(|a| {
            point.plan.distortion.is_none()
                || (a.metric == metric && checks.iter().any(|c| c.channel == a.channel))
        }) {
            return Err(invalid(format!(
                "duplicate selector for curve point {value}"
            )));
        }
        point.assertions.extend(checks);
    }
    for (level, point) in grid.into_iter().zip(&points) {
        if let Some(plan) = &point.plan.distortion {
            for channel in settings.layout.channels() {
                distortion::validate(level, channel, plan, &point.assertions)?;
            }
        }
    }
    Ok(Case::Curve { id, curve, points })
}

impl Suite {
    pub(super) fn parse(
        source: &str,
        directory: &Path,
        plugin: Option<&Path>,
    ) -> Result<Self, Diagnostic> {
        let value = yaml_serde::from_str(source).map_err(invalid)?;
        check_values(&value)?;
        let doc: Document = yaml_serde::from_value(value).map_err(invalid)?;
        if doc.version != 1 || doc.tests.is_empty() {
            return Err(invalid("expected version 1 and at least one test"));
        }
        if doc.class_id.as_ref().is_some_and(|s| s.trim().is_empty()) {
            return Err(invalid("empty class_id"));
        }
        // Do not canonicalize or check the old path before applying the override.
        let path = match plugin {
            Some(path) => path.to_owned(),
            None if doc.plugin.as_os_str().is_empty() => return Err(invalid("empty plugin path")),
            None => directory.join(doc.plugin),
        };
        let requests = controls(doc.parameters)?;
        let mut ids = HashSet::new();
        let mut cases = Vec::new();
        let mut budget = crate::trajectory::Budget::default();
        for (index, test) in doc.tests.into_iter().enumerate() {
            let id = test.id.clone();
            if id.trim().is_empty() || ids.contains(&id) {
                return Err(invalid(format!("empty or duplicate test ID: {id:?}")));
            }
            let defaults = DEFAULT_SETTINGS;
            let settings = Settings {
                sample_rate_hz: doc.sample_rate_hz.unwrap_or(defaults.sample_rate_hz),
                block_frames: doc.block_frames.unwrap_or(defaults.block_frames),
                layout: doc.layout.unwrap_or(defaults.layout),
                settle_ms: test.settle_ms.unwrap_or(defaults.settle_ms),
                measure_ms: test.measure_ms.unwrap_or(defaults.measure_ms),
            };
            let case = test
                .prepare(settings)
                .and_then(|case| {
                    if let Case::Single { point, .. } = &case
                        && let Some(options) = point.plan.trajectory_options()
                    {
                        budget.charge(&point.plan, options)?;
                    }
                    Ok(case)
                })
                .map_err(|mut error| {
                    error.message = format!("tests[{index}] {id}: {}", error.message);
                    error
                })?;
            cases.push(case);
            ids.insert(id);
        }
        Ok(Self {
            path,
            class_id: doc.class_id,
            requests,
            cases,
        })
    }
}
