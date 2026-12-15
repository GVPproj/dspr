//! Read and validate the entire suite before starting the first helper.

use super::{Assertion, Case, Expected, Metric, Suite};
use crate::controls::{Mode, Overrides, Request};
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
#[serde(deny_unknown_fields)]
struct Test {
    id: String,
    probe: String,
    frequency_hz: Option<f64>,
    level_dbfs_peak: Option<f64>,
    settle_ms: Option<f64>,
    measure_ms: Option<f64>,
    expect: Mapping,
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

// Parse a YAML tree first: duplicate mapping keys must never overwrite an
// assertion or an edit. Explicit nulls are not requests to use defaults.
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

impl Test {
    fn prepare(self, settings: Settings) -> Result<Case, Diagnostic> {
        let probe = match self.probe.as_str() {
            "tone" => Probe::Tone {
                frequency_hz: self.frequency_hz.unwrap_or(DEFAULT_FREQUENCY_HZ),
                level_dbfs_peak: self.level_dbfs_peak.unwrap_or(DEFAULT_LEVEL_DBFS_PEAK),
            },
            "silence" if self.frequency_hz.is_none() && self.level_dbfs_peak.is_none() => {
                Probe::Silence
            }
            "silence" => return Err(invalid("silence does not take frequency or level")),
            _ => return Err(invalid("expected probe tone or silence")),
        };
        let plan = Plan::new(settings, probe)?;
        let mut assertions = Vec::new();
        for (name, value) in self.expect {
            let metric: Metric = yaml_serde::from_value(name).map_err(invalid)?;
            if matches!((probe, metric), (Probe::Silence, Metric::GainDb)) {
                return Err(invalid("gain_db requires a tone reference"));
            }
            let rule: Rule = yaml_serde::from_value(value).map_err(invalid)?;
            let expected = match (rule.target, rule.tolerance, rule.min, rule.max) {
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
            let channels = settings.layout.channels();
            if let Some(scope) = rule.channel.as_deref()
                && !channels.contains(&scope)
            {
                return Err(invalid(format!(
                    "{metric}: unknown channel {scope} for this layout"
                )));
            }
            for &channel in channels {
                if rule.channel.as_deref().is_none_or(|scope| channel == scope) {
                    assertions.push(Assertion {
                        channel,
                        metric,
                        expected,
                    });
                }
            }
        }
        if assertions.is_empty() {
            return Err(invalid("expect must contain at least one assertion"));
        }
        Ok(Case {
            id: self.id,
            plan,
            assertions,
        })
    }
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
        for test in doc.tests {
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
            cases.push(test.prepare(settings).map_err(|mut error| {
                error.message = format!("{id}: {}", error.message);
                error
            })?);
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
