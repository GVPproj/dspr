//! Compare rectangular pulse-window magnitudes in input time. The plan, not
//! either capture, defines the denominator and every eligible coordinate.
mod plot;
use crate::delay::Side;
use crate::host::Diagnostic;
use crate::motion::{Capture, Coverage, ReturnGate, SignedReturn, Status};
use crate::probe::{Analysis, Plan, Probe};
use crate::trajectory::Channel;
use clap::Args;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Metric {
    Peak,
    Spectrum,
}

#[derive(Args, Clone, Copy)]
#[group(skip)]
pub(super) struct Options {
    /// Compare dominant pulse lags or local gain spectra. Spectrum ignores path resolution.
    #[arg(long, value_enum, default_value = "peak")]
    pub metric: Metric,
    #[command(flatten)]
    pub band: Band,
}

impl Options {
    pub fn select(self, signed: bool) -> Result<Option<Band>, Diagnostic> {
        let band = self.band;
        match self.metric {
            Metric::Spectrum if signed => Err(Diagnostic::invalid(
                "invalid_metric",
                "signed lag gates compare returns, not spectra; remove --metric spectrum",
            )),
            Metric::Spectrum => Ok(Some(band)),
            Metric::Peak
                if band.output.is_some()
                    || band.band_from_hz.is_some()
                    || band.band_to_hz.is_some() =>
            {
                Err(Diagnostic::invalid(
                    "invalid_metric",
                    "--output and band bounds require --metric spectrum",
                ))
            }
            Metric::Peak => Ok(None),
        }
    }
}

#[derive(Args, Clone, Copy, Debug, Default)]
#[group(skip)]
pub struct Band {
    /// Output to score for spectrum (default: all). Retain every output on both sides.
    #[arg(long, value_enum)]
    pub output: Option<Channel>,
    /// First included bin center in Hz or lower bound (spectrum only, default: DC).
    #[arg(long)]
    pub band_from_hz: Option<f64>,
    /// Include bin centers through this frequency in Hz (spectrum only, default: Nyquist).
    #[arg(long)]
    pub band_to_hz: Option<f64>,
}

// Borrow live gains; deserialize only the same projection for saved observations.
#[derive(Deserialize)]
pub(super) struct Evidence<G = Vec<Option<f64>>> {
    pub input: Option<Side>,
    pub return_gate: Option<ReturnGate>,
    pub window_frames: usize,
    pub hop_frames: usize,
    pub removed_frames: usize,
    pub bin_hz: f64,
    pub excited_band_hz: [f64; 2],
    pub outputs: Vec<Output<G>>,
}

#[derive(Deserialize)]
pub(super) struct Output<G> {
    pub channel: String,
    #[serde(default)]
    pub compact: bool,
    pub coverage: Option<Coverage>,
    pub rows: Vec<Row<G>>,
}

#[derive(Deserialize)]
pub(super) struct Row<G> {
    pub frame: usize,
    pub status: Status,
    pub signed_return: Option<Box<SignedReturn>>,
    pub gain_db: G,
}

impl<'a> From<&'a Capture> for Evidence<&'a [Option<f64>]> {
    fn from(c: &'a Capture) -> Self {
        Self {
            input: c.input,
            return_gate: c.return_gate,
            window_frames: c.window_frames,
            hop_frames: c.hop_frames,
            removed_frames: c.removed_frames,
            bin_hz: c.bin_hz,
            excited_band_hz: c.excited_band_hz,
            outputs: c
                .outputs
                .iter()
                .map(|o| Output {
                    channel: o.channel.into(),
                    compact: o.compact,
                    coverage: o.coverage.clone(),
                    rows: o
                        .rows
                        .iter()
                        .map(|r| Row {
                            frame: r.frame,
                            status: r.status,
                            signed_return: r.signed_return.clone(),
                            gain_db: r.gain_db.as_slice(),
                        })
                        .collect(),
                })
                .collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Summary {
    pub version: u8,
    pub input: &'static str,
    pub weighting: &'static str,
    pub unit: &'static str,
    pub window_frames: usize,
    pub bin_hz: f64,
    pub band_hz: [f64; 2],
    pub first_bin: usize,
    pub last_bin: usize,
    pub outputs: Vec<Score>,
}

#[derive(Debug, Serialize)]
pub struct Score {
    pub channel: &'static str,
    pub planned: usize,
    pub matched: usize,
    pub coverage_ok: bool,
    pub matched_windows: usize,
    pub full_windows: usize,
    pub reference: Support,
    pub candidate: Support,
    pub errors: Option<Errors>,
    pub windows: Vec<Window>,
}

#[derive(Debug, Default, Serialize)]
pub struct Support {
    pub floor_hits: usize,
    pub exclusions: BTreeMap<&'static str, usize>,
}

#[derive(Debug, Serialize)]
pub struct Window {
    pub frame: usize,
    pub matched: usize,
    pub rms_db: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct Errors {
    pub rms_db: f64,
    pub median_abs_db: f64,
    pub p95_abs_db: f64,
    pub worst_abs_db: f64,
    pub worst: Cell,
}

#[derive(Debug, Serialize)]
pub struct Cell {
    pub frame: usize,
    pub bin: usize,
    pub frequency_hz: f64,
    pub reference_db: f64,
    pub candidate_db: f64,
    pub delta_db: f64,
}

/// Complete windows on all channels of both builds, regardless of selection.
pub(crate) fn retained_gains(plan: &Plan) -> usize {
    let Probe::Motion(pulse) = plan.probe else {
        unreachable!("validated motion plan")
    };
    retained_rows(plan, pulse.window_frames) * (pulse.window_frames / 2 + 1)
}

fn retained_rows(plan: &Plan, n: usize) -> usize {
    2 * plan.settings.layout.channels().len() * (plan.measurement.len() / n)
}

impl Band {
    fn channel(self) -> Option<&'static str> {
        self.output.map(|ch| match ch {
            Channel::Mono => "mono",
            Channel::Left => "left",
            Channel::Right => "right",
        })
    }

    pub(super) fn prepare(self, plan: &Plan) -> Result<Summary, Diagnostic> {
        let Probe::Motion(pulse) = plan.probe else {
            return Err(mismatch("expected motion pulses"));
        };
        pulse.validate(plan.measurement.len())?;
        let n = pulse.window_frames;
        let settings = plan.settings;
        let channels = settings.layout.channels();
        if self.channel().is_some_and(|name| !channels.contains(&name)) {
            return Err(Diagnostic::invalid(
                "invalid_layout",
                "--output channel does not exist in this layout",
            ));
        }
        // All outputs and both sides retain full matrices regardless of the
        // band. Bound FFT work and report rows before preparing either render.
        // The artifact raster is independently capped per selected output.
        if retained_rows(plan, n) > 8192 || retained_gains(plan) > 2_000_000 {
            return Err(Diagnostic::invalid(
                "spectrum_budget",
                "motion spectrum exceeds 8192 pulse rows or 2000000 stored gains across both sides; shorten --measure-ms (selecting a band or output does not shrink captures)",
            ));
        }
        let rate = f64::from(settings.sample_rate_hz);
        let low = self.band_from_hz.unwrap_or(0.);
        let high = self.band_to_hz.unwrap_or(rate / 2.);
        let invalid = || {
            Diagnostic::invalid(
                "invalid_band",
                "choose 0 ≤ --band-from-hz ≤ --band-to-hz ≤ Nyquist including at least one FFT bin",
            )
        };
        if !(0. <= low && low <= high && high <= rate / 2.) {
            return Err(invalid());
        }
        // Compare centers directly, including Nyquist for non-power-of-two FFTs.
        let mut bins =
            (0..=n / 2).filter(|&k| (low..=high).contains(&(rate * k as f64 / n as f64)));
        let first_bin = bins.next().ok_or_else(invalid)?;
        let last_bin = bins.next_back().unwrap_or(first_bin);
        Ok(Summary {
            version: 1,
            input: plan.motion_input().map_or("shared", Side::name),
            weighting: "equal_matched_cells",
            unit: "dB",
            window_frames: n,
            bin_hz: rate / n as f64,
            band_hz: [low, high],
            first_bin,
            last_bin,
            outputs: vec![],
        })
    }
}

impl Summary {
    pub fn print(&self) {
        println!(
            "Motion spectrum · candidate − reference · {}–{} Hz · bins {}–{} inclusive ({:.6} Hz/bin)",
            self.band_hz[0], self.band_hz[1], self.first_bin, self.last_bin, self.bin_hz
        );
        for out in &self.outputs {
            println!(
                "{} → {}: {}/{} matched cells · {}/{} windows with matches, {} full",
                self.input,
                out.channel,
                out.matched,
                out.planned,
                out.matched_windows,
                out.windows.len(),
                out.full_windows
            );
            for (name, support) in [("reference", &out.reference), ("candidate", &out.candidate)] {
                if support.floor_hits > 0 {
                    println!("  {name}: {} at −120 dB floor", support.floor_hits);
                }
                for (reason, count) in &support.exclusions {
                    println!("  {name}: {count} unavailable ({reason})");
                }
            }
            if let Some(e) = &out.errors {
                println!(
                    "  error (dB): RMS {:.6} · absolute median {:.6} · p95 {:.6} · worst {:.6}",
                    e.rms_db, e.median_abs_db, e.p95_abs_db, e.worst_abs_db
                );
                let w = &e.worst;
                println!(
                    "  worst at frame {}, bin {} ({:.6} Hz): reference {:.6} · candidate {:.6} · Δ {:+.6} dB",
                    w.frame, w.bin, w.frequency_hz, w.reference_db, w.candidate_db, w.delta_db
                );
            }
        }
    }

    pub fn error(&self) -> Option<Diagnostic> {
        let failed = self.outputs.iter().find(|o| !o.coverage_ok)?;
        Some(Diagnostic::invalid(
            "low_coverage",
            format!(
                "{} → {}: matched {}/{} spectral cells; require at least one and 95% on each selected output",
                self.input, failed.channel, failed.matched, failed.planned
            ),
        ))
    }
}

/// Compare two analyses of the same planned stimulus. The caller verifies
/// sample fingerprints, compensated windows and control readbacks first.
pub fn compare(plan: &Plan, band: Band, a: &Analysis, b: &Analysis) -> Result<Summary, Diagnostic> {
    fn capture(side: &Analysis) -> Result<Evidence<&[Option<f64>]>, Diagnostic> {
        if side.first_non_finite.is_some() || side.channels.iter().any(|c| c.non_finite_count != 0)
        {
            return Err(Diagnostic {
                kind: "invalid_audio",
                message: "non-finite motion output".into(),
                exit: 1,
            });
        }
        side.motion
            .as_ref()
            .map(Evidence::from)
            .ok_or_else(|| mismatch("missing motion capture"))
    }
    score(plan, band, &capture(a)?, &capture(b)?)
}

type Reading<'a> = (Status, &'a [Option<f64>]);

impl<G: AsRef<[Option<f64>]>> Output<G> {
    pub(super) fn full_rows(&self) -> Result<&[Row<G>], Diagnostic> {
        if self.compact {
            return Err(mismatch(
                "compact motion output lacks pulse evidence; measure again without --compact",
            ));
        }
        Ok(&self.rows)
    }

    fn index(
        &self,
        frames: &[usize],
        n: usize,
    ) -> Result<BTreeMap<usize, Reading<'_>>, Diagnostic> {
        let mut index = BTreeMap::new();
        for row in self.full_rows()? {
            let gains = row.gain_db.as_ref();
            if frames.binary_search(&row.frame).is_err()
                || index.insert(row.frame, (row.status, gains)).is_some()
            {
                return Err(mismatch("duplicate or unplanned pulse frame"));
            }
            let expected = if row.status == Status::Ok {
                n / 2 + 1
            } else {
                0
            };
            if gains.len() != expected {
                return Err(mismatch(
                    "motion gain_db length does not match FFT or row status",
                ));
            }
        }
        Ok(index)
    }
}

impl Support {
    fn gain(&mut self, row: Option<&Reading>, bin: usize) -> Option<f64> {
        let reason = match row {
            None => "missing_row",
            Some((Status::WeakInput, _)) => "weak_input",
            Some((Status::Silent, _)) => "silent",
            Some((Status::Overlap, _)) => "overlap",
            Some((Status::Ok, gains)) => match gains[bin] {
                None => "missing_gain",
                Some(v) if !v.is_finite() => "non_finite_gain",
                Some(v) => {
                    self.floor_hits += usize::from(v == -120.);
                    return Some(v);
                }
            },
        };
        *self.exclusions.entry(reason).or_default() += 1;
        None
    }
}

fn mismatch(message: &str) -> Diagnostic {
    Diagnostic::invalid("incompatible_observations", message)
}

pub(super) fn score<G: AsRef<[Option<f64>]>>(
    plan: &Plan,
    band: Band,
    a: &Evidence<G>,
    b: &Evidence<G>,
) -> Result<Summary, Diagnostic> {
    let mut summary = band.prepare(plan)?;
    let Summary {
        window_frames: n,
        first_bin,
        last_bin,
        bin_hz,
        ..
    } = summary;
    let Probe::Motion(pulse) = plan.probe else {
        unreachable!()
    };
    let channels = plan.settings.layout.channels();
    for side in [a, b] {
        if side.input != plan.motion_input() || side.outputs.len() != channels.len() {
            return Err(mismatch("motion input or output layout mismatch"));
        }
        if side.window_frames != n
            || side.hop_frames != n
            || side.bin_hz != bin_hz
            || side.excited_band_hz != [0., f64::from(plan.settings.sample_rate_hz) / 2.]
        {
            return Err(mismatch("incompatible motion FFT, hop or frequency grid"));
        }
        if side.removed_frames > 2_880_000 {
            return Err(mismatch("invalid removed_frames"));
        }
    }
    let frames: Vec<_> = (0..plan.measurement.len() / n)
        .map(|i| plan.measurement.start + i * n + pulse.pulse_offset(i))
        .collect();
    for &channel in channels {
        let index = |side: &Evidence<G>| {
            side.outputs
                .iter()
                .position(|o| o.channel == channel)
                .ok_or_else(|| mismatch("missing output channel"))
        };
        let left = a.outputs[index(a)?].index(&frames, n)?;
        let right = b.outputs[index(b)?].index(&frames, n)?;
        if band.channel().is_some_and(|name| name != channel) {
            continue;
        }
        let mut reference = Support::default();
        let mut candidate = Support::default();
        let mut sum = 0.;
        let mut abs = vec![];
        let mut worst: Option<Cell> = None;
        let mut windows = Vec::with_capacity(frames.len());
        for &frame in &frames {
            let mut squared = 0.;
            let before = abs.len();
            let (l, r) = (left.get(&frame), right.get(&frame));
            for bin in first_bin..=last_bin {
                let pair = (reference.gain(l, bin), candidate.gain(r, bin));
                if let (Some(reference_db), Some(candidate_db)) = pair {
                    let delta_db = candidate_db - reference_db;
                    abs.push(delta_db.abs());
                    squared += delta_db * delta_db;
                    // Strictly greater keeps the earliest frame, then lowest bin.
                    if worst
                        .as_ref()
                        .is_none_or(|w| delta_db.abs() > w.delta_db.abs())
                    {
                        worst = Some(Cell {
                            frame,
                            bin,
                            frequency_hz: bin as f64 * bin_hz,
                            reference_db,
                            candidate_db,
                            delta_db,
                        });
                    }
                }
            }
            let matched = abs.len() - before;
            windows.push(Window {
                frame,
                matched,
                rms_db: (matched > 0).then(|| (squared / matched as f64).sqrt()),
            });
            sum += squared;
        }
        abs.sort_unstable_by(f64::total_cmp);
        let matched = abs.len();
        let width = last_bin + 1 - first_bin;
        let planned = frames.len() * width;
        summary.outputs.push(Score {
            channel,
            planned,
            matched,
            reference,
            candidate,
            coverage_ok: matched > 0 && 100 * matched >= 95 * planned,
            matched_windows: windows.iter().filter(|w| w.matched > 0).count(),
            full_windows: windows.iter().filter(|w| w.matched == width).count(),
            windows,
            errors: worst.map(|worst| Errors {
                rms_db: (sum / matched as f64).sqrt(),
                median_abs_db: (abs[(matched - 1) / 2] + abs[matched / 2]) / 2.,
                p95_abs_db: abs[(95 * matched).div_ceil(100) - 1],
                worst_abs_db: worst.delta_db.abs(),
                worst,
            }),
        });
    }
    Ok(summary)
}
