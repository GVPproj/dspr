//! Descriptive fits on consecutive resolved windows. A reset requires motion
//! on BOTH sides, compatible signed gains and a jump beyond the fitted drift.
//! A single mixed window can bound a jump only if peaks near both fitted
//! lags are observed. This does not assign path identity across the splice.
use super::{Row, Status};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Ramp {
    pub first_frame: usize,
    pub last_frame: usize,
    pub first_lag_frames: f64,
    pub last_lag_frames: f64,
    pub observations: usize,
    pub slope: f64,
    pub ratio: f64,
    pub rms_error_frames: f64,
}

#[derive(Debug, Serialize)]
pub struct Reset {
    pub frame: usize,
    pub bounds: [usize; 2],
    pub jump_frames: f64,
    pub interval_frames: Option<usize>,
}

pub(super) fn segments(rows: &[Row], hop: usize) -> (Vec<Ramp>, Vec<Reset>) {
    let mut ramps = Vec::<Ramp>::new();
    let mut resets = Vec::<Reset>::new();
    let mut i = 0;
    let polarity = |r: &Row| r.candidates[0].gain.is_sign_positive();
    while i < rows.len() {
        if rows[i].lag_frames.is_none() {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        while i < rows.len()
            && let Some(lag) = rows[i].lag_frames
        {
            // Even when the hop skips zero, the two peaks on either
            // side of the prompt do not establish a common identity.
            let prior = rows[i - 1].lag_frames.unwrap();
            if lag * prior < 0.
                || polarity(&rows[i]) != polarity(&rows[i - 1])
                || (lag - prior).abs() > 2. + 0.012 * hop as f64
            {
                break;
            }
            i += 1;
        }
        let previous = ramps.len();
        split(&rows[start..i], &mut ramps);
        if previous > 0
            && let Some(right) = ramps.get(previous)
        {
            let left = &ramps[previous - 1];
            if let Some(mut event) = reset(left, right, rows, start, hop) {
                event.interval_frames = resets
                    .last()
                    .filter(|r| r.bounds[1] == left.first_frame)
                    .map(|r| event.frame - r.frame);
                resets.push(event);
            }
        }
    }
    (ramps, resets)
}

// If a supported run bends, split it at the largest departure from its
// endpoint chord. Each child needs four centers and at least 1/8 of the
// parent, bounding recursion even for adversarial traces. A turn alone is
// never a reset.
fn split(rows: &[Row], ramps: &mut Vec<Ramp>) {
    if rows.len() < 4 {
        return;
    }
    let ramp = fit(rows);
    if ramp.rms_error_frames <= 1. {
        ramps.push(ramp);
        return;
    }
    let guard = rows.len().div_ceil(8).max(4);
    let first = rows[0].lag_frames.unwrap();
    let slope = (rows.last().unwrap().lag_frames.unwrap() - first)
        / (ramp.last_frame - ramp.first_frame) as f64;
    let distance = |i: usize| {
        (rows[i].lag_frames.unwrap() - first - slope * (rows[i].frame - ramp.first_frame) as f64)
            .abs()
    };
    if let Some(at) =
        (guard..=rows.len() - guard).max_by(|&i, &j| distance(i).total_cmp(&distance(j)))
    {
        split(&rows[..at], ramps);
        split(&rows[at..], ramps);
    }
}

fn reset(a: &Ramp, b: &Ramp, rows: &[Row], start: usize, hop: usize) -> Option<Reset> {
    let distance = b.first_frame - a.last_frame;
    if b.first_frame != rows[start].frame
        || distance > 2 * hop
        || a.slope * b.slope <= 0.
        || a.slope.abs().min(b.slope.abs()) <= 0.0002
        || (a.slope - b.slope).abs() >= 0.001
    {
        return None;
    }
    let sign = rows[start].candidates[0].gain.is_sign_positive();
    let left = &rows[start - distance / hop];
    if left.lag_frames? * rows[start].lag_frames? < 0.
        || left.candidates[0].gain.is_sign_positive() != sign
    {
        return None;
    }
    if distance > hop {
        let middle = &rows[start - 1];
        let projected = [
            a.last_lag_frames + a.slope * hop as f64,
            b.first_lag_frames - b.slope * hop as f64,
        ];
        if !matches!(middle.status, Status::Weak | Status::Ambiguous)
            || !projected.iter().all(|delay| {
                middle.candidates.iter().any(|p| {
                    p.gain.is_sign_positive() == sign
                        && p.correlation.abs() >= 0.15
                        && (p.lag_frames - delay).abs() <= 2.
                })
            })
        {
            return None;
        }
    }
    let jump_frames =
        b.first_lag_frames - a.last_lag_frames - (a.slope + b.slope) * distance as f64 / 2.;
    (jump_frames.abs() > 4. + 0.012 * hop as f64).then_some(Reset {
        frame: a.last_frame + distance / 2,
        bounds: [a.last_frame, b.first_frame],
        jump_frames,
        interval_frames: None,
    })
}

fn fit(rows: &[Row]) -> Ramp {
    let observations = rows.len();
    let first_frame = rows[0].frame;
    let last_frame = rows[observations - 1].frame;
    let center = (last_frame + first_frame) as f64 / 2.;
    let mean = rows.iter().map(|r| r.lag_frames.unwrap()).sum::<f64>() / observations as f64;
    let time = |r: &Row| r.frame as f64 - center;
    let slope = rows
        .iter()
        .map(|r| time(r) * (r.lag_frames.unwrap() - mean))
        .sum::<f64>()
        / rows.iter().map(|r| time(r).powi(2)).sum::<f64>();
    let estimate = |r: &Row| mean + slope * time(r);
    let residual = rows
        .iter()
        .map(|r| (r.lag_frames.unwrap() - estimate(r)).powi(2))
        .sum::<f64>();
    Ramp {
        first_frame,
        last_frame,
        first_lag_frames: estimate(&rows[0]),
        last_lag_frames: estimate(rows.last().unwrap()),
        observations,
        slope,
        ratio: 1. - slope,
        rms_error_frames: (residual / observations as f64).sqrt(),
    }
}
