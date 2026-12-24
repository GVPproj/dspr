//! One circular correlation without wraparound in the requested lag range.
//! Both energies use exactly the samples contributing to the dot product.
use super::{Options, Peak, Row, Status};
use rustfft::{Fft, FftPlanner, num_complex::Complex64};
use std::sync::Arc;

const SEED: usize = 256;
const SLICES: usize = 4;
const SLICE_LIMIT: usize = 160;

fn radius(distance: f64) -> usize {
    (distance.abs() * 0.012).ceil() as usize + 2
}

impl Options {
    pub(super) fn seed_fft_len(self) -> usize {
        (SEED + self.span()).next_power_of_two()
    }

    pub(super) fn source_fft_len(self) -> usize {
        (self.window_frames + self.span()).next_power_of_two()
    }

    pub(super) fn refinement_work(self) -> usize {
        // Bound every slice by the half-window drift plus interpolation guards.
        let width = 2 * radius(self.window_frames as f64 / 2.) + 3;
        super::MAX_PEAKS * (SLICES * SLICE_LIMIT * width + 2 * self.window_frames)
    }
}

struct Seed {
    strength: f64,
    bin: f64,
    min: usize,
    max: usize,
}

// A scaled or inverted copy accounts for essentially all the window energy.
fn is_copy(correlation: f64) -> bool {
    correlation.powi(2) >= 0.999
}

pub(super) struct Search {
    forward: Arc<dyn Fft<f64>>,
    inverse: Arc<dyn Fft<f64>>,
    source: Vec<Complex64>,
    response: Vec<Complex64>,
    scratch: Vec<Complex64>,
    energy: Vec<f64>,
}

impl Search {
    pub fn new(size: usize) -> Self {
        let mut planner = FftPlanner::new();
        let forward = planner.plan_fft_forward(size);
        let inverse = planner.plan_fft_inverse(size);
        let scratch_len = forward
            .get_inplace_scratch_len()
            .max(inverse.get_inplace_scratch_len());
        Self {
            forward,
            inverse,
            source: vec![Complex64::default(); size],
            response: vec![Complex64::default(); size],
            scratch: vec![Complex64::default(); scratch_len],
            energy: vec![0.; size + 1],
        }
    }

    // x includes real samples on both sides of y. The unpadded dot products
    // and the overlapping input energies refer to exactly the same frames.
    fn correlations(&mut self, x: &[f32], y: &[f32]) -> Option<impl Fn(usize) -> f64 + '_> {
        let max = x.len() - y.len();
        debug_assert!(x.len() <= self.source.len());
        let energy = &mut self.energy;
        for (i, &sample) in x.iter().enumerate() {
            energy[i + 1] = energy[i] + f64::from(sample).powi(2);
        }
        let yy = y.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>();
        let floor = y.len() as f64 * 1e-12;
        if yy <= floor || energy[x.len()] <= floor {
            return None;
        }
        self.source.fill(Complex64::default());
        self.response.fill(Complex64::default());
        for (target, &v) in self.source.iter_mut().zip(x) {
            target.re = f64::from(v);
        }
        for (target, &v) in self.response[max..].iter_mut().zip(y) {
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
        let dots = &self.source;
        let end = x.len();
        Some(move |lag: usize| {
            let dot = dots[lag].re / dots.len() as f64;
            let xx = energy[end - lag] - energy[max - lag];
            if xx > floor {
                (dot / (xx * yy).sqrt()).clamp(-1., 1.)
            } else {
                0.
            }
        })
    }

    /// A different delay or input can supply the same full window, even
    /// below the requested minimum. Ignore only the selected window itself.
    pub fn has_copy(&mut self, history: &[f32], selected: &[f32], skip: Option<usize>) -> bool {
        let max = history.len() - selected.len();
        self.correlations(history, selected)
            .is_some_and(|at| (0..=max).any(|lag| Some(lag) != skip && is_copy(at(lag))))
    }

    pub fn row(&mut self, frame: usize, history: &[f32], output: &[f32], o: Options) -> Row {
        let mut row = Row::missing(frame, Status::Weak);
        // Seed around the center. A full-window constant lag can smear
        // a clean 5 Hz detune at 1 kHz across ten adjacent samples.
        let offset = (output.len() - SEED) / 2;
        let x = &history[offset..offset + o.span() + SEED];
        let y = &output[offset..offset + SEED];
        let Some(at) = self.correlations(x, y) else {
            return Row::missing(frame, Status::Silent);
        };
        let strength = |lag| at(lag).abs();
        let zero = o.lead();
        let prompt = score(history, output, zero as f64, 0., o);
        if prompt.correlation.abs() >= 0.25 {
            row.prompt = Some(prompt);
        }
        let mut peaks = Vec::new();
        // Keep the correlation and interpolation coordinates nonnegative.
        // A slice fit cannot drift through the prompt into the other lobe.
        let positive = zero + o.min_lag_frames.max(1) as usize;
        for bin in (0..zero).chain(positive..=o.span()) {
            let (lo, hi) = if bin < zero {
                (0, zero - 1)
            } else {
                (positive, o.span())
            };
            let c = strength(bin);
            // The prompt is not a competing seed. On a signed search its
            // strength must not hide the adjacent bins on either side.
            if c < 0.20
                || ((bin > lo || zero == 0) && c <= strength(bin - 1))
                || (bin < hi && c < strength(bin + 1))
            {
                continue;
            }
            let mut seed = bin as f64;
            // A perfect integer match needs no interpolation. Unequal
            // neighbors could otherwise push it past the lookahead limit.
            if bin > lo && bin < hi && (zero == 0 || c < 1. - 1e-12) {
                let (left, right) = (strength(bin - 1), strength(bin + 1));
                seed += 0.5 * (right - left) / ((c - left) + (c - right));
            }
            peaks.push(Seed {
                strength: c,
                bin: seed,
                min: lo,
                max: hi,
            });
        }
        peaks.sort_unstable_by(|a, b| b.strength.total_cmp(&a.strength));
        // Refine the same seeds regardless of requested report detail.
        let mut peaks = peaks
            .into_iter()
            .take(super::MAX_PEAKS)
            .map(|seed| refine(history, output, seed, o))
            .collect::<Vec<_>>();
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
                if zero > 0 && row.prompt.as_ref().is_some_and(|p| is_copy(p.correlation)) {
                    // A prompt alone also matches sidelobes of the input's
                    // autocorrelation, even if the gate excludes their mirror.
                    row.reject(Status::PromptOnly);
                } else if zero > 0
                    && row.prompt.is_some()
                    && peaks
                        .iter()
                        .any(|p| p.lag_frames.abs() < 2. && p.correlation.abs() >= 0.30)
                {
                    // A prompt collision must not become a mixed reset window
                    // just because there is also a more distant competitor.
                    row.status = Status::Crossing;
                } else if row.coexisting || row.margin.is_some_and(|m| m < 0.15) {
                    row.status = Status::Ambiguous;
                } else if zero > 0 && peaks.get(1).is_some_and(|p| p.correlation.abs() >= 0.32) {
                    row.status = Status::Crossing;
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

fn sample(history: &[f32], window: usize, i: usize, lag: f64, slope: f64) -> f64 {
    let delay = lag + slope * (i as f64 - (window / 2) as f64);
    let index = history.len() - window + i - delay as usize;
    let a = f64::from(history[index]);
    a + delay.fract() * (f64::from(history[index.saturating_sub(1)]) - a)
}

/// Evaluate an affine lag model using linear interpolation of the measured
/// input, not a resampled output. Both endpoints must be inside the search.
fn score(x: &[f32], y: &[f32], bin: f64, slope: f64, o: Options) -> Peak {
    let mut xx = 0.;
    let mut yy = 0.;
    let mut xy = 0.;
    for (i, &v) in y.iter().enumerate() {
        let sample = sample(x, y.len(), i, bin, slope);
        let v = f64::from(v);
        xy += sample * v;
        xx += sample * sample;
        yy += v * v;
    }
    let enough = xx > 1e-12 * y.len() as f64 && yy > 1e-12 * y.len() as f64;
    Peak {
        lag_frames: o.lag_frames(bin),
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

fn refine(x: &[f32], y: &[f32], seed: Seed, o: Options) -> Peak {
    let Seed { bin, min, max, .. } = seed;
    let mut best = score(x, y, bin, 0., o);
    if best.correlation.abs() > 0.995 {
        return best;
    }
    let w = y.len();
    let len = (w / SLICES).min(SLICE_LIMIT);
    let mut count = 0.;
    let (mut t, mut tt, mut d, mut td) = (0., 0., 0., 0.);
    // Short, disjoint slices localize the peak at different times. Avoid
    // fitting across a polarity change, and never accept extrapolated lags.
    for part in 0..SLICES {
        let a = (2 * part + 1) * w / (2 * SLICES) - len / 2;
        let time = (a + len / 2) as f64 - (w / 2) as f64;
        let radius = radius(time);
        let mid = bin.round() as usize;
        let lo = mid.saturating_sub(radius).max(min);
        let hi = (mid + radius).min(max);
        let at = |lag: usize| {
            let offset = x.len() - w + a - lag;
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
        if lag - drift >= min as f64 && lag + drift <= max as f64 {
            let fit = score(x, y, lag, slope, o);
            if fit.correlation.abs() > best.correlation.abs() {
                best = fit;
            }
        }
    }
    best
}
