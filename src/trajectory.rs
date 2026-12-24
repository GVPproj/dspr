//! Local evidence for a delayed copy of a broadband input. Lag is measured
//! at the output window center, in the input timebase after latency removal.

mod correlation;
mod fit;
pub use fit::{Ramp, Reset};

use crate::host::Diagnostic;
use crate::noise::{Color, Noise};
use crate::probe::{self, Layout, Plan, Probe};
use clap::{Args, ValueEnum};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Args, Clone, Debug, Default)]
pub struct Request {
    /// Use the unmodified PCM16 or float32 WAV instead of seeded white noise.
    #[arg(long, conflicts_with = "seed")]
    pub wav: Option<PathBuf>,
    /// Seed for −18 dBFS RMS broadband noise (default 42).
    #[arg(long)]
    pub seed: Option<u64>,
    #[command(flatten)]
    pub options: Options,
}

impl Request {
    pub fn plan(self, settings: probe::Options) -> Result<Plan, Diagnostic> {
        let plan = if let Some(path) = self.wav {
            if self.seed.is_some() {
                return Err(invalid("cannot seed a WAV"));
            }
            Plan::wav(&path, settings)?
        } else {
            let settings = settings.generated();
            Plan::new(
                settings,
                Probe::Noise(Noise {
                    color: Color::White,
                    seed: self.seed.unwrap_or(42),
                    from_hz: 20.,
                    to_hz: 0.48 * f64::from(settings.sample_rate_hz),
                    level_dbfs_rms: -18.,
                }),
            )?
        };
        plan.with_trajectory(self.options)
    }
}

#[derive(Clone, Copy, Debug, ValueEnum, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Mono,
    Left,
    Right,
}

#[derive(Args, Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[group(skip)]
pub struct Options {
    /// Input reference (default first channel). Other generated inputs are silent.
    #[arg(long, value_enum)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<Channel>,
    /// Output to search (default first channel).
    #[arg(long, value_enum)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<Channel>,
    /// Complete output window, 256–8192 frames.
    #[arg(long, default_value_t = Options::default().window_frames)]
    pub window_frames: usize,
    /// Center spacing, 1 frame through one window.
    #[arg(long, default_value_t = Options::default().hop_frames)]
    pub hop_frames: usize,
    /// First lag (≥ −32768). Negative = output leads input after declared
    /// latency removal; positive = trails. Zero is a separate prompt.
    #[arg(long, allow_negative_numbers = true, default_value_t = Options::default().min_lag_frames)]
    pub min_lag_frames: i32,
    /// Last lag (1–32768). Each window needs real input for the entire range.
    #[arg(long, default_value_t = Options::default().max_lag_frames)]
    pub max_lag_frames: usize,
    /// Retain 1–8 competing peaks per window. Does not relax ambiguity checks.
    #[arg(long, default_value_t = Options::default().candidates)]
    pub candidates: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            input: None,
            output: None,
            window_frames: 1024,
            hop_frames: 256,
            min_lag_frames: 1,
            max_lag_frames: 2048,
            candidates: 3,
        }
    }
}

/// Total cost across all trajectory cases; suite reports retain every row.
/// Use a wide counter even where usize is 32 bits.
#[derive(Default)]
pub(crate) struct Budget {
    rows: u64,
    candidates: u64,
    fft_points: u64,
    refinements: u64,
    input_frames: u64,
}

const MAX_PEAKS: usize = 8;

impl Budget {
    pub(crate) fn charge(&mut self, plan: &Plan, options: Options) -> Result<(), Diagnostic> {
        let w = options.window_frames;
        let rows = ((plan.measurement.len() - w) / options.hop_frames + 1) as u64;
        let fft_points = options.seed_fft_len() + options.source_fft_len() * source_count(plan);
        self.rows += rows;
        self.candidates += rows * options.candidates as u64;
        self.fft_points += rows * fft_points as u64;
        self.refinements += rows * options.refinement_work() as u64;
        self.input_frames += plan.measurement.end as u64;
        if self.rows > 16384
            || self.candidates > 49152
            || self.fft_points > 64_000_000
            || self.refinements > 1_000_000_000
            || self.input_frames > 8_000_000
        {
            return Err(invalid(
                "trajectory exceeds search or report budget; increase hop or reduce duration, lag or candidates",
            ));
        }
        Ok(())
    }
}

fn invalid(reason: &str) -> Diagnostic {
    Diagnostic::invalid("invalid_trajectory", reason)
}

// Generated trajectories excite one channel. Every supplied WAV channel
// can offer a competing explanation, including the selected input itself.
fn source_count(plan: &Plan) -> usize {
    if plan.source.is_some() {
        plan.settings.layout.channels().len()
    } else {
        1
    }
}

impl Options {
    pub(crate) fn input_index(self) -> usize {
        usize::from(matches!(self.input, Some(Channel::Right)))
    }
    pub(crate) fn output_index(self) -> usize {
        usize::from(matches!(self.output, Some(Channel::Right)))
    }

    /// Real input required after each window. FFT bin zero compares
    /// against the latest source window; bin `lead` is the prompt.
    fn lead(self) -> usize {
        self.min_lag_frames.min(0).unsigned_abs() as usize
    }

    fn span(self) -> usize {
        self.max_lag_frames + self.lead()
    }

    fn lag_frames(self, bin: f64) -> f64 {
        bin - self.lead() as f64
    }

    fn nearest_bin(self, lag_frames: f64) -> usize {
        (lag_frames.round() + self.lead() as f64) as usize
    }

    pub(crate) fn validate(self, plan: &Plan) -> Result<(), Diagnostic> {
        if !matches!(plan.probe, Probe::Wav | Probe::Noise(_)) || plan.trajectory_plan.is_some() {
            return Err(invalid("trajectory requires one noise or WAV reference"));
        }
        let stereo = plan.settings.layout == Layout::Stereo;
        if stereo && plan.fft.is_some() {
            return Err(invalid("isolated stereo has no shared FFT reference"));
        }
        for channel in [self.input, self.output].into_iter().flatten() {
            if stereo == matches!(channel, Channel::Mono) {
                return Err(invalid("channel does not exist in this layout"));
            }
        }
        let Self {
            window_frames: w,
            hop_frames: h,
            min_lag_frames: min,
            max_lag_frames: max,
            candidates,
            ..
        } = self;
        if !(256..=8192).contains(&w)
            || !(1..=w).contains(&h)
            || !(1..=32768).contains(&max)
            || !(-32768..=max as i32).contains(&min)
            || !(1..=MAX_PEAKS).contains(&candidates)
        {
            return Err(invalid(
                "expected window 256–8192, 1 ≤ hop ≤ window, −32768 ≤ min lag ≤ max lag (1–32768) and 1–8 candidates",
            ));
        }
        // The first grid point with enough history must also have room
        // for the entire leading side of the gate, before the input ends.
        let first = max.saturating_sub(plan.measurement.start).div_ceil(h) * h;
        if first + w + self.lead() > plan.measurement.len() {
            return Err(invalid(
                "allow a full window with enough input before and after it for the lag range",
            ));
        }
        Budget::default().charge(plan, self)
    }

    pub(crate) fn capture(
        self,
        plan: &Plan,
        inputs: &[impl AsRef<[f32]>],
        output: Option<&[f32]>,
        latency: usize,
    ) -> Capture {
        let names = plan.settings.layout.channels();
        let x = inputs[self.input_index()].as_ref();
        let mut search = correlation::Search::new(self.seed_fft_len());
        let mut sources = correlation::Search::new(self.source_fft_len());
        let other = (source_count(plan) == 2).then(|| inputs[1 - self.input_index()].as_ref());
        let mut rows = crate::windows::ranges(
            plan.measurement.clone(),
            self.window_frames,
            self.hop_frames,
        )
        .take_while(|w| w.len() == self.window_frames)
        .map(|w| {
            let frame = w.start + w.len() / 2;
            let Some(output) = output else {
                return Row::missing(frame, Status::NonFinite);
            };
            let Some(start) = w.start.checked_sub(self.max_lag_frames) else {
                return Row::missing(frame, Status::Truncated);
            };
            let offset = w.start - plan.measurement.start;
            let end = w.end + self.lead();
            let Some(history) = x.get(start..end) else {
                return Row::missing(frame, Status::Truncated);
            };
            let mut row = search.row(frame, history, &output[offset..offset + w.len()], self);
            if row.status == Status::Silent {
                return row;
            }
            let bin = self.nearest_bin(row.candidates.first().map_or(0., |p| p.lag_frames));
            let selected = &x[end - bin - w.len()..end - bin];
            // A real echo can produce two strong output peaks. Check for
            // copies in the input instead, before inferring coexistence.
            if single_carrier(selected) || sources.has_copy(history, selected, Some(bin)) {
                row.reject(Status::Periodic);
            } else if let Some(other) = other
                && sources.has_copy(&other[start..end], selected, None)
            {
                row.reject(Status::Indistinguishable);
            } else if let Some(lag) = row.lag_frames {
                // The raw output cannot have seen input beyond the declared
                // lookahead, even at the earliest point of a fractional fit.
                let drift = row.candidates[0].local_slope.abs() * (w.len() / 2) as f64;
                if lag - drift < -(latency as f64) {
                    row.reject(Status::InsufficientLookahead);
                }
            }
            row
        })
        .collect::<Vec<_>>();
        // A temporary merger of two returns is not evidence that one
        // persisted. Keep all measured peaks, but don't name a winner.
        let mut previous = None;
        for i in 0..rows.len() {
            let row = &rows[i];
            // Close competitors can merge too, even when too near to
            // report a resolved coexistence span.
            let close_pair = self.lead() > 0
                && matches!(row.status, Status::Ambiguous | Status::Crossing)
                && row
                    .candidates
                    .get(1)
                    .is_some_and(|p| p.correlation.abs() >= 0.32);
            if !row.coexisting && !close_pair {
                continue;
            }
            if let Some(left) = previous
                && (i - left) * self.hop_frames <= 2 * self.window_frames
            {
                for row in &mut rows[left + 1..i] {
                    if row.status == Status::Supported {
                        row.reject(Status::Crossing);
                    }
                }
            }
            previous = Some(i);
        }
        let supported = rows.iter().filter(|r| r.lag_frames.is_some()).count();
        let (ramps, resets) = fit::segments(&rows, self.hop_frames);
        for row in &mut rows {
            row.candidates.truncate(self.candidates);
        }
        let mut coexistence = Vec::<Span>::new();
        for row in rows.iter().filter(|r| r.coexisting) {
            match coexistence.last_mut() {
                Some(span) if span.last_frame + self.hop_frames == row.frame => {
                    span.last_frame = row.frame
                }
                _ => coexistence.push(Span {
                    first_frame: row.frame,
                    last_frame: row.frame,
                }),
            }
        }
        Capture {
            compact: false,
            readings: Vec::new(),
            coexistence,
            fit_fraction: ramps.iter().map(|r| r.observations).sum::<usize>() as f64
                / rows.len() as f64,
            ramps,
            resets,
            input: names[self.input_index()],
            output: names[self.output_index()],
            removed_frames: latency,
            window_frames: self.window_frames,
            hop_frames: self.hop_frames,
            lag_step_frames: 1,
            lag_version: (self.lead() > 0).then_some(2),
            edge_policy: if self.lead() > 0 {
                "complete_output_full_lag_range"
            } else {
                "complete_output_full_lag_history"
            },
            supported,
            total: rows.len(),
            rows,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Capture {
    pub input: &'static str,
    pub output: &'static str,
    pub removed_frames: usize,
    pub window_frames: usize,
    pub hop_frames: usize,
    pub lag_step_frames: usize,
    /// Absent for the original positive-only trajectory contract.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lag_version: Option<u8>,
    pub edge_policy: &'static str,
    pub supported: usize,
    pub fit_fraction: f64,
    pub total: usize,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub compact: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub readings: Vec<Reading>,
    pub rows: Vec<Row>,
    pub ramps: Vec<Ramp>,
    pub resets: Vec<Reset>,
    pub coexistence: Vec<Span>,
}

/// First and last supported centers retained in compact signed captures.
#[derive(Debug, Serialize)]
pub struct Reading {
    pub frame: usize,
    pub lag_frames: f64,
}

/// Centers of consecutive windows with two resolved competing peaks, not
/// endpoints of a presumed physical crossfade.
#[derive(Debug, Serialize)]
pub struct Span {
    pub first_frame: usize,
    pub last_frame: usize,
}

impl Capture {
    /// Require resolved fits covering at least 95% of all requested windows,
    /// including edges. A few good points cannot satisfy a regression test.
    fn covered(&self) -> bool {
        self.fit_fraction >= 0.95
    }

    pub fn single_ratio(&self) -> Option<f64> {
        match &self.ramps[..] {
            [r] if self.covered() => Some(r.ratio),
            _ => None,
        }
    }

    pub fn single_jump_frames(&self) -> Option<f64> {
        match &self.resets[..] {
            [r] if self.ramps.len() == 2 && self.covered() => Some(r.jump_frames),
            _ => None,
        }
    }

    fn endpoints(&self) -> impl Iterator<Item = Reading> {
        let mut readings = self.rows.iter().filter_map(|r| {
            Some(Reading {
                frame: r.frame,
                lag_frames: r.lag_frames?,
            })
        });
        [readings.next(), readings.next_back()]
            .into_iter()
            .flatten()
    }

    pub(crate) fn compact(&mut self) {
        if self.lag_version.is_some() && !self.compact {
            self.readings = self.endpoints().collect();
        }
        self.compact = true;
        self.rows.clear();
    }

    pub(crate) fn print(&self) {
        println!(
            "  trajectory {} → {}: {}/{} supported windows (hop {} frames)",
            self.input, self.output, self.supported, self.total, self.hop_frames
        );
        if self.lag_version.is_some() {
            for Reading { frame, lag_frames } in self.endpoints() {
                println!("    input frame {frame}: {lag_frames:+.2} frames");
            }
        }
        for r in &self.ramps {
            println!(
                "    {}–{}: {:.2} → {:.2} frames, ratio {:.6}, fit RMS {:.3} frames",
                r.first_frame,
                r.last_frame,
                r.first_lag_frames,
                r.last_lag_frames,
                r.ratio,
                r.rms_error_frames
            );
        }
        for event in &self.resets {
            println!(
                "    reset near {}: {:+.2} frames",
                event.frame, event.jump_frames
            );
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Crossing,
    Indistinguishable,
    InsufficientLookahead,
    Periodic,
    Supported,
    Truncated,
    Silent,
    NonFinite,
    Weak,
    Ambiguous,
    PromptOnly,
}

#[derive(Debug, Serialize)]
pub struct Row {
    pub frame: usize,
    pub status: Status,
    pub prompt: Option<Peak>,
    pub candidates: Vec<Peak>,
    pub margin: Option<f64>,
    pub coexisting: bool,
    pub lag_frames: Option<f64>,
}
impl Row {
    // Keep measured prompt and candidate evidence, but never fit or score
    // a lag when the input cannot identify the path.
    fn reject(&mut self, status: Status) {
        self.status = status;
        self.lag_frames = None;
        self.coexisting = false;
    }

    fn missing(frame: usize, status: Status) -> Self {
        Self {
            frame,
            status,
            coexisting: false,
            prompt: None,
            candidates: vec![],
            margin: None,
            lag_frames: None,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Peak {
    pub lag_frames: f64,
    pub correlation: f64,
    pub gain: f64,
    pub support_frames: usize,
    pub local_slope: f64,
}

// Every single sinusoid satisfies x[n-1]+x[n+1]=2cos(w)x[n]. At a
// quarter of the sample rate the left side vanishes, not the input.
fn single_carrier(reference: &[f32]) -> bool {
    let (aa, ab, bb) = products(
        reference
            .windows(3)
            .map(|s| (f64::from(s[1]), f64::from(s[0]) + f64::from(s[2]))),
    );
    aa > 0. && (bb <= 1e-10 * aa || ab * ab >= 0.999 * aa * bb)
}

fn products(samples: impl Iterator<Item = (f64, f64)>) -> (f64, f64, f64) {
    let (mut aa, mut ab, mut bb) = (0., 0., 0.);
    for (a, b) in samples {
        aa += a * a;
        bb += b * b;
        ab += a * b;
    }
    (aa, ab, bb)
}
