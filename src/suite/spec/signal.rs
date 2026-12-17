//! Resolve the analyzers and exact selectors of one shared render before
//! loading the plugin. Bins are global FFT indices; transitions identify a
//! single edge in one repetition, never an average over cycles.

use super::{
    Case, Diagnostic, Mapping, Metric, Plan, Point, Probe, Rule, Selector, Settings, Value,
    invalid, metrics,
};
use crate::probe::Analyzer;
use crate::suite::Transition;
use serde::Deserialize;
use std::collections::HashSet;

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
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BinRule {
    frequency_hz: f64,
    response_gain_db: Option<Rule>,
    coherence: Option<Rule>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TimingRule {
    repetition: usize,
    transition: Transition,
    duration_ms: Option<Rule>,
    overshoot_db: Option<Rule>,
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
        Signal::Envelope(envelope) => Probe::Envelope(envelope),
    };
    let mut plan = Plan::new(settings, probe)?;
    plan.analyze = request.analyze;
    if plan.analyze.contains(&Analyzer::Impulse) && !matches!(probe, Probe::Impulse(_)) {
        return Err(invalid("analyze: impulse requires an impulse signal"));
    }
    if plan.analyze.contains(&Analyzer::Step) && !matches!(probe, Probe::Step(_)) {
        return Err(invalid("analyze: step requires a step signal"));
    }
    if plan.analyze.contains(&Analyzer::Envelope) && !matches!(probe, Probe::Envelope(_)) {
        return Err(invalid("analyze: envelope requires an envelope signal"));
    }
    if plan.analyze.contains(&Analyzer::Response) {
        if !matches!(probe, Probe::Noise(_)) {
            return Err(invalid("analyze: response requires a noise signal"));
        }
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
    let mut expand_selected = |selector, path: &str, rules: [(Metric, Option<Rule>); 2]| {
        if rules.iter().all(|(_, check)| check.is_none()) {
            return Err(invalid(format!(
                "{path}: expected {} or {}",
                rules[0].0, rules[1].0
            )));
        }
        for (metric, check) in rules {
            if let Some(check) = check {
                assertions.extend(
                    check
                        .expand(metric, settings.layout, Some(selector))
                        .map_err(|e| invalid(format!("{path}.{}", e.message)))?,
                );
            }
        }
        Ok(())
    };
    if let Some(rules) = request.expect_bins {
        if rules.is_empty() {
            return Err(invalid("expect_bins must select at least one bin"));
        }
        let (Some(grid), Probe::Noise(noise)) = (&plan.fft, probe) else {
            unreachable!("validated response analyzer")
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
            expand_selected(
                Selector::Bin {
                    frequency_hz: hz,
                    bin,
                },
                &path,
                [
                    (Metric::ResponseGainDb, rule.response_gain_db),
                    (Metric::Coherence, rule.coherence),
                ],
            )?;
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
            expand_selected(
                Selector::Timing {
                    repetition: rule.repetition,
                    transition: rule.transition,
                },
                &path,
                [
                    (Metric::DurationMs, rule.duration_ms),
                    (Metric::OvershootDb, rule.overshoot_db),
                ],
            )?;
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
