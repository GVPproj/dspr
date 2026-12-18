//! Calibrated one-sided spectra. Use unnormalized, negative-exponent FFTs;
//! keep segments complex until after any matched-channel products.

use crate::host::Diagnostic;
use clap::{Args, ValueEnum};
use rustfft::{Fft, FftPlanner, num_complex::Complex64};
use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;
use std::ops::Range;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Window {
    Rectangular,
    /// Periodic Hann taper.
    Hann,
}

#[derive(Clone, Copy, Debug, Args, Deserialize)]
#[serde(deny_unknown_fields)]
#[group(skip)]
pub struct Options {
    /// Even samples per segment, 4–65536. Bin spacing is sample rate / length.
    #[arg(long, default_value_t = 4800)]
    pub fft_length: usize,
    /// Segment weighting before the FFT.
    #[arg(long, value_enum, default_value_t = Window::Rectangular)]
    pub window: Window,
    /// Frames shared by adjacent segments, at most 75% of the length.
    #[arg(long, default_value_t = 0)]
    pub overlap_frames: usize,
    /// Include bin centers from this frequency in Hz.
    #[arg(long, default_value_t = 0.0)]
    #[serde(default)]
    pub band_from_hz: f64,
    /// Include bin centers through this frequency in Hz (default: Nyquist).
    #[arg(long)]
    pub band_to_hz: Option<f64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Grid {
    pub sample_rate_hz: u32,
    /// Union of complete segments in the latency-compensated input timebase.
    pub frames: Range<usize>,
    pub window: Window,
    pub fft_length: usize,
    pub bin_spacing_hz: f64,
    pub overlap_frames: usize,
    pub segments: usize,
    pub band_hz: [f64; 2],
    pub edge_policy: &'static str,
    pub coherent_gain: f64,
    pub noise_bandwidth_hz: f64,
    #[serde(skip)]
    pub(crate) bins: Range<usize>,
}

impl Options {
    pub fn grid(self, rate: u32, frames: Range<usize>) -> Result<Grid, Diagnostic> {
        let n = self.fft_length;
        if !(4..=65536).contains(&n) || !n.is_multiple_of(2) {
            return Err(Diagnostic::invalid(
                "invalid_fft",
                "expected an even FFT length from 4 through 65536",
            ));
        }
        if self.overlap_frames > n * 3 / 4 {
            return Err(Diagnostic::invalid(
                "invalid_overlap",
                "overlap must not exceed 75% of the FFT length",
            ));
        }
        if frames.len() < n {
            return Err(Diagnostic::invalid(
                "unavailable_window",
                format!("FFT needs {n} measurement frames; got {}", frames.len()),
            ));
        }
        let hop = n - self.overlap_frames;
        let segments = 1 + (frames.len() - n) / hop;
        let end = frames.start + (segments - 1) * hop + n;
        let nyquist = f64::from(rate) / 2.0;
        let lo = self.band_from_hz;
        let hi = self.band_to_hz.unwrap_or(nyquist);
        if !(0.0 <= lo && lo < hi && hi <= nyquist) {
            return Err(Diagnostic::invalid(
                "invalid_band",
                format!("expected 0 <= band-from-hz < band-to-hz <= {nyquist}"),
            ));
        }
        let hz = |k: usize| k as f64 * f64::from(rate) / n as f64;
        let mut centers = (0..=n / 2).filter(|&k| (lo..=hi).contains(&hz(k)));
        let first = centers.next().ok_or_else(|| {
            Diagnostic::invalid("invalid_band", "band contains no FFT bin centers")
        })?;
        let last = centers.next_back().unwrap_or(first);
        // Exact moments of the periodic windows: mean(w), mean(w²)/mean(w)².
        let (coherent_gain, bandwidth_bins) = match self.window {
            Window::Rectangular => (1.0, 1.0),
            Window::Hann => (0.5, 1.5),
        };
        Ok(Grid {
            sample_rate_hz: rate,
            frames: frames.start..end,
            window: self.window,
            fft_length: n,
            bin_spacing_hz: hz(1),
            overlap_frames: self.overlap_frames,
            segments,
            band_hz: [lo, hi],
            edge_policy: "inclusive_centers",
            coherent_gain,
            noise_bandwidth_hz: bandwidth_bins * hz(1),
            bins: first..last + 1,
        })
    }
}

#[derive(Serialize)]
pub struct Spectrum {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimator: Option<Estimator>,
    pub input: Trace,
    pub outputs: Vec<Output>,
}

#[derive(Serialize)]
pub struct Output {
    pub channel: &'static str,
    pub spectrum: Option<Trace>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response: Option<Vec<ResponseBin>>,
}

#[derive(Serialize)]
pub struct Estimator {
    pub min_segments: usize,
    pub min_coherence: f64,
    pub min_delay_coherence: f64,
    pub floor_dbfs_per_hz: f64,
    pub phase: crate::phase::Method,
}

#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Unavailable {
    TooFewSegments,
    OutsideSourceBand,
    BelowInputFloor,
    SilentOutput,
    LowCoherence,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct ResponseBin {
    pub bin: usize,
    pub frequency_hz: f64,
    pub gain_db: Option<f64>,
    pub real: Option<f64>,
    pub imaginary: Option<f64>,
    pub coherence: Option<f64>,
    pub unavailable: Option<Unavailable>,
    #[serde(flatten)]
    pub timing: crate::phase::Timing,
}

impl ResponseBin {
    pub(crate) fn transfer(
        bin: usize,
        frequency_hz: f64,
        transfer: Result<Complex64, Unavailable>,
        coherence: Option<f64>,
    ) -> Self {
        let h = transfer.ok();
        let gain_db = h.and_then(|v| power_db(v.norm_sqr()));
        Self {
            bin,
            frequency_hz,
            gain_db,
            timing: crate::phase::Timing::wrapped(h, gain_db),
            real: h.map(|v| v.re),
            imaginary: h.map(|v| v.im),
            coherence,
            unavailable: transfer.err(),
        }
    }
}

impl Estimator {
    fn new(grid: &Grid, latency: usize) -> Self {
        // Approximate H1 phase scatter sqrt((1-C)/(2 C (K-1))) for
        // magnitude-squared coherence C. Count only new frames in overlaps
        // toward K. Budget 50 µs for the centered slope, allowing the two
        // phase errors to add rather than assuming independent neighbors.
        let extra_averages = (grid.segments - 1) as f64
            * (grid.fft_length - grid.overlap_frames) as f64
            / grid.fft_length as f64;
        let phase_budget = TAU * grid.bin_spacing_hz * 50e-6;
        let min_coherence = 0.9;
        Self {
            min_segments: 4,
            min_coherence,
            min_delay_coherence: (1. / (1. + 2. * extra_averages * phase_budget.powi(2)))
                .max(min_coherence),
            floor_dbfs_per_hz: -120.0,
            phase: crate::phase::Method::new(grid.bin_spacing_hz, latency),
        }
    }

    fn apply_timing(&self, bins: &mut [ResponseBin]) {
        self.phase.apply(bins);
        for i in 1..bins.len().saturating_sub(1) {
            if bins[i].timing.group_delay_seconds.is_some()
                && bins[i - 1..=i + 1]
                    .iter()
                    .any(|b| b.coherence.is_none_or(|c| c < self.min_delay_coherence))
            {
                bins[i].timing.group_delay_seconds = None;
                bins[i].timing.timing_unavailable = Some(crate::phase::Unavailable::UncertainDelay);
            }
        }
    }

    // Common averaging, window and one-sided factors cancel from both ratios.
    // Reject weak excitation using calibrated *input* density, not raw |X|².
    fn estimate(
        &self,
        input: &Bin,
        source: [f64; 2],
        segments: usize,
        xx: f64,
        yy: f64,
        xy: Complex64,
    ) -> ResponseBin {
        let mut coherence = None;
        let transfer = if segments < self.min_segments {
            Err(Unavailable::TooFewSegments)
        } else if !(source[0]..=source[1]).contains(&input.frequency_hz) {
            Err(Unavailable::OutsideSourceBand)
        } else if input
            .density_dbfs_per_hz
            .is_none_or(|v| v < self.floor_dbfs_per_hz)
        {
            Err(Unavailable::BelowInputFloor)
        } else if yy == 0.0 {
            Err(Unavailable::SilentOutput)
        } else {
            let score = (xy.norm_sqr() / (xx * yy)).clamp(0.0, 1.0);
            coherence = Some(score);
            if score < self.min_coherence {
                Err(Unavailable::LowCoherence)
            } else {
                Ok(xy / xx)
            }
        };
        ResponseBin::transfer(input.bin, input.frequency_hz, transfer, coherence)
    }
}

#[derive(Serialize)]
pub struct Trace {
    pub bins: Vec<Bin>,
    pub band_rms_dbfs: Option<f64>,
}

#[derive(Serialize)]
pub struct Bin {
    pub bin: usize,
    pub frequency_hz: f64,
    pub peak_dbfs: Option<f64>,
    pub density_dbfs_per_hz: Option<f64>,
}

fn power_db(power: f64) -> Option<f64> {
    (power > 0.0).then(|| 10.0 * power.log10())
}

pub(crate) struct Transform {
    fft: Arc<dyn Fft<f64>>,
    window: Vec<f64>,
    scratch: Vec<Complex64>,
    buffer: Vec<Complex64>,
}

impl Transform {
    pub(crate) fn new(grid: &Grid) -> Self {
        let n = grid.fft_length;
        let fft = FftPlanner::new().plan_fft_forward(n);
        let window = (0..n)
            .map(|i| match grid.window {
                Window::Rectangular => 1.0,
                Window::Hann => 0.5 - 0.5 * (TAU * i as f64 / n as f64).cos(),
            })
            .collect();
        Self {
            scratch: vec![Complex64::default(); fft.get_inplace_scratch_len()],
            buffer: vec![Complex64::default(); n],
            fft,
            window,
        }
    }

    pub(crate) fn segment(&mut self, samples: &[f32]) -> &[Complex64] {
        debug_assert_eq!(samples.len(), self.buffer.len());
        for ((v, &x), &weight) in self.buffer.iter_mut().zip(samples).zip(&self.window) {
            *v = Complex64::new(f64::from(x) * weight, 0.0);
        }
        self.fft
            .process_with_scratch(&mut self.buffer, &mut self.scratch);
        &self.buffer[..=samples.len() / 2]
    }
}

impl Grid {
    pub(crate) fn frequency_hz(&self, bin: usize) -> f64 {
        bin as f64 * f64::from(self.sample_rate_hz) / self.fft_length as f64
    }

    /// Compare directly with the reported centers. Do not round a requested
    /// frequency to a bin index or interpolate between bins.
    pub(crate) fn exact_bin(&self, hz: f64) -> Option<usize> {
        self.bins.clone().find(|&k| self.frequency_hz(k) == hz)
    }

    /// Inputs are validated, aligned measurement slices (not raw host buffers).
    pub(crate) fn analyze<'a>(
        &self,
        input: &[f32],
        outputs: impl Iterator<Item = (&'static str, Option<&'a [f32]>)>,
        source: Option<[f64; 2]>,
        latency: usize,
    ) -> Spectrum {
        // Accumulate matched products as we go: memory scales with FFT length,
        // not the number of segments. A missing raw channel remains a gap.
        struct Sums<'a> {
            channel: &'static str,
            samples: Option<&'a [f32]>,
            yy: Vec<f64>,
            xy: Vec<Complex64>,
        }
        let count = self.bins.len();
        let mut transform = Transform::new(self);
        let mut xx = vec![0.0; count];
        let mut x = vec![Complex64::default(); count];
        let mut sums: Vec<_> = outputs
            .map(|(channel, samples)| Sums {
                channel,
                samples,
                yy: vec![0.0; count],
                xy: if source.is_some() {
                    vec![Complex64::default(); count]
                } else {
                    vec![]
                },
            })
            .collect();
        for segment in 0..self.segments {
            let start = segment * (self.fft_length - self.overlap_frames);
            let range = start..start + self.fft_length;
            x.copy_from_slice(&transform.segment(&input[range.clone()])[self.bins.clone()]);
            for (power, bin) in xx.iter_mut().zip(&x) {
                *power += bin.norm_sqr();
            }
            for channel in &mut sums {
                let Some(samples) = channel.samples else {
                    continue;
                };
                let y = &transform.segment(&samples[range.clone()])[self.bins.clone()];
                for (power, bin) in channel.yy.iter_mut().zip(y) {
                    *power += bin.norm_sqr();
                }
                for (i, cross) in channel.xy.iter_mut().enumerate() {
                    *cross += x[i].conj() * y[i];
                }
            }
        }
        let input = self.calibrate(&xx);
        let estimator = source.map(|_| Estimator::new(self, latency));
        let outputs = sums
            .into_iter()
            .map(|s| Output {
                channel: s.channel,
                spectrum: s.samples.map(|_| self.calibrate(&s.yy)),
                response: source
                    .zip(estimator.as_ref())
                    .filter(|_| s.samples.is_some())
                    .map(|(band, h1)| {
                        let mut bins: Vec<_> = input
                            .bins
                            .iter()
                            .enumerate()
                            .map(|(i, bin)| {
                                h1.estimate(bin, band, self.segments, xx[i], s.yy[i], s.xy[i])
                            })
                            .collect();
                        h1.apply_timing(&mut bins);
                        bins
                    }),
            })
            .collect();
        Spectrum {
            input,
            outputs,
            estimator,
        }
    }

    fn calibrate(&self, sums: &[f64]) -> Trace {
        let sum_w = self.fft_length as f64 * self.coherent_gain;
        let mut total = 0.0;
        let bins = self
            .bins
            .clone()
            .zip(sums)
            .map(|(bin, sum)| {
                // For a sinusoid, fold amplitude. For density, fold power instead.
                let fold = if bin == 0 || bin == self.fft_length / 2 {
                    1.0
                } else {
                    2.0
                };
                let power = sum / (self.segments as f64 * sum_w * sum_w);
                let density = fold * power / self.noise_bandwidth_hz;
                total += density * self.bin_spacing_hz;
                Bin {
                    bin,
                    frequency_hz: self.frequency_hz(bin),
                    peak_dbfs: power_db(fold * fold * power),
                    density_dbfs_per_hz: power_db(density),
                }
            })
            .collect();
        Trace {
            bins,
            band_rms_dbfs: power_db(total),
        }
    }
}

impl Spectrum {
    pub fn print(&self, grid: &Grid) {
        println!(
            "FFT {} {:?}, {} Hz/bin, {} segments, {} frames overlap, frames [{}, {}), gain {}, noise bandwidth {} Hz, inclusive centers {}–{} Hz",
            grid.fft_length,
            grid.window,
            grid.bin_spacing_hz,
            grid.segments,
            grid.overlap_frames,
            grid.frames.start,
            grid.frames.end,
            grid.coherent_gain,
            grid.noise_bandwidth_hz,
            grid.band_hz[0],
            grid.band_hz[1]
        );
        let print = |name: &str, trace: &Trace| {
            print!("  {name}: ");
            if let Some(rms) = trace.band_rms_dbfs {
                if self.estimator.is_some() {
                    println!("band {rms:.4} dBFS RMS");
                    return;
                }
                let bin = trace
                    .bins
                    .iter()
                    .max_by(|a, b| a.peak_dbfs.partial_cmp(&b.peak_dbfs).unwrap())
                    .unwrap();
                println!(
                    "band {rms:.4} dBFS RMS; strongest bin {} ({} Hz) {:.4} dBFS peak, {:.4} dBFS/Hz",
                    bin.bin,
                    bin.frequency_hz,
                    bin.peak_dbfs.unwrap(),
                    bin.density_dbfs_per_hz.unwrap()
                );
            } else {
                println!("zero band power (no finite dB level)");
            }
        };
        print("input", &self.input);
        if let Some(h1) = &self.estimator {
            println!(
                "  H1: at least {} segments, input ≥ {} dBFS/Hz, coherence ≥ {}; delay needs ≥ {:.8} across three bins",
                h1.min_segments, h1.floor_dbfs_per_hz, h1.min_coherence, h1.min_delay_coherence
            );
        }
        for output in &self.outputs {
            if let Some(trace) = &output.spectrum {
                print(output.channel, trace);
            }
            if let Some(bins) = &output.response {
                let reliable = bins.iter().filter(|b| b.gain_db.is_some()).count();
                print!("    {reliable}/{} reliable bins", bins.len());
                if let Some(bin) = bins
                    .iter()
                    .filter(|b| b.gain_db.is_some())
                    .min_by(|a, b| a.gain_db.partial_cmp(&b.gain_db).unwrap())
                {
                    print!(
                        "; minimum gain {:+.4} dB at {} Hz (bin {}, coherence {:.6})",
                        bin.gain_db.unwrap(),
                        bin.frequency_hz,
                        bin.bin,
                        bin.coherence.unwrap()
                    );
                }
                for (reason, label) in [
                    (Unavailable::TooFewSegments, "too few segments"),
                    (Unavailable::OutsideSourceBand, "outside source band"),
                    (Unavailable::BelowInputFloor, "below input floor"),
                    (Unavailable::SilentOutput, "silent output"),
                    (Unavailable::LowCoherence, "low coherence"),
                ] {
                    let count = bins
                        .iter()
                        .filter(|b| b.unavailable == Some(reason))
                        .count();
                    if count > 0 {
                        print!("; {count} {label}");
                    }
                }
                println!();
                crate::phase::print(bins);
            }
        }
    }
}
