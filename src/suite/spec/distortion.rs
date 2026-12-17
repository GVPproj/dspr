//! Necessary conditions for one drive and output channel, after selector expansion.

use super::{Assertion, Diagnostic, Expected, Metric, Selector, invalid};
use crate::distortion::AnalysisPlan;
use crate::signal::amplitude;

pub(super) fn validate(
    level: f64,
    channel: &str,
    plan: &AnalysisPlan,
    assertions: &[Assertion],
) -> Result<(), Diagnostic> {
    let conflict = |reason: &str| {
        invalid(format!(
            "distortion at {level} dBFS peak, {channel}: {reason}"
        ))
    };
    let rule = |metric, selector| {
        assertions
            .iter()
            .find(|a| a.channel == channel && a.metric == metric && a.selector == selector)
            .map(|a| a.expected)
    };
    let bounds = |rule: Option<Expected>| rule.map(Expected::bounds).unwrap_or_default();

    // dBc = line dBFS - output fundamental dBFS. Both levels must resolve,
    // but neither the input drive nor 0 dBFS caps the output fundamental.
    let floor = plan.floor_dbfs_peak;
    let mut carrier_min = floor;
    let mut carrier_max = f64::INFINITY;
    let mut lines = Vec::new();
    for order in 2..=plan.last_order {
        let selector = Some(Selector::Harmonic { order });
        let peak = rule(Metric::HarmonicDbfsPeak, selector);
        let dbc = rule(Metric::HarmonicDbc, selector);
        if peak.is_none() && dbc.is_none() {
            continue;
        }
        let (peak_min, peak_max) = bounds(peak);
        let (dbc_min, dbc_max) = bounds(dbc);
        let peak_min = peak_min.unwrap_or(floor).max(floor);
        let peak_max = peak_max.unwrap_or(f64::INFINITY);
        if peak_max < floor {
            return Err(conflict(&format!(
                "H{order} harmonic_dbfs_peak max is below the {floor} dBFS peak floor"
            )));
        }
        let dbc_min = dbc_min.unwrap_or(f64::NEG_INFINITY);
        carrier_min = carrier_min.max(peak_min - dbc_max.unwrap_or(f64::INFINITY));
        carrier_max = carrier_max.min(peak_max - dbc_min);
        lines.push((peak_min, dbc_min));
    }
    // Leave room for roundoff in dB subtraction and in the independently
    // accumulated FFT powers below. Actual assertions remain inclusive and exact.
    if carrier_min > carrier_max + 1e-10 {
        return Err(conflict(
            "harmonic limits require incompatible output fundamental levels",
        ));
    }

    // Each selected order contributes once to THD, which is part of THD+N.
    let harmonic_min = lines.into_iter().fold(0.0_f64, |total, (peak, dbc)| {
        total.hypot(100. * amplitude(dbc.max(peak - carrier_max)))
    });
    let (thd_min, thd_max) = bounds(rule(Metric::ThdPercent, None));
    let (_, thdn_max) = bounds(rule(Metric::ThdnPercent, None));
    let required = harmonic_min.max(thd_min.unwrap_or(0.));
    for (metric, max) in [
        (Metric::ThdPercent, thd_max),
        (Metric::ThdnPercent, thdn_max),
    ] {
        if let Some(max) = max
            && required > max * (1. + 1e-12)
        {
            return Err(conflict(&format!(
                "{metric} max {max}% is below the required minimum {required}%"
            )));
        }
    }
    Ok(())
}
