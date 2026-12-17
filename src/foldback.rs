//! Describe what occupies a bin, not what caused it. Fold harmonics in
//! integer bin space, then visit each measured bin once, even on collisions.

use crate::curve::FLOOR_DBFS_PEAK;
use crate::host::Diagnostic;
use crate::lines::{self, Source};
use crate::spectrum::{Grid, Spectrum};
use clap::{Args, ValueEnum};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Waveform {
    Sine,
    Square,
    Triangle,
    Sawtooth,
}

#[derive(Clone, Copy, Debug, Serialize, Args)]
pub struct Foldback {
    /// Band-limited source synthesized from sine components.
    #[arg(long, value_enum, default_value_t = Waveform::Sine)]
    pub waveform: Waveform,
    /// Fundamental at an exact FFT center below Nyquist.
    #[arg(long, default_value_t = crate::probe::DEFAULT_FREQUENCY_HZ)]
    pub frequency_hz: f64,
    /// Sample peak of the combined waveform (−100 to 0 dBFS).
    #[arg(long, allow_hyphen_values = true, default_value_t = crate::probe::DEFAULT_LEVEL_DBFS_PEAK)]
    pub level_dbfs_peak: f64,
    /// Highest allowed source frequency, inclusive (default: all below Nyquist).
    #[arg(long)]
    pub cutoff_hz: Option<f64>,
    /// Predict H2 through this order (2–32), independent of the source cutoff.
    #[arg(long, default_value_t = 8)]
    pub max_order: usize,
}

impl Foldback {
    pub(crate) fn source(self, grid: &Grid) -> Result<Source, Diagnostic> {
        let peak = lines::level(self.level_dbfs_peak)?;
        let carrier = lines::carrier(grid, self.frequency_hz)?;
        let nyquist = f64::from(grid.sample_rate_hz) / 2.;
        if let Some(cutoff) = self.cutoff_hz
            && !(self.frequency_hz..nyquist).contains(&cutoff)
        {
            return Err(Diagnostic::invalid(
                "invalid_band",
                "expected frequency-hz ≤ cutoff-hz < Nyquist",
            ));
        }
        if !(2..=32).contains(&self.max_order) {
            return Err(Diagnostic::invalid(
                "invalid_order",
                "expected max-order from 2 through 32",
            ));
        }
        let tones = (carrier..grid.fft_length / 2)
            .step_by(carrier)
            .take_while(|&bin| grid.frequency_hz(bin) <= self.cutoff_hz.unwrap_or(nyquist))
            .filter_map(|bin| {
                let order = bin / carrier;
                let weight = 1. / order as f64;
                let (peak, phase) = match self.waveform {
                    Waveform::Sine if order == 1 => (1., 0.),
                    Waveform::Sawtooth => (weight, 0.),
                    Waveform::Square if order % 2 == 1 => (weight, 0.),
                    Waveform::Triangle if order % 2 == 1 => {
                        (weight * weight, if order % 4 == 1 { 0. } else { 180. })
                    }
                    _ => return None,
                };
                Some((bin, peak, phase))
            });
        Ok(Source::new(grid, tones, Some(peak)))
    }

    pub(crate) fn analyze(self, grid: &Grid, source: &Source, spectrum: &Spectrum) -> Capture {
        let n = grid.fft_length;
        let carrier = source.components[0].bin;
        let mut predictions = BTreeMap::<usize, Vec<usize>>::new();
        for order in 2..=self.max_order {
            predictions
                .entry(lines::fold(order * carrier, n))
                .or_default()
                .push(order);
        }
        let above_floor = |db: Option<f64>| db.filter(|&v| v >= FLOOR_DBFS_PEAK);
        let outputs = spectrum
            .outputs
            .iter()
            .map(|output| {
                let mut result = Output {
                    channel: output.channel,
                    lines: Vec::new(),
                    unclassified_rms_dbfs: None,
                };
                let Some(trace) = &output.spectrum else {
                    return result;
                };
                let mut residual = 0.;
                let mut components = source.components.iter().peekable();
                for (x, y) in spectrum.input.bins.iter().zip(&trace.bins) {
                    let bin = x.bin;
                    let source_order = components.next_if(|c| c.bin == bin).map(|_| bin / carrier);
                    let input_dbfs_peak = above_floor(x.peak_dbfs);
                    let dbfs_peak = above_floor(y.peak_dbfs);
                    let orders = predictions.get(&bin).map_or(&[][..], Vec::as_slice);
                    let existing = source_order.is_some() || input_dbfs_peak.is_some();
                    let class = match orders {
                        [] if !existing => {
                            // Retain even sub-floor power in the residual. One-sided
                            // density already accounts for DC and Nyquist weights.
                            if let Some(db) = y.density_dbfs_per_hz {
                                residual += 10_f64.powf(db / 10.) * grid.bin_spacing_hz;
                            }
                            if dbfs_peak.is_none() {
                                continue;
                            }
                            Class::Unclassified
                        }
                        [] => Class::Source,
                        [order] if Some(*order) == source_order => Class::Source,
                        [_] if existing => Class::Collision,
                        [order] if order * carrier > n / 2 => Class::PossibleAlias,
                        [_] => Class::Harmonic,
                        _ => Class::Collision,
                    };
                    result.lines.push(Line {
                        bin,
                        frequency_hz: x.frequency_hz,
                        class,
                        source_order,
                        orders: orders.to_vec(),
                        input_dbfs_peak,
                        dbfs_peak,
                    });
                }
                result.unclassified_rms_dbfs = above_floor(Some(10. * residual.log10()));
                result
            })
            .collect();
        Capture { outputs }
    }
}

#[derive(Debug, Serialize)]
pub struct Capture {
    pub outputs: Vec<Output>,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub channel: &'static str,
    pub lines: Vec<Line>,
    pub unclassified_rms_dbfs: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct Line {
    pub bin: usize,
    pub frequency_hz: f64,
    pub class: Class,
    pub source_order: Option<usize>,
    pub orders: Vec<usize>,
    pub input_dbfs_peak: Option<f64>,
    pub dbfs_peak: Option<f64>,
}

impl Line {
    pub(crate) fn other_orders(&self) -> impl Iterator<Item = usize> + '_ {
        self.orders
            .iter()
            .copied()
            .filter(|&order| Some(order) != self.source_order)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    Source,
    Harmonic,
    PossibleAlias,
    Collision,
    Unclassified,
}

impl Capture {
    pub fn print(&self) {
        println!(
            "  Frequency matches only; not proof of origin. Input → output dBFS peak (— below {FLOOR_DBFS_PEAK})."
        );
        let db = |v: Option<f64>| v.map_or_else(|| "—".into(), |db| format!("{db:.4}"));
        for output in &self.outputs {
            if output.lines.is_empty() {
                continue;
            }
            println!(
                "  {}: unclassified {} dBFS RMS",
                output.channel,
                db(output.unclassified_rms_dbfs)
            );
            for l in &output.lines {
                let class = match l.class {
                    Class::Source => "source",
                    Class::Harmonic => "harmonic",
                    Class::PossibleAlias => "possible alias",
                    Class::Collision => "collision",
                    Class::Unclassified => "unclassified",
                };
                print!("    {} Hz {class}", l.frequency_hz);
                if let Some(order) = l.source_order {
                    if l.class == Class::Collision {
                        print!(" with source");
                    }
                    print!(" H{order}");
                }
                for order in l.other_orders() {
                    print!(" H{order}");
                }
                println!(": {} → {}", db(l.input_dbfs_peak), db(l.dbfs_peak));
            }
        }
    }
}
