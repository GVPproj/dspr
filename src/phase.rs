//! Phase of output relative to input, after host latency compensation. Only
//! connect adjacent supported bins. A sampled phase cannot resolve an unknown
//! extra whole turn per bin; the step guard rejects visible ambiguity only.

use crate::spectrum::ResponseBin;
use rustfft::num_complex::Complex64;
use serde::Serialize;
use std::f64::consts::{FRAC_PI_2, TAU};

const MIN_GAIN_DB: f64 = -80.;

#[derive(Serialize)]
pub struct Method {
    pub convention: &'static str,
    pub derivative: &'static str,
    pub smoothing: &'static str,
    pub edge_policy: &'static str,
    pub min_gain_db: f64,
    pub max_step_rad_exclusive: f64,
    pub bin_spacing_hz: f64,
    pub latency_removed_frames: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unavailable {
    NoTransfer,
    BelowGainFloor,
    AmbiguousStep,
    DerivativeEdge,
    UncertainDelay,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct Timing {
    pub phase_rad: Option<f64>,
    pub group_delay_seconds: Option<f64>,
    pub timing_unavailable: Option<Unavailable>,
}

impl Timing {
    pub(crate) fn wrapped(h: Option<Complex64>, gain_db: Option<f64>) -> Self {
        let valid = gain_db.is_some_and(|db| db >= MIN_GAIN_DB);
        Self {
            phase_rad: h.filter(|_| valid).map(|v| v.arg()),
            group_delay_seconds: None,
            timing_unavailable: Some(if h.is_none() {
                Unavailable::NoTransfer
            } else if !valid {
                Unavailable::BelowGainFloor
            } else {
                Unavailable::DerivativeEdge
            }),
        }
    }
}

pub(crate) fn principal(delta: f64) -> f64 {
    delta - TAU * (delta / TAU).round()
}

impl Method {
    pub(crate) fn new(bin_spacing_hz: f64, latency_removed_frames: usize) -> Self {
        Self {
            convention: "arg(Y/X), negative exponent FFT, unwrapped radians",
            derivative: "-dphi/domega, centered +/-1 bin, omega in rad/s",
            smoothing: "none",
            edge_policy: "no derivative at region ends",
            min_gain_db: MIN_GAIN_DB,
            max_step_rad_exclusive: FRAC_PI_2,
            bin_spacing_hz,
            latency_removed_frames,
        }
    }

    /// Every requested bin is present, including unavailable ones. Test both
    /// sides of each step *before* masking, even in a whole run of steep slopes.
    pub(crate) fn apply(&self, bins: &mut [ResponseBin]) {
        let mut previous = None;
        for i in 0..bins.len() {
            let current = bins[i].timing.phase_rad;
            if let (Some(a), Some(b)) = (previous, current)
                && principal(b - a).abs() >= self.max_step_rad_exclusive
            {
                for bin in &mut bins[i - 1..=i] {
                    bin.timing.phase_rad = None;
                    bin.timing.timing_unavailable = Some(Unavailable::AmbiguousStep);
                }
            }
            previous = current;
        }
        for region in bins.split_mut(|b| b.timing.phase_rad.is_none()) {
            let mut last = None;
            for bin in &mut *region {
                let phase = bin.timing.phase_rad.as_mut().unwrap();
                if let Some(previous) = last {
                    *phase = previous + principal(*phase - previous);
                }
                last = Some(*phase);
            }
            for i in 1..region.len().saturating_sub(1) {
                let delta = region[i + 1].timing.phase_rad.unwrap()
                    - region[i - 1].timing.phase_rad.unwrap();
                region[i].timing.group_delay_seconds =
                    Some(-delta / (2. * TAU * self.bin_spacing_hz));
                region[i].timing.timing_unavailable = None;
            }
        }
    }
}

pub(crate) fn print(bins: &[ResponseBin]) {
    let count = bins
        .iter()
        .filter(|b| b.timing.group_delay_seconds.is_some())
        .count();
    print!("    Group delay: {count}/{} bins", bins.len());
    let reading = bins
        .iter()
        .filter(|b| {
            b.timing.phase_rad.is_some() && (count == 0 || b.timing.group_delay_seconds.is_some())
        })
        .min_by(|a, b| {
            (a.frequency_hz - 1000.)
                .abs()
                .total_cmp(&(b.frequency_hz - 1000.).abs())
        });
    if let Some(b) = reading {
        print!(
            "; {:.4} Hz: phase {:+.6} rad",
            b.frequency_hz,
            b.timing.phase_rad.unwrap()
        );
        if let Some(delay) = b.timing.group_delay_seconds {
            print!(", delay {:+.6} ms", delay * 1000.);
        }
    }
    println!();
}
