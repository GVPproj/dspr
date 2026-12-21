//! Select global FFT bins and individual transitions on one shared render.

use super::{
    Case, Diagnostic, Mapping, Metric, Plan, Point, Probe, Rule, Settings, Value, invalid, metrics,
};
use crate::envelope::Edge;
use crate::probe::Analyzer;
use crate::suite::metric::{BinMetric, TimingMetric};
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    signal: Signal,
    analyze: Vec<Analyzer>,
    fft: Option<crate::spectrum::Options>,
    expect: Option<Mapping>,
    expect_bins: Option<Vec<BinRule>>,
    expect_transitions: Option<Vec<TimingRule>>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
enum Signal {
    Silence {},
    Tone {
        frequency_hz: f64,
        level_dbfs_peak: f64,
    },
    Noise(crate::noise::Noise),
    Impulse(crate::impulse::Impulse),
    Step(crate::step::Step),
    Envelope(crate::envelope::Envelope),
    Modulation(crate::modulation::Modulation),
    Motion(crate::motion::Motion),
}

#[derive(Deserialize)]
struct BinRule {
    frequency_hz: f64,
    #[serde(flatten)]
    checks: BTreeMap<BinMetric, Rule>,
}

#[derive(Deserialize)]
struct TimingRule {
    repetition: usize,
    transition: Edge,
    #[serde(flatten)]
    checks: BTreeMap<TimingMetric, Rule>,
}

pub(super) fn prepare(id: String, settings: Settings, fields: Mapping) -> Result<Case, Diagnostic> {
    let request: Request = yaml_serde::from_value(Value::Mapping(fields))
        .map_err(|e| invalid(format!("signal test: {e}")))?;
    if request.analyze.is_empty() {
        return Err(invalid("analyze must contain at least one analyzer"));
    }
    for (index, analyzer) in request.analyze.iter().enumerate() {
        if request.analyze[..index].contains(analyzer) {
            return Err(invalid(format!("analyze[{index}]: duplicate analyzer")));
        }
    }
    let probe = match request.signal {
        Signal::Silence {} => Probe::Silence,
        Signal::Tone {
            frequency_hz,
            level_dbfs_peak,
        } => Probe::Tone {
            frequency_hz,
            level_dbfs_peak,
        },
        Signal::Noise(noise) => Probe::Noise(noise),
        Signal::Impulse(pulse) => Probe::Impulse(pulse),
        Signal::Step(step) => Probe::Step(step),
        Signal::Modulation(p) => Probe::Modulation(p),
        Signal::Motion(p) => Probe::Motion(p),
        Signal::Envelope(envelope) => Probe::Envelope(envelope),
    };
    let mut plan = Plan::new(settings, probe)?;
    plan.analyze = request.analyze;
    for analyzer in &plan.analyze {
        if let Some(required) = analyzer.required_signal()
            && !required.matches(probe)
        {
            return Err(invalid(
                format!("analyze: {analyzer:?} requires signal type {required:?}").to_lowercase(),
            ));
        }
    }
    if plan.analyze.contains(&Analyzer::Response) {
        let options = request
            .fft
            .ok_or_else(|| invalid("fft required for response"))?;
        plan = plan
            .with_fft(options)
            .map_err(|e| invalid(format!("fft: {}", e.message)))?;
    } else if request.fft.is_some() || request.expect_bins.is_some() {
        return Err(invalid("fft and expect_bins require response in analyze"));
    }
    let mut assertions = match request.expect {
        Some(expect) => metrics(&plan, expect)?,
        None => Vec::new(),
    };
    let mut expand = |path: &str, metric: Metric, rule: Rule| -> Result<(), Diagnostic> {
        assertions.extend(
            rule.expand(metric, settings.layout)
                .map_err(|e| invalid(format!("{path}.{}", e.message)))?,
        );
        Ok(())
    };
    if let Some(rules) = request.expect_bins {
        if rules.is_empty() {
            return Err(invalid("expect_bins must select at least one bin"));
        }
        let (Some(grid), Probe::Noise(noise)) = (&plan.fft, probe) else {
            return Err(invalid("expect_bins requires noise and an FFT grid"));
        };
        let mut selected = HashSet::new();
        for (index, rule) in rules.into_iter().enumerate() {
            let hz = rule.frequency_hz;
            let path = format!("expect_bins[{index}]");
            let bin = grid.exact_bin(hz)
                .filter(|_| (noise.from_hz..=noise.to_hz).contains(&hz))
                .ok_or_else(|| invalid(format!("{path}.frequency_hz: {hz} Hz is not an exact bin in both source and FFT bands")))?;
            if !selected.insert(bin) {
                return Err(invalid(format!("{path}.frequency_hz: duplicate bin {bin}")));
            }
            if rule.checks.is_empty() {
                return Err(invalid(format!("{path}: expected a bin metric")));
            }
            for (metric, check) in rule.checks {
                expand(
                    &path,
                    Metric::Bin {
                        metric,
                        frequency_hz: hz,
                        bin,
                    },
                    check,
                )?;
            }
        }
    }
    if let Some(rules) = request.expect_transitions {
        let Probe::Envelope(envelope) = probe else {
            return Err(invalid("expect_transitions requires an envelope signal"));
        };
        if !plan.analyze.contains(&Analyzer::Envelope) || envelope.burst || rules.is_empty() {
            return Err(invalid(
                "expect_transitions requires a nonempty list, analyze: [envelope] and burst: false",
            ));
        }
        let mut selected = HashSet::new();
        for (index, rule) in rules.into_iter().enumerate() {
            let path = format!("expect_transitions[{index}]");
            if !(1..=envelope.repetitions).contains(&rule.repetition) {
                return Err(invalid(format!(
                    "{path}.repetition: expected 1..={}",
                    envelope.repetitions
                )));
            }
            if !selected.insert((rule.repetition, rule.transition)) {
                return Err(invalid(format!(
                    "{path}: duplicate transition in this repetition"
                )));
            }
            if rule.checks.is_empty() {
                return Err(invalid(format!("{path}: expected a transition metric")));
            }
            for (metric, check) in rule.checks {
                expand(
                    &path,
                    Metric::Timing {
                        metric,
                        repetition: rule.repetition,
                        transition: rule.transition,
                    },
                    check,
                )?;
            }
        }
    }
    if assertions.is_empty() {
        return Err(invalid(
            "expected at least one assertion in expect, expect_bins or expect_transitions",
        ));
    }
    Ok(Case::Single {
        id,
        point: Point { plan, assertions },
    })
}
