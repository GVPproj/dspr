use super::Point;
use serde::{Deserialize, Serialize};

/// Signed output offset from the input carrier; independent of any cycle fit.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Shift {
    pub hz: f64,
    pub cents: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PitchUnavailable {
    NonFiniteOutput,
    NoDeviation,
    LowCoverage,
    ShortRun,
    ExcessVariation,
}

impl std::fmt::Display for PitchUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NonFiniteOutput => "non-finite audio",
            Self::NoDeviation => "no supported deviations",
            Self::LowCoverage => "under 95% coverage",
            Self::ShortRun => "no 100 ms run",
            Self::ExcessVariation => "span above 0.1 Hz",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Pitch {
    #[serde(skip)]
    pub(crate) omit_from_json: bool,
    pub carrier_hz: f64,
    pub valid_points: usize,
    /// All complete windows, including undefined endpoints of each derivative run.
    pub total_points: usize,
    pub valid_fraction: Option<f64>,
    pub longest_run_points: usize,
    pub median_hz: Option<f64>,
    pub median_cents: Option<f64>,
    pub mad_hz: Option<f64>,
    pub range_hz: Option<f64>,
    /// Requires ≥95% coverage, ≥100 ms uninterrupted and ≤0.1 Hz total span.
    pub stable: Option<Shift>,
    pub unavailable: Option<PitchUnavailable>,
}

// Cents is monotone in Hz. Transform both middle samples *before* averaging.
fn median(sorted: &[f64], transform: impl Fn(f64) -> f64) -> Option<f64> {
    let n = sorted.len();
    let hi = transform(*sorted.get(n / 2)?);
    Some((transform(sorted[(n - 1) / 2]) + hi) / 2.)
}

impl Pitch {
    pub(super) fn implicit(&self) -> bool {
        self.omit_from_json
    }

    pub(super) fn estimate(points: &[Point], carrier_hz: f64, point_rate: f64) -> Self {
        let mut values = Vec::new();
        let mut longest_run_points = 0;
        let mut run = 0;
        for point in points {
            if let Some(hz) = point.deviation_hz {
                values.push(hz);
                run += 1;
                longest_run_points = longest_run_points.max(run);
            } else {
                run = 0;
            }
        }
        values.sort_unstable_by(f64::total_cmp);
        let range_hz = values.first().zip(values.last()).map(|(lo, hi)| hi - lo);
        let median_hz = median(&values, |hz| hz);
        let median_cents = median(&values, |hz| {
            1200. * ((carrier_hz + hz) / carrier_hz).log2()
        });
        let mad_hz = median_hz.and_then(|center| {
            values.iter_mut().for_each(|v| *v = (*v - center).abs());
            values.sort_unstable_by(f64::total_cmp);
            median(&values, |hz| hz)
        });
        let total_points = points.len();
        let valid_points = values.len();
        let valid_fraction = (total_points > 0).then(|| valid_points as f64 / total_points as f64);
        let unavailable = match valid_fraction {
            None => Some(PitchUnavailable::NonFiniteOutput),
            Some(0.) => Some(PitchUnavailable::NoDeviation),
            Some(f) if f < 0.95 => Some(PitchUnavailable::LowCoverage),
            Some(_) if (longest_run_points - 1) as f64 / point_rate < 0.1 => {
                Some(PitchUnavailable::ShortRun)
            }
            Some(_) if range_hz > Some(0.1) => Some(PitchUnavailable::ExcessVariation),
            Some(_) => None,
        };
        Self {
            omit_from_json: false,
            carrier_hz,
            valid_points,
            total_points,
            valid_fraction,
            longest_run_points,
            median_hz,
            median_cents,
            mad_hz,
            range_hz,
            stable: median_hz
                .zip(median_cents)
                .filter(|_| unavailable.is_none())
                .map(|(hz, cents)| Shift { hz, cents }),
            unavailable,
        }
    }
}
