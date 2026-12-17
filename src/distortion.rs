//! Coherent stepped sines. A measurement is exactly one rectangular FFT:
//! the carrier and its multiples have orthogonal sine/cosine pairs, except
//! at DC and Nyquist. Never round a carrier onto a neighboring bin.

use crate::curve::FLOOR_DBFS_PEAK;
use crate::host::Diagnostic;
use crate::probe::{Plan, Probe};
use crate::spectrum::{Grid, Options, Transform, Window};
use serde::Serialize;

const MAX_ORDER: usize = 32;
// A rectangular FFT spreads an off-bin spur across nearby bins. Require
// the candidate to stand at least 12.04 dB above both immediate neighbors.
const LINE_CONTRAST: f64 = 4.;

#[derive(Debug, Serialize)]
pub struct AnalysisPlan {
    pub grid: Grid,
    pub carrier_bin: usize,
    pub max_order: usize,
    pub last_order: usize,
    pub floor_dbfs_peak: f64,
    reference: &'static str,
    leakage_policy: &'static str,
    residual_method: &'static str,
    effective_band_hz: [f64; 2],
}

#[derive(Debug, Serialize)]
pub struct Harmonic {
    pub order: usize,
    pub frequency_hz: f64,
    pub dbfs_peak: Option<f64>,
    pub dbc: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub channel: &'static str,
    pub fundamental_dbfs_peak: Option<f64>,
    pub harmonics: Vec<Harmonic>,
    pub thd_percent: Option<f64>,
    pub thdn_percent: Option<f64>,
}

impl AnalysisPlan {
    pub(crate) fn new(
        tone: &Plan,
        band_from_hz: f64,
        band_to_hz: Option<f64>,
        max_order: usize,
    ) -> Result<Self, Diagnostic> {
        let Probe::Tone { frequency_hz, .. } = tone.probe else {
            unreachable!("distortion requires a tone")
        };
        if !(2..=MAX_ORDER).contains(&max_order) {
            return Err(Diagnostic::invalid(
                "invalid_order",
                "expected max-order from 2 through 32",
            ));
        }
        let n = tone.measurement.len();
        let grid = Options {
            fft_length: n,
            window: Window::Rectangular,
            overlap_frames: 0,
            band_from_hz,
            band_to_hz,
        }
        .grid(tone.settings.sample_rate_hz, tone.measurement.clone())?;
        let carrier_bin = grid.exact_bin(frequency_hz).ok_or_else(|| {
            Diagnostic::invalid(
                "invalid_carrier",
                format!(
                    "{frequency_hz} Hz must be an exact in-band FFT center ({} Hz spacing); adjust --frequency-hz or --measure-ms",
                    grid.bin_spacing_hz
                ),
            )
        })?;
        let last_order = max_order.min((grid.bins.end - 1).min(n / 2 - 1) / carrier_bin);
        if last_order < 2 {
            return Err(Diagnostic::invalid(
                "invalid_band",
                "band must resolve at least H2 strictly below Nyquist",
            ));
        }
        // The reporting cap cannot prevent the effect from producing higher
        // orders. Check all supported products against H1 and each measured line.
        for order in last_order + 1..=MAX_ORDER {
            let bin = order * carrier_bin % n;
            let folded = bin.min(n - bin);
            if folded > 0
                && folded.is_multiple_of(carrier_bin)
                && folded / carrier_bin <= last_order
            {
                return Err(Diagnostic::invalid(
                    "overlapping_orders",
                    format!(
                        "H{order} folds onto H{}; change the carrier or sample rate",
                        folded / carrier_bin
                    ),
                ));
            }
        }
        Ok(Self {
            effective_band_hz: [
                grid.frequency_hz(grid.bins.start.max(1)),
                grid.frequency_hz(grid.bins.end - 1),
            ],
            residual_method: "in_band_rms_excluding_dc_and_carrier_bin",
            grid,
            carrier_bin,
            max_order,
            last_order,
            floor_dbfs_peak: FLOOR_DBFS_PEAK,
            reference: "output_fundamental",
            leakage_policy: "coherent_4x_neighbors_foldback_through_h32",
        })
    }

    pub(crate) fn print(&self, outputs: &[Output]) {
        let [lo, hi] = self.effective_band_hz;
        println!(
            "  Coherent rectangular FFT, {} frames, {lo}–{hi} Hz, H2–H{} (max H{}; exclude Nyquist and higher), floor {} dBFS peak",
            self.grid.fft_length, self.last_order, self.max_order, self.floor_dbfs_peak
        );
        println!(
            "  Reference: output fundamental. H1 and harmonics must be ≥{LINE_CONTRAST}× both adjacent bins. THD: resolved lines; THD+N: band RMS excluding DC and carrier."
        );
        let show = |value: Option<f64>, unit: &str| match value {
            None => "unavailable".to_owned(),
            Some(v) if v != 0. && v.abs() < 1e-6 => format!("{v:.6e} {unit}"),
            Some(v) => format!("{v:.6} {unit}"),
        };
        for o in outputs {
            println!(
                "  {}: fundamental {}  THD {}  THD+N {}",
                o.channel,
                show(o.fundamental_dbfs_peak, "dBFS peak"),
                show(o.thd_percent, "%"),
                show(o.thdn_percent, "%")
            );
            for h in &o.harmonics {
                print!("    H{} {} Hz: ", h.order, h.frequency_hz);
                if let Some(peak) = h.dbfs_peak {
                    println!("{peak:.6} dBFS peak  {}", show(h.dbc, "dBc"));
                } else {
                    println!("unresolved or below floor");
                }
            }
        }
    }

    pub(crate) fn analyze<'a>(
        &self,
        outputs: impl Iterator<Item = (&'static str, Option<&'a [f32]>)>,
    ) -> Vec<Output> {
        let mut transform = Transform::new(&self.grid);
        outputs
            .map(|(channel, samples)| {
                let mut output = Output {
                    channel,
                    fundamental_dbfs_peak: None,
                    harmonics: Vec::new(),
                    thd_percent: None,
                    thdn_percent: None,
                };
                let Some(samples) = samples else {
                    return output;
                };
                let bins = transform.segment(samples);
                let scale = 2. / samples.len() as f64;
                let peak = |k: usize| scale * bins[k].norm();
                // Use the full transform, even at a selected band edge.
                // This guard does not remove any power from THD+N.
                let resolved = |bin: usize, amplitude: f64| {
                    let neighbors = peak(bin - 1).max(peak(bin + 1));
                    level(amplitude).filter(|_| amplitude >= LINE_CONTRAST * neighbors)
                };
                let carrier = peak(self.carrier_bin);
                let reference = resolved(self.carrier_bin, carrier);
                let mut harmonics_squared = 0.;
                output.fundamental_dbfs_peak = reference;
                for order in 2..=self.last_order {
                    let bin = order * self.carrier_bin;
                    let amplitude = peak(bin);
                    let dbfs_peak = resolved(bin, amplitude);
                    if dbfs_peak.is_some() {
                        harmonics_squared += amplitude * amplitude;
                    }
                    output.harmonics.push(Harmonic {
                        order,
                        frequency_hz: self.grid.frequency_hz(bin),
                        dbfs_peak,
                        dbc: dbfs_peak
                            .zip(reference)
                            .map(|(line, carrier)| line - carrier),
                    });
                }
                if reference.is_some() {
                    // On this grid deleting the carrier bin is exactly subtracting
                    // its least-squares fit. Parseval in sine-peak² units (2 × RMS²):
                    // Nyquist has no conjugate partner. Do not add THD again.
                    let residual_squared = self
                        .grid
                        .bins
                        .clone()
                        .filter(|&k| k != 0 && k != self.carrier_bin)
                        .map(|k| {
                            let weight = if k == samples.len() / 2 { 0.5 } else { 1. };
                            weight * bins[k].norm_sqr()
                        })
                        .sum::<f64>()
                        * scale.powi(2);
                    let ratio = |squared: f64| {
                        let amplitude = squared.sqrt();
                        level(amplitude).map(|_| 100. * amplitude / carrier)
                    };
                    output.thd_percent = ratio(harmonics_squared);
                    // Roundoff in the two power sums must not put THD+N
                    // below THD or just under the floor for a resolved line.
                    output.thdn_percent = ratio(residual_squared.max(harmonics_squared));
                }
                output
            })
            .collect()
    }
}

fn level(peak: f64) -> Option<f64> {
    let db = 20. * peak.log10();
    (db >= FLOOR_DBFS_PEAK).then_some(db)
}
