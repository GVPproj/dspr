//! Finite periodic noise: randomize the phases of conjugate Fourier pairs,
//! not their powers. One inverse transform covers settling and capture together.

use crate::host::Diagnostic;
use crate::measurement::{Levels, measure};
use crate::probe::Layout;
use crate::signal::amplitude;
use clap::{Args, ValueEnum};
use rustfft::{FftPlanner, num_complex::Complex64};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::f64::consts::TAU;
use std::ops::Range;

#[derive(Clone, Copy, Debug, ValueEnum, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Color {
    White,
    Pink,
    Brown,
}

#[derive(Clone, Copy, Debug, Args, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[group(skip)]
pub struct Noise {
    /// Source power density: flat, 1/f or 1/f².
    #[arg(long, value_enum, default_value_t = Color::White)]
    pub color: Color,
    /// Initial state of the phase generator.
    #[arg(long, default_value_t = 42)]
    pub seed: u64,
    /// First allowed source frequency in Hz, strictly above DC.
    #[arg(long, default_value_t = 20.0)]
    pub from_hz: f64,
    /// Last allowed source frequency in Hz, strictly below Nyquist.
    #[arg(long, default_value_t = 20000.0)]
    pub to_hz: f64,
    /// RMS over settling and measurement together. Peaks above full scale are rejected.
    #[arg(long, allow_hyphen_values = true, default_value_t = -18.0)]
    pub level_dbfs_rms: f64,
}

impl Noise {
    pub(crate) fn validate(&self, frames: usize, rate: u32) -> Result<(), Diagnostic> {
        if !(0.0 < self.from_hz && self.from_hz < self.to_hz && self.to_hz < f64::from(rate) / 2.0)
        {
            return Err(Diagnostic::invalid(
                "invalid_band",
                "noise requires 0 < from-hz < to-hz < Nyquist",
            ));
        }
        if !self.level_dbfs_rms.is_finite()
            || self.level_dbfs_rms >= 0.0
            || amplitude(self.level_dbfs_rms) < f64::from(f32::MIN_POSITIVE)
        {
            return Err(Diagnostic::invalid(
                "invalid_level",
                "expected a normal float32 RMS below 0 dBFS",
            ));
        }
        if self.bins(frames, rate).next().is_none() {
            return Err(Diagnostic::invalid(
                "invalid_band",
                "noise band contains no source frequencies; increase duration or widen the band",
            ));
        }
        Ok(())
    }

    fn bins(&self, frames: usize, rate: u32) -> impl Iterator<Item = usize> {
        (1..frames.div_ceil(2)).filter(move |&k| {
            let hz = k as f64 * f64::from(rate) / frames as f64;
            (self.from_hz..=self.to_hz).contains(&hz)
        })
    }

    pub(crate) fn generate(self, frames: usize, rate: u32) -> Result<Vec<f32>, Diagnostic> {
        let mut state = self.seed;
        let mut spectrum = vec![Complex64::default(); frames];
        for k in self.bins(frames, rate) {
            // The spacing is constant; the omitted factor of Hz/bin cancels
            // when setting the level. Amplitude is the square root of power.
            let magnitude = match self.color {
                Color::White => 1.0,
                Color::Pink => 1.0 / (k as f64).sqrt(),
                Color::Brown => 1.0 / k as f64,
            };
            let value = Complex64::from_polar(magnitude, TAU * phase(&mut state));
            spectrum[k] = value;
            spectrum[frames - k] = value.conj();
        }
        FftPlanner::new()
            .plan_fft_inverse(frames)
            .process(&mut spectrum);
        let power = spectrum.iter().map(|x| x.re * x.re).sum::<f64>() / frames as f64;
        let scale = amplitude(self.level_dbfs_rms) / power.sqrt();
        spectrum
            .into_iter()
            .map(|x| {
                let sample = x.re * scale;
                if sample.abs() <= 1.0 {
                    Ok(sample as f32)
                } else {
                    Err(Diagnostic::invalid(
                        "invalid_level",
                        "noise peak exceeds full scale; request a lower RMS",
                    ))
                }
            })
            .collect()
    }
}

// SplitMix64, with the high 53 bits mapped to a uniform fraction of one turn.
fn phase(state: &mut u64) -> f64 {
    *state = state.wrapping_add(0x9e3779b97f4a7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
}

#[derive(Serialize)]
pub struct Stimulus {
    pub generator: &'static str,
    pub coloring: &'static str,
    pub normalization: Range<usize>,
    pub encoding: &'static str,
    pub channels: &'static [&'static str],
    pub sample_sha256: String,
    pub levels: Levels,
    pub crest_db: Option<f64>,
}

impl Stimulus {
    /// Hash the actual shared float32 input in frame-major layout order, not
    /// coefficients, requested levels or zero padding for the latency flush.
    pub(crate) fn measure(samples: &[f32], layout: Layout) -> Result<Self, Diagnostic> {
        let levels = measure(samples).ok_or_else(|| {
            Diagnostic::invalid("unavailable_window", "missing or invalid noise stimulus")
        })?;
        let channels = layout.channels();
        let mut hash = Sha256::new();
        for sample in samples {
            for _ in channels {
                hash.update(sample.to_le_bytes());
            }
        }
        Ok(Self {
            generator: "splitmix64-phase-v1",
            coloring: "fourier-pairs-v1",
            normalization: 0..samples.len(),
            encoding: "float32_le_interleaved",
            channels,
            sample_sha256: format!("{:x}", hash.finalize()),
            levels,
            crest_db: (!levels.silent).then_some(levels.peak_dbfs - levels.rms_dbfs),
        })
    }
}
