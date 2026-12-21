//! Fit the recurrence of a trajectory, not a spectral peak of the audio.
//! We support one clear rising midpoint crossing per cycle. A candidate
//! period must also explain the shape, including partial cycles at the ends.

use crate::phase::principal;
use rustfft::num_complex::Complex64;
use serde::Serialize;
use std::f64::consts::TAU;

const BINS: usize = 32;
const MAX_RATE_HZ: f64 = 20.0;

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    Percent,
    Hz,
    Rad,
}

impl std::fmt::Display for Unit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Percent => "%",
            Self::Hz => "Hz",
            Self::Rad => "rad",
        })
    }
}

impl Unit {
    fn minimum_span(self, lo: f64, hi: f64) -> f64 {
        match self {
            Self::Percent => (0.001 * (hi + lo)).max(2e-5),
            Self::Hz => 0.02,
            Self::Rad => 0.002,
        }
    }

    fn depth(self, mean_low: f64, mean_high: f64) -> f64 {
        match self {
            Self::Percent => (mean_high - mean_low) / (mean_high + mean_low) * 100.0,
            Self::Hz | Self::Rad => (mean_high - mean_low) * 0.5,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Cycle {
    pub rate_hz: f64,
    pub cycles_observed: f64,
    pub periodicity: f64,
    /// Mean of complete cycles at phases k/32 from the first observation.
    /// Sample values are in the original trajectory units, not normalized.
    pub shape: Vec<f64>,
    pub depth: f64,
    pub depth_unit: Unit,
}

fn extrema(values: &[f64]) -> (f64, f64) {
    values
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &v| {
            (lo.min(v), hi.max(v))
        })
}

/// Interpolate rising crossings, rearming only after a real excursion below
/// the midpoint. Fit crossing time against cycle number to use the full span.
fn period(
    values: &[f64],
    lo: f64,
    hi: f64,
    minimum: f64,
    time: impl Fn(usize) -> f64,
) -> Option<f64> {
    let mid = (lo + hi) * 0.5;
    let mut crossings = Vec::new();
    let mut armed = values[0] < mid;
    for (i, pair) in values.windows(2).enumerate() {
        let (a, b) = (pair[0], pair[1]);
        if a < mid - 0.1 * (hi - lo) {
            armed = true;
        }
        if armed && a < mid && b >= mid {
            crossings.push(time(i) + (mid - a) / (b - a) * (time(i + 1) - time(i)));
            armed = false;
        }
    }
    if crossings.len() < 3 {
        return None;
    }
    let center = (crossings.len() - 1) as f64 / 2.0;
    let mut xy = 0.0;
    let mut xx = 0.0;
    for (i, &t) in crossings.iter().enumerate() {
        let x = i as f64 - center;
        xy += x * t;
        xx += x * x;
    }
    // Near 25 points per sine cycle, linear zero-crossing interpolation
    // can err by ~0.0011 point per crossing. Bound the *total* drift from
    // the shortest supported period, not the rate error on every cycle.
    // Keep this same conservative bound with sparser pulse observations:
    // prefer declining a marginal 12-hop cycle to admitting a faster one.
    let fitted = xy / xx;
    if (minimum - fitted) * (crossings.len() - 1) as f64 > 0.003 {
        return None;
    }
    let period = fitted.max(minimum);
    crossings
        .windows(2)
        .all(|p| (p[1] - p[0] - period).abs() <= 0.05 * period)
        .then_some(period)
}

fn interpolate(values: &[f64], t: f64) -> f64 {
    let i = t as usize;
    let x = values[i % values.len()];
    x + t.fract() * (values[(i + 1) % values.len()] - x)
}

/// Mean extrema of complete cycles, in the original trajectory units.
pub(crate) struct Recurrence {
    pub low: f64,
    pub high: f64,
    pub rate_hz: f64,
    pub cycles_observed: f64,
    pub periodicity: f64,
    shape: Vec<f64>,
}

impl Recurrence {
    /// Times in nominal hops since the first point. Pulse times may
    /// depart from a uniform grid by a fraction of one hop.
    pub(crate) fn fit(
        values: &[f64],
        point_rate: f64,
        min_span: f64,
        time: impl Fn(usize) -> f64,
    ) -> Option<Self> {
        if values.len() < 37 {
            return None;
        }
        let (lo, hi) = extrema(values);
        if hi - lo < min_span {
            return None;
        }
        let period = period(values, lo, hi, (point_rate / MAX_RATE_HZ).max(12.), &time)?;
        let rate_hz = (point_rate / period).min(MAX_RATE_HZ);
        let cycles_observed = time(values.len() - 1) / period;
        if cycles_observed < 3.0 {
            return None;
        }
        let count = cycles_observed.floor() as usize;
        let mut shape = vec![0.0; BINS];
        let (mut lows, mut highs) = (0.0, 0.0);
        let at_or_after = |t: f64| {
            let mut j = (t as usize).saturating_sub(1);
            while j < values.len() && time(j) < t {
                j += 1;
            }
            j
        };
        for k in 0..count {
            let start = k as f64 * period;
            let end = (k + 1) as f64 * period;
            let (min, max) = extrema(&values[at_or_after(start)..at_or_after(end)]);
            lows += min;
            highs += max;
            for (i, sample) in shape.iter_mut().enumerate() {
                let t = start + i as f64 * period / BINS as f64;
                let j = at_or_after(t).max(1);
                let fraction = (t - time(j - 1)) / (time(j) - time(j - 1));
                *sample += (values[j - 1] + fraction * (values[j] - values[j - 1])) / count as f64;
            }
        }
        let mean = values.iter().sum::<f64>() / values.len() as f64;
        let mut variance = 0.0;
        let mut residual = 0.0;
        for (i, &value) in values.iter().enumerate() {
            let predicted = interpolate(&shape, (time(i) / period).fract() * BINS as f64);
            variance += (value - mean).powi(2);
            residual += (value - predicted).powi(2);
        }
        let periodicity = 1.0 - residual / variance;
        if periodicity < 0.95 {
            return None;
        }
        Some(Self {
            low: lows / count as f64,
            high: highs / count as f64,
            rate_hz,
            cycles_observed,
            periodicity,
            shape,
        })
    }
}

impl Cycle {
    pub(super) fn estimate(values: &[f64], point_rate: f64, depth_unit: Unit) -> Option<Self> {
        let (lo, hi) = extrema(values);
        let fit = Recurrence::fit(values, point_rate, depth_unit.minimum_span(lo, hi), |i| {
            i as f64
        })?;
        Some(Self {
            rate_hz: fit.rate_hz,
            cycles_observed: fit.cycles_observed,
            periodicity: fit.periodicity,
            shape: fit.shape,
            depth: depth_unit.depth(fit.low, fit.high),
            depth_unit,
        })
    }

    fn fundamental(&self) -> Option<f64> {
        let z: Complex64 = self
            .shape
            .iter()
            .enumerate()
            .map(|(i, v)| Complex64::from_polar(*v, -TAU * i as f64 / BINS as f64))
            .sum();
        let (lo, hi) = extrema(&self.shape);
        (z.norm() > 0.1 * BINS as f64 * (hi - lo)).then(|| z.arg())
    }
}

pub(super) fn offset(left: &Option<Cycle>, right: &Option<Cycle>) -> Option<f64> {
    let (l, r) = (left.as_ref()?, right.as_ref()?);
    // Equal length and hop: a small relative rate mismatch can still give
    // substantial phase drift over a long capture.
    if (l.cycles_observed - r.cycles_observed).abs() > 0.02 {
        return None;
    }
    Some(principal(r.fundamental()? - l.fundamental()?))
}
