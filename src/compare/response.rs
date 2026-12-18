//! No interpolation or cross-estimator subtraction. Count the requested grid
//! before rendering so a failed pair cannot disappear from the denominator.

use super::Reading;
use crate::curve::{self, Fundamental};
use crate::host::Diagnostic;
use crate::probe::{self, Plan, Probe};
use crate::spectrum::{ResponseBin, Unavailable};
use serde::Serialize;

#[derive(Serialize)]
pub(super) struct Response {
    pub channel: &'static str,
    pub frequency_hz: f64,
    pub gain_db: Reading,
    #[serde(flatten)]
    timing: Option<Timing>,
}

#[derive(Serialize)]
struct Timing {
    bin: usize,
    phase_delta_rad: Option<f64>,
    group_delay_delta_seconds: Option<f64>,
}

#[derive(Serialize)]
pub(super) struct Summary {
    channel: &'static str,
    band_hz: [f64; 2],
    weighting: &'static str,
    total: usize,
    included: usize,
    rms_error_db: Option<f64>,
    max_abs_error_db: Option<f64>,
    max_abs_error_hz: Option<f64>,
}

pub(super) fn grid(plans: &[Plan]) -> Vec<Summary> {
    let first = &plans[0];
    let (band_hz, weighting, total) = if let Some(grid) = &first.fft {
        (grid.band_hz, "equal_per_bin", grid.bins.len())
    } else {
        let mut band = [f64::INFINITY, 0_f64];
        for plan in plans {
            let Probe::Tone { frequency_hz, .. } = plan.probe else {
                unreachable!()
            };
            band = [band[0].min(frequency_hz), band[1].max(frequency_hz)];
        }
        (band, "equal_per_point", plans.len())
    };
    first
        .settings
        .layout
        .channels()
        .iter()
        .map(|&channel| Summary {
            channel,
            band_hz,
            weighting,
            total,
            included: 0,
            rms_error_db: None,
            max_abs_error_db: None,
            max_abs_error_hz: None,
        })
        .collect()
}

impl Summary {
    pub fn score<'a>(&mut self, rows: impl Iterator<Item = &'a Response>) {
        let mut power = 0.;
        for row in rows.filter(|r| r.channel == self.channel) {
            let Some(delta) = row.gain_db.delta else {
                continue;
            };
            self.included += 1;
            power += delta * delta;
            if self.max_abs_error_db.is_none_or(|max| delta.abs() > max) {
                self.max_abs_error_db = Some(delta.abs());
                self.max_abs_error_hz = Some(row.frequency_hz);
            }
        }
        if self.included > 0 {
            self.rms_error_db = Some((power / self.included as f64).sqrt());
        }
    }

    pub fn print(&self) {
        let [lo, hi] = self.band_hz;
        print!(
            "{}: {lo}–{hi} Hz  {}  {}/{} gains included",
            self.channel, self.weighting, self.included, self.total
        );
        match (
            self.rms_error_db,
            self.max_abs_error_db,
            self.max_abs_error_hz,
        ) {
            (Some(rms), Some(max), Some(hz)) => {
                println!("  RMS error {rms:.6} dB  max |error| {max:.6} dB at {hz} Hz")
            }
            _ => println!("  no score"),
        }
    }
}

pub(super) fn stepped(
    hz: f64,
    a: (&probe::Report, &probe::Audio),
    b: (&probe::Report, &probe::Audio),
) -> Vec<Response> {
    let reason = |fit: &Fundamental| match fit.unavailable {
        Some(curve::Unavailable::IllConditioned) => "ill_conditioned",
        Some(curve::Unavailable::InvalidAudio) => "invalid_audio",
        _ => "below_floor",
    };
    curve::fit_channels(a.0, a.1)
        .into_iter()
        .zip(curve::fit_channels(b.0, b.1))
        .map(|(a, b)| Response {
            channel: a.channel,
            frequency_hz: hz,
            gain_db: Reading::new(
                a.fundamental_gain_db,
                b.fundamental_gain_db,
                reason(&a),
                reason(&b),
            ),
            timing: None,
        })
        .collect()
}

fn reason(bin: &ResponseBin) -> &'static str {
    match bin.unavailable {
        Some(Unavailable::TooFewSegments) => "too_few_segments",
        Some(Unavailable::OutsideSourceBand) => "outside_source_band",
        Some(Unavailable::BelowInputFloor) => "below_input_floor",
        Some(Unavailable::SilentOutput) => "silent_output",
        Some(Unavailable::LowCoherence) => "low_coherence",
        None => "no_transfer",
    }
}

fn timing(a: &ResponseBin, b: &ResponseBin) -> Timing {
    // Unwrapped phases can have unrelated turn counts after a gap. Subtract
    // on the circle, not on those branches. Never differentiate across gaps.
    Timing {
        bin: a.bin,
        phase_delta_rad: b
            .timing
            .phase_rad
            .zip(a.timing.phase_rad)
            .map(|(b, a)| crate::phase::principal(b - a)),
        group_delay_delta_seconds: b
            .timing
            .group_delay_seconds
            .zip(a.timing.group_delay_seconds)
            .map(|(b, a)| b - a),
    }
}

pub(super) fn noise(a: &probe::Report, b: &probe::Report) -> Result<Vec<Response>, Diagnostic> {
    let mismatch = || {
        Diagnostic::invalid(
            "incompatible_observations",
            "missing or different H1 channel or FFT bin",
        )
    };
    let grid = a.plan.fft.as_ref().ok_or_else(mismatch)?;
    let channels = a.plan.settings.layout.channels();
    let [first, second] = [a, b].map(|report| {
        report
            .analysis
            .as_ref()?
            .spectrum
            .as_ref()
            .map(|s| &s.outputs)
    });
    let (first, second) = first.zip(second).ok_or_else(mismatch)?;
    if first.len() != channels.len() || second.len() != channels.len() {
        return Err(mismatch());
    }
    let mut rows = Vec::with_capacity(channels.len() * grid.bins.len());
    for ((a, b), &channel) in first.iter().zip(second).zip(channels) {
        if a.channel != channel || b.channel != channel {
            return Err(mismatch());
        }
        let (left, right) = a
            .response
            .as_ref()
            .zip(b.response.as_ref())
            .ok_or_else(mismatch)?;
        if left.len() != grid.bins.len() || right.len() != grid.bins.len() {
            return Err(mismatch());
        }
        for ((a, b), bin) in left.iter().zip(right).zip(grid.bins.clone()) {
            let frequency_hz = grid.frequency_hz(bin);
            if a.bin != bin
                || b.bin != bin
                || a.frequency_hz != frequency_hz
                || b.frequency_hz != frequency_hz
            {
                return Err(mismatch());
            }
            rows.push(Response {
                channel,
                frequency_hz,
                gain_db: Reading::new(a.gain_db, b.gain_db, reason(a), reason(b)),
                timing: Some(timing(a, b)),
            });
        }
    }
    Ok(rows)
}

impl Response {
    pub fn print(&self) {
        let g = self.gain_db;
        let show = |v: Option<f64>, reason: Option<&str>| {
            v.map_or_else(
                || reason.unwrap_or("unavailable").to_string(),
                |v| format!("{v:+.6}"),
            )
        };
        print!(
            "  {} {} Hz: gain {} → {} dB  Δ {} dB",
            self.channel,
            self.frequency_hz,
            show(g.reference, g.reference_unavailable),
            show(g.candidate, g.candidate_unavailable),
            show(g.delta, None)
        );
        if let Some(t) = &self.timing {
            print!(
                "  Δphase {} rad  Δdelay {} s",
                show(t.phase_delta_rad, None),
                show(t.group_delay_delta_seconds, None)
            );
        }
        println!();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustfft::num_complex::Complex64;
    use std::f64::consts::PI;

    #[test]
    fn missing_rows_and_one_sided_gaps_count_toward_coverage_not_rms() {
        let plans: Vec<_> = [200., 400., 100., 300.]
            .map(|frequency_hz| {
                Plan::new(
                    probe::DEFAULT_SETTINGS,
                    Probe::Tone {
                        frequency_hz,
                        level_dbfs_peak: -18.,
                    },
                )
                .unwrap()
            })
            .into();
        let mut summary = grid(&plans);
        let rows = [(200., Some(1.)), (400., Some(-6.)), (100., None)].map(|(frequency_hz, db)| {
            Response {
                frequency_hz,
                channel: "left",
                gain_db: Reading::new(Some(-2.), db, "", "below_floor"),
                timing: None,
            }
        });
        for channel in &mut summary {
            channel.score(rows.iter());
        }
        assert_eq!(summary[0].band_hz, [100., 400.]);
        assert_eq!((summary[0].included, summary[0].total), (2, 4));
        assert_eq!(summary[0].rms_error_db, Some(12.5_f64.sqrt()));
        assert_eq!(summary[0].max_abs_error_db, Some(4.));
        assert_eq!(summary[0].max_abs_error_hz, Some(400.));
        assert_eq!(summary[1].rms_error_db, None);
        assert_eq!(summary[1].max_abs_error_hz, None);
    }

    #[test]
    fn phase_uses_the_short_arc_and_never_reconstructs_a_missing_slope() {
        let bin =
            |angle| ResponseBin::transfer(10, 100., Ok(Complex64::from_polar(1., angle)), Some(1.));
        let mut a = bin(PI - 0.1);
        let b = bin(-PI + 0.1);
        a.timing.group_delay_seconds = Some(0.001);
        let delta = timing(&a, &b);
        assert!((delta.phase_delta_rad.unwrap() - 0.2).abs() < 1e-12);
        assert!(delta.group_delay_delta_seconds.is_none());
        let gap = ResponseBin::transfer(10, 100., Err(Unavailable::LowCoherence), Some(0.4));
        assert!(timing(&gap, &a).phase_delta_rad.is_none());
        assert!(timing(&a, &gap).group_delay_delta_seconds.is_none());
    }
}
