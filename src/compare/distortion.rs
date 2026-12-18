//! Compare the coherent FFT readings already made by the distortion probe.
//! A missing carrier prevents relative readings, not absolute harmonic levels.

use super::Reading;
use crate::distortion::Output;
use crate::host::Diagnostic;
use crate::probe::{Plan, Probe, Report};
use serde::Serialize;

const FUNDAMENTAL: &str = "fundamental_unresolved_or_below_floor";
const HARMONIC: &str = "harmonic_unresolved_or_below_floor";

#[derive(Debug, Serialize)]
pub(crate) struct Channel {
    pub(crate) channel: &'static str,
    pub(crate) fundamental_gain_db: Reading,
    pub(crate) thd_percent: Reading,
    pub(crate) thdn_percent: Reading,
    pub(crate) harmonics: Vec<Harmonic>,
}

#[derive(Debug, Serialize)]
pub(crate) struct Harmonic {
    pub(crate) order: usize,
    pub(crate) frequency_hz: f64,
    pub(crate) dbfs_peak: Reading,
    pub(crate) dbc: Reading,
}

/// The caller has checked the shared plan and input, controls and raw audio.
pub(super) fn compare(a: &Report, b: &Report) -> Result<Vec<Channel>, Diagnostic> {
    fn outputs(report: &Report) -> Result<&[Output], Diagnostic> {
        report
            .analysis
            .as_ref()
            .and_then(|analysis| analysis.distortion.as_deref())
            .ok_or_else(|| Diagnostic::invalid("unavailable_window", "missing distortion analysis"))
    }
    compare_outputs(&a.plan, outputs(a)?, outputs(b)?)
}

fn compare_outputs(plan: &Plan, a: &[Output], b: &[Output]) -> Result<Vec<Channel>, Diagnostic> {
    let mismatch = |message| Diagnostic::invalid("incompatible_observations", message);
    let Probe::Tone {
        level_dbfs_peak, ..
    } = plan.probe
    else {
        return Err(mismatch("expected a distortion tone"));
    };
    let fft = plan
        .distortion
        .as_ref()
        .ok_or_else(|| mismatch("missing distortion plan"))?;
    let names = plan.settings.layout.channels();
    for outputs in [a, b] {
        if outputs.len() != names.len() {
            return Err(mismatch("unexpected distortion channel count"));
        }
        for (out, &name) in outputs.iter().zip(names) {
            if out.channel != name {
                return Err(mismatch("unexpected distortion channel order"));
            }
            if out.harmonics.len() != fft.last_order - 1 {
                return Err(mismatch("unexpected harmonic count"));
            }
            for (h, order) in out.harmonics.iter().zip(2..) {
                if h.order != order
                    || h.frequency_hz != fft.grid.frequency_hz(order * fft.carrier_bin)
                {
                    return Err(mismatch("unexpected harmonic order or frequency"));
                }
            }
        }
    }
    Ok(a.iter()
        .zip(b)
        .map(|(a, b)| Channel::new(a, b, level_dbfs_peak))
        .collect())
}

impl Channel {
    fn new(a: &Output, b: &Output, drive: f64) -> Self {
        // Use the input sine peak, not broadband RMS gain or the largest sample.
        let gain = |out: &Output| out.fundamental_dbfs_peak.map(|peak| peak - drive);
        let relative = |reference, candidate, reason| {
            let why = |out: &Output| {
                if out.fundamental_dbfs_peak.is_none() {
                    FUNDAMENTAL
                } else {
                    reason
                }
            };
            Reading::new(reference, candidate, why(a), why(b))
        };
        Self {
            channel: a.channel,
            fundamental_gain_db: Reading::new(gain(a), gain(b), FUNDAMENTAL, FUNDAMENTAL),
            thd_percent: relative(a.thd_percent, b.thd_percent, "no_resolved_harmonics"),
            thdn_percent: relative(a.thdn_percent, b.thdn_percent, "residual_below_floor"),
            harmonics: a
                .harmonics
                .iter()
                .zip(&b.harmonics)
                .map(|(x, y)| Harmonic {
                    order: x.order,
                    frequency_hz: x.frequency_hz,
                    dbfs_peak: Reading::new(x.dbfs_peak, y.dbfs_peak, HARMONIC, HARMONIC),
                    dbc: relative(x.dbc, y.dbc, HARMONIC),
                })
                .collect(),
        }
    }

    pub(super) fn print(&self) {
        println!("  {}:", self.channel);
        print_reading("fundamental gain (dB)", &self.fundamental_gain_db, "dB");
        print_reading("THD (%)", &self.thd_percent, "percentage points");
        print_reading("THD+N (%)", &self.thdn_percent, "percentage points");
        for h in &self.harmonics {
            println!("    H{} {} Hz:", h.order, h.frequency_hz);
            print_reading("  dBFS peak", &h.dbfs_peak, "dB");
            print_reading("  dBc", &h.dbc, "dB");
        }
    }
}

fn print_reading(label: &str, reading: &Reading, delta_unit: &str) {
    let unavailable = |reason: &str| format!("unavailable ({})", reason.replace('_', " "));
    if let Some(reason) = reading.reference_unavailable
        && reading.candidate_unavailable == Some(reason)
    {
        println!("    {label}: both {}", unavailable(reason));
        return;
    }
    let side = |value: Option<f64>, reason: Option<&str>| match value {
        Some(v) if v != 0. && v.abs() < 1e-6 => format!("{v:.6e}"),
        Some(v) => format!("{v:.6}"),
        None => unavailable(reason.expect("missing reading has a reason")),
    };
    let delta = match reading.delta {
        Some(v) if v != 0. && v.abs() < 1e-6 => format!("{v:+.6e} {delta_unit}"),
        Some(v) => format!("{v:+.6} {delta_unit}"),
        None => "unavailable".to_owned(),
    };
    println!(
        "    {label}: reference {}  candidate {}  Δ {delta}",
        side(reading.reference, reading.reference_unavailable),
        side(reading.candidate, reading.candidate_unavailable),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curve::{Distortion, Measurement};
    use crate::probe::{self, Settings};
    use std::f64::consts::TAU;

    fn plan() -> Plan {
        Measurement::Distortion(Distortion {
            frequency_hz: 1000.,
            levels_dbfs_peak: vec![db(0.5)],
            band_from_hz: 20.,
            band_to_hz: Some(20000.),
            max_order: 3,
        })
        .plans(Settings {
            sample_rate_hz: 48_000,
            settle_ms: 0.,
            measure_ms: 10.,
            ..probe::DEFAULT_SETTINGS
        })
        .unwrap()
        .remove(0)
    }

    fn db(peak: f64) -> f64 {
        20. * peak.log10()
    }

    fn close(value: Option<f64>, expected: f64) {
        assert!(
            (value.unwrap() - expected).abs() < 0.0001,
            "{value:?} vs {expected}"
        );
    }

    #[test]
    fn only_absolute_peaks_survive_a_missing_carrier_on_one_channel() {
        let plan = plan();
        let input = plan.stimulus(0).unwrap();
        // 480-frame rectangular FFT: H1, H3 and a non-harmonic 1500 Hz residual.
        let signal = |h1: f64, h3: f64, spur: f64| {
            (0..input.len())
                .map(|i| {
                    let t = TAU * i as f64 / 48.;
                    (h1 * t.sin() + h3 * (3. * t).sin() + spur * (1.5 * t).sin()) as f32
                })
                .collect()
        };
        let analyze = |channels: [Vec<f32>; 2]| {
            probe::analyze(&plan, &input, &channels, 0, 0)
                .unwrap()
                .distortion
                .unwrap()
        };
        let a = analyze([signal(0.5, 0.05, 0.), signal(0.5, 0.05, 0.)]);
        let b = analyze([signal(0.25, 0.015, 0.02), signal(0., 0.1, 0.)]);
        let rows = compare_outputs(&plan, &a, &b).unwrap();
        let left = &rows[0];
        close(left.fundamental_gain_db.delta, db(0.5));
        close(left.thd_percent.delta, -4.);
        close(left.thdn_percent.delta, 0.);
        close(left.harmonics[1].dbfs_peak.delta, db(0.3));
        close(left.harmonics[1].dbc.delta, db(0.6));
        let right = &rows[1];
        close(right.harmonics[1].dbfs_peak.delta, db(2.));
        for metric in [
            &right.fundamental_gain_db,
            &right.thd_percent,
            &right.thdn_percent,
            &right.harmonics[1].dbc,
        ] {
            assert!(metric.reference.is_some());
            assert_eq!(metric.candidate_unavailable, Some(FUNDAMENTAL));
            assert_eq!(metric.delta, None);
        }
    }

    #[test]
    fn do_not_zip_truncated_reordered_or_off_grid_readings() {
        let plan = plan();
        let input = plan.input(0).unwrap();
        let analyze = || {
            probe::analyze_channels(&plan, &input, &input, 0, 0)
                .unwrap()
                .distortion
                .unwrap()
        };
        let valid = analyze();
        let mut outputs = analyze();
        let rejected = |rows: &[Output]| {
            assert!(compare_outputs(&plan, &valid, rows).is_err());
            assert!(compare_outputs(&plan, rows, &valid).is_err());
        };
        compare_outputs(&plan, &valid, &outputs).unwrap();
        rejected(&outputs[..1]);
        outputs.swap(0, 1);
        rejected(&outputs);
        outputs.swap(0, 1);
        outputs[1].harmonics[0].frequency_hz += 1.;
        rejected(&outputs);
        outputs[1].harmonics[0].frequency_hz -= 1.;
        outputs[1].harmonics[0].order = 3;
        rejected(&outputs);
        outputs[1].harmonics[0].order = 2;
        outputs[1].harmonics.pop();
        rejected(&outputs);
    }
}
