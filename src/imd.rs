//! Selected two-tone products, not standards-compliance measurements. Look
//! for competing folds of *all* second- and third-order lines, even those
//! omitted from the preset's numerator.

use crate::curve::FLOOR_DBFS_PEAK;
use crate::host::Diagnostic;
use crate::lines::{self, Source};
use crate::signal::amplitude;
use crate::spectrum::{Grid, Spectrum, Trace};
use clap::{Args, ValueEnum};
use serde::Serialize;
use std::fmt;

#[derive(Clone, Copy, Debug, Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Preset {
    /// 60 + 7000 Hz, 4:1. B±A and B±2A relative to output B.
    Smpte,
    /// 19000 + 20000 Hz, 1:1. B−A, 2A−B and 2B−A relative to RSS of output A and B.
    Ccif,
}

#[derive(Clone, Copy, Debug, Serialize, Args)]
pub struct Imd {
    #[arg(long, value_enum, default_value_t = Preset::Smpte)]
    pub preset: Preset,
    /// Lower tone A in dBFS peak (−100 to 0). A+B peak amplitudes must sum to ≤1.
    #[arg(long, allow_hyphen_values = true, default_value_t = -12.)]
    pub level_dbfs_peak: f64,
    /// Starting sine phase for A in degrees (−360 to 360).
    #[arg(long, allow_hyphen_values = true, default_value_t = 0.)]
    pub phase_a_deg: f64,
    /// Starting sine phase for B in degrees (−360 to 360).
    #[arg(long, allow_hyphen_values = true, default_value_t = 0.)]
    pub phase_b_deg: f64,
}

struct Selection {
    a: usize,
    b: usize,
    ratio: f64,
    products: &'static [(&'static str, usize)],
    reference: &'static str,
}

impl fmt::Display for Preset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Smpte => "SMPTE",
            Self::Ccif => "CCIF",
        })
    }
}

impl Preset {
    fn selection(self) -> Selection {
        match self {
            Self::Smpte => Selection {
                a: 60,
                b: 7000,
                ratio: 4.,
                reference: "output_b",
                products: &[("B-A", 6940), ("B+A", 7060), ("B-2A", 6880), ("B+2A", 7120)],
            },
            Self::Ccif => Selection {
                a: 19000,
                b: 20000,
                ratio: 1.,
                reference: "rss_output_a_b",
                products: &[("B-A", 1000), ("2A-B", 18000), ("2B-A", 21000)],
            },
        }
    }
}

impl Selection {
    fn candidates(&self, rate: u32) -> [usize; 12] {
        let (a, b) = (self.a, self.b);
        [
            a,
            b,
            2 * a,
            2 * b,
            b - a,
            b + a,
            3 * a,
            3 * b,
            (2 * a).abs_diff(b),
            2 * a + b,
            2 * b - a,
            2 * b + a,
        ]
        .map(|hz| lines::fold(hz, rate as usize))
    }
}

impl Imd {
    pub(crate) fn source(self, grid: &Grid) -> Result<Source, Diagnostic> {
        let preset = self.preset.selection();
        let a = lines::level(self.level_dbfs_peak)?;
        let b = a / preset.ratio;
        if a + b > 1. {
            return Err(Diagnostic::invalid(
                "invalid_level",
                "sum of tone peaks exceeds full scale; reduce --level-dbfs-peak",
            ));
        }
        if [self.phase_a_deg, self.phase_b_deg]
            .iter()
            .any(|p| !(-360.0..=360.).contains(p))
        {
            return Err(Diagnostic::invalid(
                "invalid_phase",
                "expected phases from −360 to 360 degrees",
            ));
        }
        let candidates = preset.candidates(grid.sample_rate_hz);
        for hz in [preset.a, preset.b]
            .into_iter()
            .chain(preset.products.iter().map(|&(_, hz)| hz))
        {
            if 2 * hz >= grid.sample_rate_hz as usize {
                return Err(Diagnostic::invalid(
                    "invalid_rate",
                    format!("{hz} Hz must be below Nyquist"),
                ));
            }
            // Need a free neighbor on each side for the contrast check.
            // Exact collisions are reported as such, not assigned to either line.
            if candidates
                .iter()
                .any(|&other| other != hz && (other.abs_diff(hz) as f64) <= grid.bin_spacing_hz)
            {
                return Err(Diagnostic::invalid(
                    "unresolved_window",
                    "increase --measure-ms to separate the two-tone lines",
                ));
            }
        }
        Ok(Source::new(
            grid,
            [
                (lines::carrier(grid, preset.a as f64)?, a, self.phase_a_deg),
                (lines::carrier(grid, preset.b as f64)?, b, self.phase_b_deg),
            ],
            None,
        ))
    }
}

#[derive(Debug, Serialize)]
pub struct Capture {
    pub reference: &'static str,
    aggregation: &'static str,
    pub outputs: Vec<Output>,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub channel: &'static str,
    pub reference_dbfs_peak: Option<f64>,
    pub reference_status: Status,
    pub products: Vec<Product>,
    pub aggregate_percent: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct Product {
    pub label: &'static str,
    pub frequency_hz: f64,
    pub status: Status,
    pub dbfs_peak: Option<f64>,
    pub dbc: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Resolved,
    BelowFloor,
    Unresolved,
    Collision,
    InvalidAudio,
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Resolved => "resolved",
            Self::BelowFloor => "below floor",
            Self::Unresolved => "unresolved",
            Self::Collision => "collision",
            Self::InvalidAudio => "invalid audio",
        })
    }
}

impl Preset {
    pub(crate) fn analyze(self, grid: &Grid, spectrum: &Spectrum) -> Capture {
        let preset = self.selection();
        let candidates = preset.candidates(grid.sample_rate_hz);
        let line = |trace: &Trace, hz: usize| -> Result<f64, Status> {
            if candidates.iter().filter(|&&k| k == hz).count() > 1 {
                return Err(Status::Collision);
            }
            let bin = grid.exact_bin(hz as f64).unwrap();
            let peak = trace.bins[bin]
                .peak_dbfs
                .filter(|&v| v >= FLOOR_DBFS_PEAK)
                .ok_or(Status::BelowFloor)?;
            // As for distortion, require 4× both adjacent magnitudes.
            for k in [bin - 1, bin + 1] {
                if trace.bins[k]
                    .peak_dbfs
                    .is_some_and(|neighbor| peak - neighbor < 20. * 4_f64.log10())
                {
                    return Err(Status::Unresolved);
                }
            }
            Ok(peak)
        };
        let outputs = spectrum
            .outputs
            .iter()
            .map(|output| {
                let mut result = Output {
                    channel: output.channel,
                    reference_dbfs_peak: None,
                    reference_status: Status::InvalidAudio,
                    products: Vec::new(),
                    aggregate_percent: None,
                };
                let Some(trace) = &output.spectrum else {
                    return result;
                };
                let reference = line(trace, preset.b).and_then(|b| match self {
                    Self::Smpte => Ok(b),
                    Self::Ccif => Ok(20.
                        * amplitude(line(trace, preset.a)?)
                            .hypot(amplitude(b))
                            .log10()),
                });
                result.reference_dbfs_peak = reference.ok();
                result.reference_status = reference.err().unwrap_or(Status::Resolved);
                let mut power = 0.;
                for &(label, hz) in preset.products {
                    let reading = line(trace, hz);
                    let dbc = reading.ok().zip(reference.ok()).map(|(p, r)| p - r);
                    if let Some(db) = dbc {
                        power += amplitude(db).powi(2);
                    }
                    result.products.push(Product {
                        label,
                        frequency_hz: hz as f64,
                        status: reading.err().unwrap_or(Status::Resolved),
                        dbfs_peak: reading.ok(),
                        dbc,
                    });
                }
                if power > 0. && !result.ambiguous() {
                    result.aggregate_percent = Some(100. * power.sqrt());
                }
                result
            })
            .collect();
        Capture {
            reference: preset.reference,
            aggregation: "rss_resolved_products_percent",
            outputs,
        }
    }
}

impl Output {
    pub(crate) fn ambiguous(&self) -> bool {
        !matches!(
            self.reference_status,
            Status::Resolved | Status::InvalidAudio
        ) || self
            .products
            .iter()
            .any(|p| matches!(p.status, Status::Collision | Status::Unresolved))
    }
}

impl Capture {
    pub fn print(&self) {
        println!(
            "  Reference: {}. Aggregate: RSS of resolved products / reference (%). Floor {FLOOR_DBFS_PEAK} dBFS peak.",
            self.reference
        );
        for o in &self.outputs {
            print!("  {}: reference {}", o.channel, o.reference_status);
            if let Some(db) = o.reference_dbfs_peak {
                print!(" {db:.4} dBFS peak");
            }
            match o.aggregate_percent {
                Some(percent) if percent < 1e-6 => println!(", aggregate {percent:.6e}%"),
                Some(percent) => println!(", aggregate {percent:.6}%"),
                None => println!(", aggregate unavailable"),
            }
            for p in &o.products {
                print!("    {} {} Hz: {}", p.label, p.frequency_hz, p.status);
                if let Some(db) = p.dbfs_peak {
                    print!(" {db:.4} dBFS peak");
                }
                if let Some(db) = p.dbc {
                    print!(" {db:.4} dBc");
                }
                println!();
            }
        }
    }
}
