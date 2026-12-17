//! Selected two-tone products, not standards-compliance measurements. Look
//! for competing folds of *all* second- and third-order lines, even those
//! omitted from the preset's numerator. Fourth-order overlaps are advisory:
//! a single render can't distinguish multiple sources at one frequency.

use crate::curve::FLOOR_DBFS_PEAK;
use crate::host::Diagnostic;
use crate::lines::{self, Source};
use crate::signal::amplitude;
use crate::spectrum::{Grid, Spectrum, Trace};
use clap::{Args, ValueEnum};
use serde::Serialize;
use std::fmt;

const COLLISION_GUARD_MAX_ORDER: usize = 3;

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
    /// Lower tone A in dBFS peak (−100 to 0). Combined sample peak must be ≤1.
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
    reference_label: &'static str,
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
            Self::Smpte => {
                const A: usize = 60;
                const B: usize = 7000;
                Selection {
                    a: A,
                    b: B,
                    ratio: 4.,
                    reference: "output_b",
                    reference_label: "output B",
                    products: &[
                        ("B-A", B - A),
                        ("B+A", B + A),
                        ("B-2A", B - 2 * A),
                        ("B+2A", B + 2 * A),
                    ],
                }
            }
            Self::Ccif => {
                const A: usize = 19000;
                const B: usize = 20000;
                Selection {
                    a: A,
                    b: B,
                    ratio: 1.,
                    reference: "rss_output_a_b",
                    reference_label: "RSS of output A and B",
                    products: &[("B-A", B - A), ("2A-B", 2 * A - B), ("2B-A", 2 * B - A)],
                }
            }
        }
    }

    pub(crate) fn caption(self) -> String {
        let selection = self.selection();
        format!(
            "{self} · A = {} Hz · B = {} Hz · dBc reference: {}",
            selection.a, selection.b, selection.reference_label
        )
    }
}

impl Selection {
    fn frequencies(&self) -> impl Iterator<Item = usize> {
        [self.a, self.b]
            .into_iter()
            .chain(self.products.iter().map(|&(_, hz)| hz))
    }

    // Include each distinct combination once, before folding. A pure harmonic
    // has no separate difference term. Keep coincident folds for counting.
    fn folded_order(&self, rate: u32, order: usize) -> impl Iterator<Item = usize> {
        (0..=order).flat_map(move |i| {
            let a = i * self.a;
            let b = (order - i) * self.b;
            [Some(a + b), (a != 0 && b != 0).then_some(a.abs_diff(b))]
                .into_iter()
                .flatten()
                .map(move |hz| lines::fold(hz, rate as usize))
        })
    }

    fn candidates(&self, rate: u32) -> Vec<usize> {
        (1..=COLLISION_GUARD_MAX_ORDER)
            .flat_map(|order| self.folded_order(rate, order))
            .collect()
    }
}

impl Imd {
    pub(crate) fn source(self, grid: &Grid) -> Result<Source, Diagnostic> {
        let preset = self.preset.selection();
        let a = lines::level(self.level_dbfs_peak)?;
        let b = a / preset.ratio;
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
        for hz in preset.frequencies() {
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
        let source = Source::new(
            grid,
            [
                (lines::carrier(grid, preset.a as f64)?, a, self.phase_a_deg),
                (lines::carrier(grid, preset.b as f64)?, b, self.phase_b_deg),
            ],
            None,
        );
        if source.exceeds_full_scale() {
            return Err(Diagnostic::invalid(
                "invalid_level",
                "combined sample peak exceeds full scale; reduce --level-dbfs-peak",
            ));
        }
        Ok(source)
    }
}

#[derive(Debug, Serialize)]
pub struct Capture {
    #[serde(skip)]
    pub(crate) preset: Preset,
    pub reference: &'static str,
    aggregation: &'static str,
    pub collision_guard_max_order: usize,
    pub fourth_order_overlaps_hz: Vec<usize>,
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
        let mut fourth_order_overlaps_hz: Vec<_> = preset
            .folded_order(grid.sample_rate_hz, 4)
            .filter(|&hz| preset.frequencies().any(|selected| selected == hz))
            .collect();
        fourth_order_overlaps_hz.sort_unstable();
        fourth_order_overlaps_hz.dedup();
        Capture {
            preset: self,
            collision_guard_max_order: COLLISION_GUARD_MAX_ORDER,
            fourth_order_overlaps_hz,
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
    pub(crate) fn collision_note(&self) -> String {
        let guard = format!(
            "Collision guard through order {}",
            self.collision_guard_max_order
        );
        if self.fourth_order_overlaps_hz.is_empty() {
            return guard;
        }
        let frequencies = self
            .fourth_order_overlaps_hz
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        format!("{guard} · Possible fourth-order overlaps: {frequencies} Hz (not excluded)")
    }

    pub fn print(&self) {
        println!("  {}", self.collision_note());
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
