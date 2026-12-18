//! Coherent line measurements and periodic multisine stimuli. Cycle one
//! period through settling and capture without resetting phase.

use crate::curve::FLOOR_DBFS_PEAK;
use crate::host::Diagnostic;
use crate::signal::amplitude;
use crate::spectrum::{Grid, Options, Window};
use rustfft::{FftPlanner, num_complex::Complex64};
use serde::Serialize;
use std::ops::Range;

/// Reject off-bin leakage by requiring this peak ratio to both adjacent bins.
pub(crate) const LINE_CONTRAST: f64 = 4.;
pub(crate) const MAX_HARMONIC_ORDER: usize = 32;

#[derive(Clone, Debug, Serialize)]
pub struct Source {
    pub components: Vec<Component>,
    pub floor_dbfs_peak: f64,
    #[serde(skip)]
    period: Vec<f32>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Component {
    pub frequency_hz: f64,
    pub peak: f64,
    pub phase_deg: f64,
    #[serde(skip)]
    pub(crate) bin: usize,
}

pub(crate) fn grid(rate: u32, frames: Range<usize>) -> Result<Grid, Diagnostic> {
    Options {
        fft_length: frames.len(),
        window: Window::Rectangular,
        overlap_frames: 0,
        band_from_hz: 0.,
        band_to_hz: None,
    }
    .grid(rate, frames)
}

pub(crate) fn carrier(grid: &Grid, hz: f64) -> Result<usize, Diagnostic> {
    grid.exact_bin(hz)
        .filter(|&k| k > 0 && k < grid.fft_length / 2)
        .ok_or_else(|| {
            Diagnostic::invalid(
                "invalid_carrier",
                format!(
                    "{hz} Hz must be an exact FFT center between DC and Nyquist ({} Hz spacing); adjust --measure-ms or the sample rate",
                    grid.bin_spacing_hz
                ),
            )
        })
}

pub(crate) fn level(db: f64) -> Result<f64, Diagnostic> {
    if !(-100.0..=0.0).contains(&db) {
        return Err(Diagnostic::invalid(
            "invalid_level",
            "expected −100 through 0 dBFS peak",
        ));
    }
    Ok(amplitude(db))
}

pub(crate) fn resolution_help() -> String {
    format!(
        "Resolved lines must reach {FLOOR_DBFS_PEAK} dBFS peak and {LINE_CONTRAST}× the magnitude of each adjacent FFT bin."
    )
}

pub(crate) fn validate_max_order(order: usize) -> Result<(), Diagnostic> {
    if !(2..=MAX_HARMONIC_ORDER).contains(&order) {
        return Err(Diagnostic::invalid(
            "invalid_order",
            format!("expected max-order from 2 through {MAX_HARMONIC_ORDER}"),
        ));
    }
    Ok(())
}

pub(crate) fn fold(bin: usize, n: usize) -> usize {
    let k = bin % n;
    k.min(n - k)
}

impl Source {
    /// Each component is (positive bin, sine peak, phase at frame zero in
    /// degrees). The inverse FFT is unnormalized. Use conjugate halves so
    /// their sum is a real sine, and normalize only for sample-peak drives.
    pub(crate) fn new(
        grid: &Grid,
        tones: impl IntoIterator<Item = (usize, f64, f64)>,
        sample_peak: Option<f64>,
    ) -> Self {
        let n = grid.fft_length;
        let mut samples = vec![Complex64::default(); n];
        let mut components = Vec::new();
        for (bin, peak, phase_deg) in tones {
            samples[bin] = Complex64::from_polar(peak / 2., (phase_deg - 90.).to_radians());
            samples[n - bin] = samples[bin].conj();
            components.push(Component {
                frequency_hz: grid.frequency_hz(bin),
                peak,
                phase_deg,
                bin,
            });
        }
        FftPlanner::new().plan_fft_inverse(n).process(&mut samples);
        let scale = sample_peak.map_or(1., |peak| {
            peak / samples.iter().map(|s| s.re.abs()).fold(0., f64::max)
        });
        for c in &mut components {
            c.peak *= scale;
        }
        Self {
            components,
            floor_dbfs_peak: FLOOR_DBFS_PEAK,
            period: samples.into_iter().map(|s| (s.re * scale) as f32).collect(),
        }
    }

    pub(crate) fn exceeds_full_scale(&self) -> bool {
        self.period.iter().any(|sample| sample.abs() > 1.)
    }

    pub(crate) fn generate(&self, frames: usize) -> Vec<f32> {
        self.period.iter().copied().cycle().take(frames).collect()
    }
}
