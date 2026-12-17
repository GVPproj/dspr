//! Matched, zero-padded swept-sine inversion. Keep the complex ratio on
//! the same grid as the reconstruction; do not shift to the largest peak.

use crate::host::Diagnostic;
use crate::signal::amplitude;
use crate::spectrum::{self, ResponseBin};
use clap::{Args, ValueEnum};
use rustfft::{Fft, FftPlanner, num_complex::Complex64};
use serde::Serialize;
use std::f64::consts::{PI, TAU};
use std::ops::Range;

#[derive(Clone, Copy, Debug, Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Law {
    Linear,
    Log,
}

#[derive(Clone, Copy, Debug, Args, Serialize)]
pub struct Sweep {
    /// Instantaneous frequency law, from first through last sweep sample.
    #[arg(long, value_enum, default_value_t = Law::Log)]
    pub law: Law,
    /// Starting frequency in Hz, above DC.
    #[arg(long, default_value_t = 20.)]
    pub from_hz: f64,
    /// Ending frequency in Hz, above the start and below Nyquist.
    #[arg(long, default_value_t = 20000.)]
    pub to_hz: f64,
    /// Sine peak before fading, −100 to 0 dBFS.
    #[arg(long, allow_hyphen_values = true, default_value_t = -18.)]
    pub level_dbfs_peak: f64,
    /// Raised-cosine fade at each end, 1 frame to ¼ of the sweep.
    #[arg(long, default_value_t = 240)]
    pub fade_frames: usize,
    /// Reserve this many measurement frames for silence after the sweep (≥32).
    #[arg(long, default_value_t = 2400)]
    pub tail_frames: usize,
    /// Inverse power regularizer relative to peak input bin power, −140 to −60 dB.
    #[arg(long, allow_hyphen_values = true, default_value_t = -120.)]
    pub regularization_db: f64,
}

const INPUT_FLOOR_DB: f64 = -40.;
const TAIL_FLOOR_DB: f64 = -80.;
const GUARD: usize = 32;

impl Sweep {
    // Integral of the instantaneous frequency in Hz over normalized time [0,u].
    // The first and last samples are separated by (sweep_frames - 1) / Fs.
    fn integral(self, u: f64) -> f64 {
        match self.law {
            Law::Linear => u * (self.from_hz + 0.5 * u * (self.to_hz - self.from_hz)),
            Law::Log => {
                let k = (self.to_hz / self.from_hz).ln();
                self.from_hz * (k * u).exp_m1() / k
            }
        }
    }

    pub(crate) fn validate(self, frames: usize, rate: u32) -> Result<(), Diagnostic> {
        let rate = f64::from(rate);
        if !(0. < self.from_hz
            && self.from_hz < self.to_hz
            && self.to_hz < rate / 2.
            && (self.to_hz / self.from_hz).is_finite())
        {
            return Err(Diagnostic::invalid(
                "invalid_band",
                "sweep requires 0 < from-hz < to-hz < Nyquist with a finite ratio",
            ));
        }
        if !(-100.0..=0.).contains(&self.level_dbfs_peak) {
            return Err(Diagnostic::invalid(
                "invalid_level",
                "expected −100 to 0 dBFS peak",
            ));
        }
        if !(-140.0..=-60.).contains(&self.regularization_db) {
            return Err(Diagnostic::invalid(
                "invalid_inverse",
                "expected −140 to −60 dB regularization relative to peak bin power",
            ));
        }
        let active = frames.saturating_sub(self.tail_frames);
        let seconds = (active as f64 - 1.) / rate;
        if frames > 65536
            || self.tail_frames < GUARD
            || active < 256
            || !(1..=active / 4).contains(&self.fade_frames)
            || seconds * self.integral(1.) < 10.
            || seconds * (self.to_hz - self.from_hz) < 8.
        {
            return Err(Diagnostic::invalid(
                "invalid_duration",
                "sweep needs ≥256 frames, ≥10 cycles, span × seconds ≥8, fades of 1 frame to ¼ sweep, ≥32 tail frames and ≤65536 total measurement frames",
            ));
        }
        Ok(())
    }

    pub(crate) fn generate(self, frames: Range<usize>, rate: u32) -> Vec<f32> {
        let mut samples = vec![0.; frames.end];
        let last = frames.len() - self.tail_frames - 1;
        let seconds = last as f64 / f64::from(rate);
        let peak = amplitude(self.level_dbfs_peak);
        for i in 0..=last {
            let phase = TAU * seconds * self.integral(i as f64 / last as f64);
            let edge = i.min(last - i).min(self.fade_frames);
            let fade = 0.5 - 0.5 * (PI * edge as f64 / self.fade_frames as f64).cos();
            samples[frames.start + i] = (peak * fade * phase.sin()) as f32;
        }
        samples
    }
}

#[derive(Serialize)]
pub struct Capture {
    pub origin_frame: usize,
    pub latency_removed_frames: usize,
    pub sweep_frames: usize,
    pub initial_phase_rad: f64,
    pub fade: &'static str,
    pub fft_length: usize,
    pub zero_padding_frames: usize,
    pub bin_spacing_hz: f64,
    pub inverse: &'static str,
    pub inverse_delay_frames: usize,
    pub ifft_scale: f64,
    pub phase: crate::phase::Method,
    pub input_floor_db: f64,
    pub valid_bands_hz: Vec<[f64; 2]>,
    pub tail_guard_frames: usize,
    pub tail_floor_db: f64,
    pub outputs: Vec<Output>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unavailable {
    InvalidAudio,
    TruncatedTail,
    WeakExcitation,
}

#[derive(Serialize)]
pub struct Output {
    pub channel: &'static str,
    pub unavailable: Option<Unavailable>,
    pub response: Vec<ResponseBin>,
    /// Signed impulse samples indexed by lag from the time origin, not raw frame.
    pub impulse: Vec<f64>,
    pub peak_frame: Option<usize>,
}

struct InverseBin {
    bin: usize,
    frequency_hz: f64,
    weight: Option<Complex64>,
}

impl Output {
    fn recover(
        &mut self,
        inverse: &[InverseBin],
        y: &[Complex64],
        ifft: &dyn Fft<f64>,
        tail: usize,
    ) {
        // Keep the phase estimate and the time trace on exactly the same
        // mask. Missing input bins have zero weight, not unity gain.
        let mut h = vec![Complex64::default(); ifft.len()];
        for entry in inverse {
            let bin = entry.bin;
            let transfer = match entry.weight {
                None => Err(spectrum::Unavailable::BelowInputFloor),
                Some(_) if y[bin].norm_sqr() == 0. => Err(spectrum::Unavailable::SilentOutput),
                Some(w) => {
                    h[bin] = y[bin] * w;
                    h[ifft.len() - bin] = h[bin].conj();
                    Ok(h[bin])
                }
            };
            self.response.push(ResponseBin::transfer(
                bin,
                entry.frequency_hz,
                transfer,
                None,
            ));
        }
        ifft.process(&mut h);
        // A long fade can leave the cut quiet even when the main arrival
        // falls beyond the retained lags. Never promote its earlier sidelobe.
        let peak = h[..ifft.len() / 2]
            .iter()
            .enumerate()
            .filter(|(_, v)| v.re != 0.)
            .max_by(|a, b| a.1.re.abs().total_cmp(&b.1.re.abs()))
            .map(|(i, _)| i);
        if peak.is_some_and(|lag| lag > tail) {
            self.unavailable = Some(Unavailable::TruncatedTail);
            self.response.clear();
            return;
        }
        self.peak_frame = peak;
        self.impulse = h[..=tail]
            .iter()
            .map(|v| v.re / ifft.len() as f64)
            .collect();
    }
}

fn transform(fft: &dyn Fft<f64>, samples: &[f32]) -> Vec<Complex64> {
    let mut buffer = vec![Complex64::default(); fft.len()];
    for (z, &x) in buffer.iter_mut().zip(samples) {
        z.re = f64::from(x);
    }
    fft.process(&mut buffer);
    buffer
}

impl Sweep {
    pub(crate) fn analyze<'a>(
        self,
        origin_frame: usize,
        rate: u32,
        latency: usize,
        input: &[f32],
        outputs: impl Iterator<Item = (&'static str, Option<&'a [f32]>)>,
    ) -> Capture {
        // Reserve distinct positive and negative lags for the entire capture.
        // No circular rotation, peak alignment or inverse-filter group delay.
        let n = 2 * input.len().next_power_of_two();
        let mut planner = FftPlanner::new();
        let fft = planner.plan_fft_forward(n);
        let ifft = planner.plan_fft_inverse(n);
        let spacing = f64::from(rate) / n as f64;
        let x = transform(&*fft, input);
        let peak = x.iter().map(|z| z.norm_sqr()).fold(0., f64::max);
        let floor = peak * 10_f64.powf(INPUT_FLOOR_DB / 10.);
        let lambda = peak * 10_f64.powf(self.regularization_db / 10.);
        let mut bands: Vec<[f64; 2]> = Vec::new();
        let mut inverse = Vec::new();
        for (bin, x) in x.iter().enumerate().take(n / 2 + 1) {
            let frequency_hz = bin as f64 * spacing;
            if !(self.from_hz..=self.to_hz).contains(&frequency_hz) {
                continue;
            }
            let power = x.norm_sqr();
            let weight = if power > 0. && power >= floor {
                // Frequencies are exact multiples of Fs / 2^k.
                match bands.last_mut() {
                    Some(last) if last[1] + spacing == frequency_hz => last[1] = frequency_hz,
                    _ => bands.push([frequency_hz; 2]),
                }
                Some(x.conj() / (power + lambda))
            } else {
                None
            };
            inverse.push(InverseBin {
                bin,
                frequency_hz,
                weight,
            });
        }
        let phase = crate::phase::Method::new(spacing, latency);
        let mut rows = Vec::new();
        for (channel, samples) in outputs {
            let mut row = Output {
                channel,
                unavailable: None,
                response: vec![],
                impulse: vec![],
                peak_frame: None,
            };
            match samples {
                None => row.unavailable = Some(Unavailable::InvalidAudio),
                Some(_) if bands.is_empty() => row.unavailable = Some(Unavailable::WeakExcitation),
                Some(y) if unfinished(y) => row.unavailable = Some(Unavailable::TruncatedTail),
                Some(y) => {
                    let y = transform(&*fft, y);
                    row.recover(&inverse, &y, &*ifft, self.tail_frames);
                    phase.apply(&mut row.response);
                }
            }
            rows.push(row);
        }
        Capture {
            origin_frame,
            latency_removed_frames: latency,
            sweep_frames: input.len() - self.tail_frames,
            initial_phase_rad: 0.,
            fade: "raised_cosine",
            fft_length: n,
            zero_padding_frames: n - input.len(),
            bin_spacing_hz: spacing,
            inverse: "conj(X) / (|X|² + max(|X|²) × 10^(regularization_db/10))",
            inverse_delay_frames: 0,
            ifft_scale: 1. / n as f64,
            phase,
            input_floor_db: INPUT_FLOOR_DB,
            valid_bands_hz: bands,
            tail_guard_frames: GUARD,
            tail_floor_db: TAIL_FLOOR_DB,
            outputs: rows,
        }
    }
}

// Active output at the cut would contaminate the inverse at *all* lags.
fn unfinished(samples: &[f32]) -> bool {
    let peak = samples.iter().map(|v| v.abs()).fold(0., f32::max);
    let threshold = f64::from(peak) * amplitude(TAIL_FLOOR_DB);
    samples[samples.len() - GUARD..]
        .iter()
        .any(|v| f64::from(v.abs()) > threshold)
}

impl std::fmt::Display for Sweep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:?} sweep {}–{} Hz at {} dBFS peak, {}-frame fades, {}-frame tail, {} dB regularization",
            self.law,
            self.from_hz,
            self.to_hz,
            self.level_dbfs_peak,
            self.fade_frames,
            self.tail_frames,
            self.regularization_db
        )
    }
}

struct LagOverview<'a>(&'a [f64]);

impl std::fmt::Display for LagOverview<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let samples = self.0;
        let rows = samples.len().min(8);
        write!(
            f,
            "    Lag (frames)    Min (linear) @ lag    Max (linear) @ lag"
        )?;
        for row in 0..rows {
            let start = row * samples.len() / rows;
            let end = (row + 1) * samples.len() / rows;
            let (mut min, mut max) = (start, start);
            for lag in start + 1..end {
                if samples[lag] < samples[min] {
                    min = lag;
                }
                if samples[lag] > samples[max] {
                    max = lag;
                }
            }
            write!(
                f,
                "\n    {start:>5}–{:<5}       {:+10.3e} @ {min:<5}    {:+10.3e} @ {max}",
                end - 1,
                samples[min],
                samples[max]
            )?;
        }
        Ok(())
    }
}

impl Capture {
    pub fn print(&self) {
        println!(
            "  Band-limited impulse · lag 0 at input frame {}, inverse delay {} frames, {} Hz/bin",
            self.origin_frame, self.inverse_delay_frames, self.bin_spacing_hz
        );
        println!("  Valid input bands (Hz): {:?}", self.valid_bands_hz);
        for row in &self.outputs {
            print!("  {}: ", row.channel);
            if let Some(reason) = &row.unavailable {
                println!("unavailable ({reason:?})");
            } else if let Some(i) = row.peak_frame {
                let start = i.saturating_sub(3);
                let end = (i + 4).min(row.impulse.len());
                println!(
                    "peak {:+.6} at lag {i} frames; trace [{start}, {end}) {:+.6?}",
                    row.impulse[i],
                    &row.impulse[start..end]
                );
                println!("{}", LagOverview(&row.impulse));
            } else {
                println!(
                    "zero impulse; no peak delay; trace [0, {})",
                    row.impulse.len()
                );
            }
            if !row.response.is_empty() {
                crate::phase::print(&row.response);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LagOverview;

    #[test]
    fn lag_overview_keeps_both_polarities_and_distant_taps() {
        let mut impulse = vec![0.; 64_001];
        impulse[0] = 1.;
        impulse[32_007] = -0.25;
        impulse[32_100] = 0.125;
        impulse[64_000] = -1e-8;

        let text = LagOverview(&impulse).to_string();
        let rows: Vec<_> = text.lines().skip(1).map(str::trim).collect();
        assert_eq!(rows.len(), 8);
        assert!(rows[0].starts_with("0–7999"));
        assert!(rows[0].ends_with("+1.000e0 @ 0"));
        assert!(rows[4].contains("-2.500e-1 @ 32007"));
        assert!(rows[4].ends_with("+1.250e-1 @ 32100"));
        assert!(rows[7].starts_with("56000–64000"));
        assert!(rows[7].contains("-1.000e-8 @ 64000"));
    }
}
