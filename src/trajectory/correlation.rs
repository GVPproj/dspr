//! One circular correlation without wraparound in the requested lag range.
//! Both energies use exactly the samples contributing to the dot product.
use super::{Options, Peak, Row, Status};
use rustfft::{Fft, FftPlanner, num_complex::Complex64};
use std::sync::Arc;

pub(super) struct Search {
    options: Options,
    forward: Arc<dyn Fft<f64>>,
    inverse: Arc<dyn Fft<f64>>,
    source: Vec<Complex64>,
    response: Vec<Complex64>,
    scratch: Vec<Complex64>,
}

impl Search {
    pub fn new(options: Options) -> Self {
        let size = (256 + options.max_lag_frames).next_power_of_two();
        let mut planner = FftPlanner::new();
        let forward = planner.plan_fft_forward(size);
        let inverse = planner.plan_fft_inverse(size);
        let scratch_len = forward
            .get_inplace_scratch_len()
            .max(inverse.get_inplace_scratch_len());
        Self {
            options,
            forward,
            inverse,
            source: vec![Complex64::default(); size],
            response: vec![Complex64::default(); size],
            scratch: vec![Complex64::default(); scratch_len],
        }
    }

    pub fn row(&mut self, frame: usize, x: &[f32], y: &[f32]) -> Row {
        let o = self.options;
        let mut row = Row::missing(frame, Status::Weak);
        // Seed the search around the center. A full-window constant lag can
        // smear a clean 5 Hz detune at 1 kHz across ten adjacent samples.
        let offset = (y.len() - 256) / 2;
        let (history, output) = (x, y);
        let x = &x[offset..offset + o.max_lag_frames + 256];
        let y = &y[offset..offset + 256];
        let mut energy = Vec::with_capacity(x.len() + 1);
        energy.push(0.);
        for &sample in x {
            energy.push(energy.last().unwrap() + f64::from(sample).powi(2));
        }
        let yy = y.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>();
        let floor = y.len() as f64 * 1e-12;
        if yy <= floor || energy[x.len()] <= floor {
            return Row::missing(frame, Status::Silent);
        }
        self.source.fill(Complex64::default());
        self.response.fill(Complex64::default());
        for (target, &v) in self.source.iter_mut().zip(x) {
            target.re = f64::from(v);
        }
        for (target, &v) in self.response[o.max_lag_frames..].iter_mut().zip(y) {
            target.re = f64::from(v);
        }
        self.forward
            .process_with_scratch(&mut self.source, &mut self.scratch);
        self.forward
            .process_with_scratch(&mut self.response, &mut self.scratch);
        for (a, b) in self.source.iter_mut().zip(&self.response) {
            *a = a.conj() * b;
        }
        self.inverse
            .process_with_scratch(&mut self.source, &mut self.scratch);
        let at = |lag: usize| {
            let dot = self.source[lag].re / self.source.len() as f64;
            let xx = energy[x.len() - lag] - energy[o.max_lag_frames - lag];
            let (correlation, gain) = if xx > floor {
                ((dot / (xx * yy).sqrt()).clamp(-1., 1.), dot / xx)
            } else {
                (0., 0.)
            };
            Peak {
                lag_frames: lag as f64,
                correlation,
                gain,
                support_frames: y.len(),
                local_slope: 0.,
            }
        };
        let strength = |lag| at(lag).correlation.abs();
        let prompt = score(history, output, 0., 0.);
        if prompt.correlation.abs() >= 0.25 {
            row.prompt = Some(prompt);
        }
        let mut peaks = Vec::new();
        for lag in o.min_lag_frames.max(1)..=o.max_lag_frames {
            let c = strength(lag);
            if c < 0.20
                || c <= strength(lag - 1)
                || (lag < o.max_lag_frames && c < strength(lag + 1))
            {
                continue;
            }
            let mut peak = at(lag);
            if lag > o.min_lag_frames.max(1) && lag < o.max_lag_frames {
                let (left, right) = (strength(lag - 1), strength(lag + 1));
                peak.lag_frames += 0.5 * (right - left) / ((c - left) + (c - right));
            }
            peaks.push(peak);
        }
        peaks.sort_unstable_by(|a, b| b.correlation.abs().total_cmp(&a.correlation.abs()));
        // Always test at least two distinct alternatives, even if only one
        // is requested in the report. Refine and score on the *whole* window.
        peaks.truncate(super::MAX_PEAKS);
        for peak in &mut peaks {
            *peak = refine(history, output, peak.lag_frames, o);
        }
        peaks.sort_unstable_by(|a, b| b.correlation.abs().total_cmp(&a.correlation.abs()));
        let mut distinct = Vec::<Peak>::new();
        for p in peaks {
            if !distinct
                .iter()
                .any(|v| (v.lag_frames - p.lag_frames).abs() < 1.)
            {
                distinct.push(p);
            }
        }
        let peaks = distinct;
        if let Some(first) = peaks.first() {
            let best = first.correlation.abs();
            row.margin = peaks.get(1).map(|next| best - next.correlation.abs());
            if best >= 0.30 {
                row.coexisting = peaks.iter().skip(1).any(|p| {
                    p.correlation.abs() >= 0.32 && (p.lag_frames - first.lag_frames).abs() >= 3.
                });
                if row.coexisting || row.margin.is_some_and(|m| m < 0.15) {
                    row.status = Status::Ambiguous;
                } else {
                    row.status = Status::Supported;
                    row.lag_frames = Some(first.lag_frames);
                }
            }
        }
        if row.status == Status::Weak && row.prompt.is_some() {
            row.status = Status::PromptOnly;
        }
        row.candidates = peaks;
        row
    }
}

pub(super) fn sample(history: &[f32], window: usize, i: usize, lag: f64, slope: f64) -> f64 {
    let delay = lag + slope * (i as f64 - (window / 2) as f64);
    let index = history.len() - window + i - delay as usize;
    let a = f64::from(history[index]);
    a + delay.fract() * (f64::from(history[index.saturating_sub(1)]) - a)
}

/// Evaluate an affine lag model using linear interpolation of the measured
/// input, not a resampled output. Both endpoints must be inside the search.
fn score(x: &[f32], y: &[f32], lag: f64, slope: f64) -> Peak {
    let mut xx = 0.;
    let mut yy = 0.;
    let mut xy = 0.;
    for (i, &v) in y.iter().enumerate() {
        let sample = sample(x, y.len(), i, lag, slope);
        let v = f64::from(v);
        xy += sample * v;
        xx += sample * sample;
        yy += v * v;
    }
    let enough = xx > 1e-12 * y.len() as f64 && yy > 1e-12 * y.len() as f64;
    Peak {
        lag_frames: lag,
        local_slope: slope,
        correlation: if enough {
            (xy / (xx * yy).sqrt()).clamp(-1., 1.)
        } else {
            0.
        },
        gain: if enough { xy / xx } else { 0. },
        support_frames: y.len(),
    }
}

fn refine(x: &[f32], y: &[f32], seed: f64, o: Options) -> Peak {
    let mut best = score(x, y, seed, 0.);
    if best.correlation.abs() > 0.995 {
        return best;
    }
    let w = y.len();
    let len = (w / 4).min(160);
    let mut count = 0.;
    let (mut t, mut tt, mut d, mut td) = (0., 0., 0., 0.);
    // Short, disjoint slices localize the peak at different times. Avoid
    // fitting across a polarity change, and never accept extrapolated lags.
    for part in 0..4 {
        let a = (2 * part + 1) * w / 8 - len / 2;
        let time = (a + len / 2) as f64 - (w / 2) as f64;
        let radius = (time.abs() * 0.012).ceil() as usize + 2;
        let mid = seed.round() as usize;
        let lo = mid.saturating_sub(radius).max(o.min_lag_frames.max(1));
        let hi = (mid + radius).min(o.max_lag_frames);
        let at = |lag: usize| {
            let offset = o.max_lag_frames + a - lag;
            let mut xy = 0.;
            let mut xx = 0.;
            for (&u, &v) in x[offset..offset + len].iter().zip(&y[a..a + len]) {
                xy += f64::from(u) * f64::from(v);
                xx += f64::from(u).powi(2);
            }
            xy / xx.max(1e-15).sqrt()
        };
        let mut lag = lo;
        let mut strength = at(lo);
        for l in lo + 1..=hi {
            let v = at(l);
            if v.abs() > strength.abs() {
                lag = l;
                strength = v;
            }
        }
        let yy = y[a..a + len]
            .iter()
            .map(|s| f64::from(*s).powi(2))
            .sum::<f64>();
        if strength.abs() < 0.32 * yy.sqrt() || strength * best.correlation <= 0. {
            continue;
        }
        let mut delay = lag as f64;
        if lag > lo && lag < hi {
            let (l, r) = (at(lag - 1), at(lag + 1));
            // Signed interpolation of the central lobe.
            let curvature = 2. * strength - l - r;
            if curvature.abs() > 1e-12 {
                delay += 0.5 * (r - l) / curvature;
            }
        }
        count += 1.;
        t += time;
        tt += time * time;
        d += delay;
        td += time * delay;
    }
    if count >= 3. {
        let slope = (count * td - t * d) / (count * tt - t * t);
        let lag = (d - t * slope) / count;
        let drift = slope.abs() * w as f64 / 2.;
        if lag - drift >= o.min_lag_frames.max(1) as f64 && lag + drift <= o.max_lag_frames as f64 {
            let fit = score(x, y, lag, slope);
            if fit.correlation.abs() > best.correlation.abs() {
                best = fit;
            }
        }
    }
    best
}
