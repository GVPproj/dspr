//! Sample a moving system with isolated broadband pulses. The lag origin and
//! local spectrum belong to the same pulse, in already compensated input time.

mod returns;
mod spectrum;
use crate::host::Diagnostic;
use crate::modulation::cycle::Recurrence;
use clap::Args;
pub use returns::{Packet, ReturnCoverage, ReturnGate, ReturnReason, SignedReturn};
use serde::{Deserialize, Serialize};
use std::ops::Range;

use crate::delay::{Cluster, Side, Status as Route};

#[derive(Args, Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Options {
    /// Excite only this stereo input. Omit for identical pulses on all inputs.
    #[arg(long, value_enum)]
    pub input: Option<Side>,
    /// Include per-window routing, cluster gates and tracking diagnostics in JSON.
    #[arg(long)]
    pub pulse_details: bool,
    /// First signed return lag, inclusive. Negative leads the pulse after
    /// latency removal. Supply both lag bounds and --exclude-prompt-frames.
    /// Leads need real room before each pulse and enough declared lookahead.
    #[arg(long, allow_negative_numbers = true)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_lag_frames: Option<i32>,
    /// Last signed return lag, inclusive (at most 3/4 window minus one).
    #[arg(long, allow_negative_numbers = true)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_lag_frames: Option<i32>,
    /// Exclude lags from −N through +N (0 excludes just the prompt).
    /// Compare only isolated signed returns, not the dominant peak.
    #[arg(long, value_name = "N")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_prompt_frames: Option<u32>,
}

impl Options {
    pub(crate) fn needs_details(self) -> bool {
        self.input.is_some() || self.pulse_details || self.signed()
    }

    pub fn signed(&self) -> bool {
        self.min_lag_frames.is_some()
            || self.max_lag_frames.is_some()
            || self.exclude_prompt_frames.is_some()
    }

    pub(crate) fn validate(self, motion: Motion) -> Result<(), Diagnostic> {
        if !self.signed() {
            return Ok(());
        }
        let (Some(min), Some(max), Some(radius)) = (
            self.min_lag_frames,
            self.max_lag_frames,
            self.exclude_prompt_frames,
        ) else {
            return Err(Diagnostic::invalid(
                "invalid_gate",
                "supply --min-lag-frames, --max-lag-frames and --exclude-prompt-frames together",
            ));
        };
        let n = motion.window_frames as i32;
        if min <= -n
            || min > max
            || max >= 3 * n / 4
            || min.unsigned_abs().max(max.unsigned_abs()) <= radius
        {
            return Err(Diagnostic::invalid(
                "invalid_gate",
                format!(
                    "expected {} ≤ min lag ≤ max lag ≤ {} and at least one lag outside the prompt exclusion",
                    1 - n,
                    3 * n / 4 - 1
                ),
            ));
        }
        Ok(())
    }
}

const MIN_STRENGTH: f64 = 0.02;
const MIN_PROMINENCE_DB: f64 = 3.;

#[derive(Args, Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[group(id = "MotionPulse")]
pub struct Motion {
    /// Even window hop and local FFT length, 256–16384 frames.
    #[arg(long, default_value_t = 2048)]
    pub window_frames: usize,
    /// Pulse peak above −100 and at most 0 dBFS.
    #[arg(long, allow_hyphen_values = true, default_value_t = -12.)]
    pub level_dbfs_peak: f64,
}

impl std::fmt::Display for Motion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "motion: {} dBFS peak, one pulse per {} frames",
            self.level_dbfs_peak, self.window_frames
        )
    }
}

#[derive(Debug, Serialize)]
pub struct Capture {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<Side>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub return_gate: Option<ReturnGate>,
    #[serde(skip)]
    details: bool,
    pub window_frames: usize,
    pub hop_frames: usize,
    pub removed_frames: usize,
    pub lag_step_ms: f64,
    pub max_lag_frames: usize,
    pub min_separation_frames: usize,
    pub min_relative_strength: f64,
    pub bin_hz: f64,
    pub excited_band_hz: [f64; 2],
    pub min_prominence_db: f64,
    pub outputs: Vec<Output>,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub channel: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coverage: Option<Coverage>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub compact: bool,
    pub rows: Vec<Row>,
    pub delays: Vec<Delay>,
    pub sweeps: Vec<Sweep>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ok,
    WeakInput,
    Silent,
    Overlap,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Coverage {
    pub total: usize,
    pub ok: usize,
    pub silent: usize,
    pub weak_input: usize,
    pub overlap: usize,
    pub invalid_audio: usize,
    pub delayed_detected: usize,
    pub delayed_absent: usize,
    pub delayed_unresolved: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signed_returns: Option<ReturnCoverage>,
    pub suggested_window_frames: Option<usize>,
}

impl Coverage {
    pub(crate) fn record(&mut self, status: Status, signed: Option<&SignedReturn>) {
        match status {
            Status::Ok => self.ok += 1,
            Status::Silent => self.silent += 1,
            Status::WeakInput => self.weak_input += 1,
            Status::Overlap => self.overlap += 1,
        }
        if let Some(r) = signed {
            let summary = self.signed_returns.get_or_insert_default();
            if let Some(reason) = r.unavailable {
                *summary.rejected.entry(reason).or_default() += 1;
            } else {
                summary.detected += 1;
            }
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Routing {
    pub prompt_gain: Option<f64>,
    pub delayed: Route,
    pub unavailable: Option<Rejection>,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Rejection {
    WeakInput,
    Overlap,
    NotIsolated,
    AmbiguousCluster,
    CompetingPaths,
    WeakCompetitor,
}

#[derive(Debug, Serialize)]
pub struct Observation {
    pub cluster: Cluster,
    pub untracked: Option<Rejection>,
}

#[derive(Debug, Serialize)]
pub struct Row {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routing: Option<Routing>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signed_return: Option<Box<SignedReturn>>,
    pub frame: usize,
    pub status: Status,
    pub paths: Vec<Path>,
    #[serde(skip)]
    pub(crate) peak: Peak,
    pub gain_db: Vec<Option<f64>>,
    pub features: Vec<Feature>,
    pub comb_spacing_hz: Option<f64>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Peak {
    Absent,
    Competing,
    Lag(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Notch,
    Peak,
}

#[derive(Debug, Serialize)]
pub struct Feature {
    pub kind: Kind,
    pub frequency_hz: f64,
    pub prominence_db: f64,
    pub track: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct Sweep {
    #[serde(flatten)]
    pub cycle: Cycle,
    pub kind: Kind,
    pub low_hz: f64,
    pub high_hz: f64,
    pub range_hz: f64,
}

#[derive(Debug, Serialize)]
pub struct Cycle {
    pub track: usize,
    pub observations: usize,
    pub complete: bool,
    pub rate_hz: f64,
    pub cycles_observed: f64,
    pub periodicity: f64,
}

#[derive(Debug, Serialize)]
pub struct Path {
    pub track: Option<usize>,
    pub lag_frames: usize,
    /// Signed peak relative to the measured input pulse.
    pub strength: f64,
    pub prompt: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observation: Option<Box<Observation>>,
    #[serde(skip)]
    resolved: bool,
    #[serde(skip)]
    competing_peak: bool,
}

#[derive(Debug, Serialize)]
pub struct Delay {
    #[serde(flatten)]
    pub cycle: Cycle,
    pub center_ms: f64,
    pub excursion_ms: f64,
}

impl Motion {
    pub(crate) fn validate(self, frames: usize) -> Result<(), Diagnostic> {
        if !(self.level_dbfs_peak > -100. && self.level_dbfs_peak <= 0.) {
            return Err(Diagnostic::invalid(
                "invalid_level",
                "expected -100 < pulse peak <= 0 dBFS",
            ));
        }
        if !(256..=16384).contains(&self.window_frames) || !self.window_frames.is_multiple_of(2) {
            return Err(Diagnostic::invalid(
                "invalid_window",
                "expected an even window of 256–16384 frames",
            ));
        }
        if frames < self.window_frames {
            return Err(Diagnostic::invalid(
                "unavailable_window",
                "allow at least one complete pulse window",
            ));
        }
        Ok(())
    }

    /// Stagger within each fixed window at the golden angle. A fast
    /// sweep an integer multiple of the nominal sampling rate away
    /// no longer has the same sequence of phases as a slow one.
    pub(crate) fn pulse_offset(self, i: usize) -> usize {
        let angle = std::f64::consts::PI * (3. - 5_f64.sqrt());
        let jitter = (i as f64 * angle).sin();
        (self.window_frames as f64 * (2. + jitter) / 16.).floor() as usize
    }

    pub(crate) fn generate(self, frames: Range<usize>) -> Vec<f32> {
        let mut x = vec![0.; frames.end];
        let peak = crate::signal::amplitude(self.level_dbfs_peak) as f32;
        for (i, window) in x[frames].chunks_exact_mut(self.window_frames).enumerate() {
            // Include pre-ringing after latency compensation in this pulse's
            // spectrum rather than in the previous pulse's quiet guard.
            window[self.pulse_offset(i)] = peak;
        }
        x
    }

    pub(crate) fn analyze<'a>(
        self,
        start: usize,
        rate: u32,
        removed_frames: usize,
        options: Options,
        input: &[f32],
        channels: impl Iterator<Item = (&'static str, Option<&'a [f32]>)>,
    ) -> Capture {
        let n = self.window_frames;
        let lag_step_ms = 1000. / f64::from(rate);
        let max_lag_frames = 3 * n / 4 - 1;
        let min_separation_frames = (f64::from(rate) * 0.0005).ceil() as usize;
        let bin_hz = f64::from(rate) / n as f64;
        let fft = rustfft::FftPlanner::new().plan_fft_forward(n);
        let mut capture = Capture {
            input: options.input,
            return_gate: options.return_gate(),
            details: options.needs_details(),
            window_frames: n,
            hop_frames: n,
            removed_frames,
            lag_step_ms,
            max_lag_frames,
            min_separation_frames,
            min_relative_strength: MIN_STRENGTH,
            bin_hz,
            excited_band_hz: [0., f64::from(rate) / 2.],
            min_prominence_db: MIN_PROMINENCE_DB,
            outputs: Vec::new(),
        };
        for (channel, samples) in channels {
            let mut rows = Vec::new();
            let mut next = 1;
            let windows = samples
                .unwrap_or_default()
                .chunks_exact(n)
                .zip(input.chunks_exact(n));
            for (i, (y, x)) in windows.enumerate() {
                let offset = self.pulse_offset(i);
                let mut row = capture.measure(start + i * n + offset, offset, x, y, fft.as_ref());
                row.connect(rows.last(), &capture, &mut next);
                rows.push(row);
            }
            for row in &mut rows {
                row.peak = row.measure_peak();
                row.paths.retain(|p| p.strength.abs() >= MIN_STRENGTH);
                row.features
                    .retain(|f| f.prominence_db >= MIN_PROMINENCE_DB);
            }
            capture
                .outputs
                .push(Output::summarize(channel, rows, &capture, input.len() / n));
        }
        capture
    }
}

impl Capture {
    pub fn output(&self, channel: &str) -> Option<&Output> {
        self.outputs.iter().find(|o| o.channel == channel)
    }

    fn measure(
        &self,
        frame: usize,
        offset: usize,
        x: &[f32],
        y: &[f32],
        fft: &dyn rustfft::Fft<f64>,
    ) -> Row {
        let peak = |samples: &[f32]| samples.iter().map(|v| v.abs()).fold(0., f32::max);
        let end = offset + self.max_lag_frames + 1;
        let output_peak = peak(y);
        let status = if peak(x) <= 1e-6 {
            Status::WeakInput
        } else if output_peak <= 1e-9 {
            Status::Silent
        } else if peak(&y[end..]).max(peak(&y[..self.window_frames / 32])) > 0.01 * output_peak {
            Status::Overlap
        } else {
            Status::Ok
        };
        let isolated = peak(&x[..offset]) == 0. && peak(&x[offset + 1..]) == 0.;
        let mut row = Row {
            signed_return: self
                .return_gate
                .map(|gate| Box::new(gate.measure(self, offset, x[offset], y, status, isolated))),
            routing: self.details.then(|| {
                let unavailable = match status {
                    Status::Overlap => Some(Rejection::Overlap),
                    Status::WeakInput => Some(Rejection::WeakInput),
                    _ if !isolated => Some(Rejection::NotIsolated),
                    _ => None,
                };
                Routing {
                    prompt_gain: unavailable
                        .is_none()
                        .then(|| f64::from(y[offset]) / f64::from(x[offset])),
                    delayed: if unavailable.is_some() {
                        Route::Unresolved
                    } else {
                        Route::Absent
                    },
                    unavailable,
                }
            }),
            frame,
            status,
            paths: vec![],
            peak: Peak::Absent,
            gain_db: vec![],
            features: vec![],
            comb_spacing_hz: None,
        };
        if status == Status::Ok {
            // Delays require an isolated impulse, not just an excited band.
            if isolated {
                row.paths = paths(
                    &y[offset..end],
                    x[offset],
                    self.min_separation_frames,
                    self.details.then_some(frame),
                );
            }
            row.gain_db = spectrum::gain(fft, x, y);
            row.features = spectrum::features(&row.gain_db, self.bin_hz);
            row.comb_spacing_hz = spectrum::spacing(&row.features, &row.gain_db, self.bin_hz);
        }
        row
    }
}

impl Row {
    /// Measure the pulse, including prompt and ringing, not a tracked voice.
    /// Only a reportable peak can win, but check all competitors before pruning.
    fn measure_peak(&self) -> Peak {
        let Some(strongest) = self
            .paths
            .iter()
            .max_by(|a, b| a.strength.abs().total_cmp(&b.strength.abs()))
            .filter(|p| p.strength.abs() >= MIN_STRENGTH)
        else {
            return Peak::Absent;
        };
        if strongest.competing_peak
            || self.paths.iter().any(|p| {
                p.lag_frames != strongest.lag_frames
                    && p.strength.abs() * std::f64::consts::SQRT_2 >= strongest.strength.abs()
            })
        {
            Peak::Competing
        } else {
            Peak::Lag(strongest.lag_frames)
        }
    }

    fn connect(&mut self, previous: Option<&Row>, grid: &Capture, next: &mut usize) {
        let ids = links(
            previous.map_or(&[][..], |r| &r.paths),
            &self.paths,
            grid.hop_frames as f64 * 0.02,
            next,
            |p| p.lag_frames as f64,
            // A merged pair can have either sign. Check uniqueness before
            // allowing polarity to confirm a continuation.
            |a, b| {
                a.track
                    .filter(|_| a.strength.signum() == b.strength.signum())
            },
            |a, b| a.prompt == b.prompt,
        );
        for (p, id) in self.paths.iter_mut().zip(ids) {
            let reason = if !p.resolved {
                Some(Rejection::AmbiguousCluster)
            } else if p.strength.abs() < MIN_STRENGTH {
                Some(Rejection::WeakCompetitor)
            } else if id.is_none() {
                Some(Rejection::CompetingPaths)
            } else {
                p.track = id;
                None
            };
            if let Some(obs) = &mut p.observation {
                obs.untracked = reason;
            }
            if let Some(route) = &mut self.routing
                && (!p.prompt || !p.resolved)
            {
                if reason.is_some() {
                    route.delayed = Route::Unresolved;
                    route.unavailable = reason;
                } else if route.delayed == Route::Absent {
                    route.delayed = Route::Detected;
                }
            }
        }

        let before = previous.map_or(&[][..], |r| &r.features);
        let fresh = *next;
        let ids = links(
            before,
            &self.features,
            8. * grid.bin_hz,
            next,
            |f| f.frequency_hz,
            |f, _| f.track,
            |a, b| {
                if a.kind != b.kind {
                    return false;
                }
                let i = (a.frequency_hz / grid.bin_hz).round() as usize;
                let j = (b.frequency_hz / grid.bin_hz).round() as usize;
                let span = i.min(j)..=i.max(j);
                self.gain_db[span.clone()].iter().all(Option::is_some)
                    && previous.is_some_and(|r| r.gain_db[span].iter().all(Option::is_some))
            },
        );
        // A comb can move a whole tooth per hop at the top of the band.
        // Require a continuing track to retain its order as well as proximity.
        let comb =
            self.comb_spacing_hz.is_some() || previous.is_some_and(|r| r.comb_spacing_hz.is_some());
        for (i, (f, id)) in self.features.iter_mut().zip(ids).enumerate() {
            if f.prominence_db >= MIN_PROMINENCE_DB {
                f.track = id.filter(|&id| {
                    !comb || id >= fresh || before.get(i).is_some_and(|p| p.track == Some(id))
                });
            }
        }
    }
}

// Associate only reciprocal, unique neighbours. A merged return cannot
// inherit either incoming identity. An empty row forgets every track.
fn links<T>(
    before: &[T],
    now: &[T],
    gate: f64,
    next: &mut usize,
    position: impl Fn(&T) -> f64,
    track: impl Fn(&T, &T) -> Option<usize>,
    compatible: impl Fn(&T, &T) -> bool,
) -> Vec<Option<usize>> {
    let candidates = |items: &[T], p: &T| {
        let x = position(p);
        let start = items.partition_point(|q| position(q) < x - gate);
        let end = items.partition_point(|q| position(q) <= x + gate);
        (start..end)
            .filter(|&j| compatible(p, &items[j]))
            .take(2)
            .collect::<Vec<_>>()
    };
    now.iter()
        .map(|p| {
            match candidates(before, p).as_slice() {
                [] => (),
                &[j] if candidates(now, &before[j]).len() == 1 => {
                    if let Some(id) = track(&before[j], p) {
                        return Some(id);
                    }
                }
                _ => return None,
            }
            let id = *next;
            *next += 1;
            Some(id)
        })
        .collect()
}

struct PacketPeak {
    start: usize,
    end: usize,
    lag_frames: usize,
    strength: f64,
    resolved: bool,
}

fn packet_peaks(
    samples: &[f32],
    pulse: f32,
    separation: usize,
) -> impl Iterator<Item = PacketPeak> {
    let mut hits = samples
        .iter()
        .enumerate()
        .filter_map(move |(i, &sample)| {
            let strength = f64::from(sample) / f64::from(pulse);
            // Keep quieter competitors through clustering and association:
            // two fixed taps trading level must not look like one moving tap.
            (strength.abs() >= MIN_STRENGTH / 2.).then_some((i, strength))
        })
        .peekable();
    std::iter::from_fn(move || {
        let (start, mut strength) = hits.next()?;
        let mut end = start;
        let mut lag_frames = start;
        while let Some((i, v)) = hits.next_if(|&(i, _)| i - end < separation) {
            end = i;
            if v.abs() > strength.abs() {
                strength = v;
                lag_frames = i;
            }
        }
        // Ignore small interpolation side lobes. A competing peak beyond
        // the adjacent samples makes this cluster unsafe to associate.
        let resolved = start.abs_diff(lag_frames) <= 3
            && end.abs_diff(lag_frames) <= 3
            && (start..=end).all(|i| {
                i.abs_diff(lag_frames) <= 1
                    || f64::from(samples[i].abs()) < 0.3 * strength.abs() * f64::from(pulse.abs())
            });
        Some(PacketPeak {
            start,
            end,
            lag_frames,
            strength,
            resolved,
        })
    })
}

fn paths(samples: &[f32], pulse: f32, separation: usize, frame: Option<usize>) -> Vec<Path> {
    let mut paths = Vec::new();
    for PacketPeak {
        start,
        end,
        lag_frames,
        strength,
        resolved,
    } in packet_peaks(samples, pulse, separation)
    {
        let resolved = resolved && (start != 0 || lag_frames == 0);
        paths.push(Path {
            observation: frame.map(|frame| {
                Box::new(Observation {
                    cluster: Cluster::measure(
                        frame + start,
                        &samples[start..=end],
                        frame + lag_frames,
                        strength,
                        !resolved,
                    ),
                    untracked: None,
                })
            }),
            lag_frames,
            strength,
            prompt: lag_frames == 0,
            track: None,
            resolved,
            // A cluster need not be trackable to have a unique peak. But
            // another local maximum near its level precludes even that.
            competing_peak: (start..=end).any(|i| {
                let level = samples[i].abs();
                i.abs_diff(lag_frames) > 1
                    && (i == start || samples[i - 1].abs() <= level)
                    && (i == end || samples[i + 1].abs() <= level)
                    && level * std::f32::consts::SQRT_2 >= samples[lag_frames].abs()
            }),
        });
    }
    paths
}

/// Track IDs are local to an output and never reused after a gap. Fit
/// each contiguous run in its actual pulse time, not at FFT bin indices.
struct Run {
    first: usize,
    trajectory: Trajectory,
    values: Vec<f64>,
}

enum Trajectory {
    LagFrames,
    FrequencyHz(Kind),
}

impl Output {
    fn summarize(channel: &'static str, rows: Vec<Row>, grid: &Capture, total: usize) -> Self {
        let mut runs = std::collections::BTreeMap::new();
        for (first, row) in rows.iter().enumerate() {
            let mut add = |track: Option<usize>, trajectory, value| {
                if let Some(id) = track {
                    runs.entry(id)
                        .or_insert_with(|| Run {
                            first,
                            trajectory,
                            values: Vec::new(),
                        })
                        .values
                        .push(value);
                }
            };
            for p in &row.paths {
                if !p.prompt {
                    add(p.track, Trajectory::LagFrames, p.lag_frames as f64);
                }
            }
            for f in &row.features {
                add(f.track, Trajectory::FrequencyHz(f.kind), f.frequency_hz);
            }
        }
        let mut delays = Vec::new();
        let mut sweeps = Vec::new();
        let hop = grid.hop_frames as f64;
        let point_rate = 1000. / (hop * grid.lag_step_ms);
        for (track, run) in runs {
            let observations = run.values.len();
            let time = |i: usize| (rows[run.first + i].frame - rows[run.first].frame) as f64 / hop;
            let span = match run.trajectory {
                Trajectory::LagFrames => 4.,
                Trajectory::FrequencyHz(_) => 4. * grid.bin_hz,
            };
            let Some(fit) = Recurrence::fit(&run.values, point_rate, span, time) else {
                continue;
            };
            let cycle = Cycle {
                track,
                observations,
                complete: observations == rows.len(),
                rate_hz: fit.rate_hz,
                cycles_observed: fit.cycles_observed,
                periodicity: fit.periodicity,
            };
            if let Trajectory::FrequencyHz(kind) = run.trajectory {
                sweeps.push(Sweep {
                    cycle,
                    kind,
                    low_hz: fit.low,
                    high_hz: fit.high,
                    range_hz: fit.high - fit.low,
                });
            } else {
                delays.push(Delay {
                    cycle,
                    center_ms: (fit.low + fit.high) * 0.5 * grid.lag_step_ms,
                    excursion_ms: (fit.high - fit.low) * 0.5 * grid.lag_step_ms,
                });
            }
        }
        let coverage = grid.details.then(|| {
            let mut c = Coverage {
                total,
                invalid_audio: total - rows.len(),
                signed_returns: grid.return_gate.map(|_| ReturnCoverage::default()),
                ..Default::default()
            };
            for row in &rows {
                c.record(row.status, row.signed_return.as_deref());
                match row.routing.as_ref().unwrap().delayed {
                    Route::Detected => c.delayed_detected += 1,
                    Route::Absent => c.delayed_absent += 1,
                    Route::Unresolved => c.delayed_unresolved += 1,
                    Route::InvalidAudio => unreachable!(),
                }
            }
            if c.overlap > 0 && grid.window_frames < 16384 {
                c.suggested_window_frames = Some((2 * grid.window_frames).min(16384));
            }
            c
        });
        Self {
            channel,
            coverage,
            compact: false,
            rows,
            delays,
            sweeps,
        }
    }

    /// Mean signed response at lag zero, never an estimate across a gap.
    pub fn prompt_gain(&self) -> Option<f64> {
        let c = self.coverage.as_ref()?;
        if c.ok != c.total || self.rows.len() != c.total {
            return None;
        }
        let sum = self
            .rows
            .iter()
            .map(|r| r.routing.as_ref()?.prompt_gain)
            .sum::<Option<f64>>()?;
        Some(sum / c.total as f64)
    }

    /// Fraction of pulses with delayed evidence, not continuous path identity.
    pub fn return_fraction(&self) -> Option<f64> {
        let c = self.coverage.as_ref()?;
        (c.ok == c.total && c.delayed_unresolved == 0)
            .then(|| c.delayed_detected as f64 / c.total as f64)
    }

    pub(crate) fn single_delay(&self) -> Option<&Delay> {
        let [fit] = self.delays.as_slice() else {
            return None;
        };
        fit.cycle.complete.then_some(fit)
    }

    pub(crate) fn single_notch(&self) -> Option<&Sweep> {
        let mut notches = self.sweeps.iter().filter(|s| s.kind == Kind::Notch);
        let fit = notches.next()?;
        (fit.cycle.complete && notches.next().is_none()).then_some(fit)
    }
}

impl Capture {
    pub(crate) fn print(&self) {
        if self.return_gate.is_some() {
            self.print_signed();
            return;
        }
        println!(
            "  lag 0–{} frames ({:.4} ms/frame), local gain every {:.3} Hz",
            self.max_lag_frames, self.lag_step_ms, self.bin_hz
        );
        for o in &self.outputs {
            let valid = o.rows.iter().filter(|r| r.status == Status::Ok).count();
            let input = self.input.map_or("shared", Side::name);
            println!(
                "  {input} → {}: {valid}/{} usable windows",
                o.channel,
                o.rows.len()
            );
            if let Some(c) = &o.coverage {
                println!(
                    "    delayed: {} detected, {} absent, {} unresolved · {} overlaps",
                    c.delayed_detected, c.delayed_absent, c.delayed_unresolved, c.overlap
                );
                if let Some(n) = c.suggested_window_frames {
                    println!("    try --window-frames {n}; allow at least {n} measurement frames");
                } else if c.overlap > 0 {
                    println!("    at maximum window size; use delay with a longer capture");
                }
                if let Some(row) = o.rows.iter().find(|r| r.status == Status::Ok)
                    && let Some(gain) = row.routing.as_ref().and_then(|r| r.prompt_gain)
                {
                    println!("    frame {}: prompt {gain:+.6} linear", row.frame);
                    for path in row.paths.iter().filter(|p| !p.prompt).take(4) {
                        println!(
                            "      +{} frames: {:+.6} linear",
                            path.lag_frames, path.strength
                        );
                    }
                }
            }
            if o.delays.is_empty() && o.sweeps.is_empty() {
                println!("    no stable cycle; use --json for individual observations");
            }
            for d in &o.delays {
                println!(
                    "    delay #{}: {:.3} ± {:.3} ms at {:.5} Hz, periodicity {:.4} ({}/{} pulses)",
                    d.cycle.track,
                    d.center_ms,
                    d.excursion_ms,
                    d.cycle.rate_hz,
                    d.cycle.periodicity,
                    d.cycle.observations,
                    o.rows.len()
                );
            }
            for s in &o.sweeps {
                println!(
                    "    {:?} #{}: {:.2}–{:.2} Hz at {:.5} Hz, periodicity {:.4} ({}/{} pulses)",
                    s.kind,
                    s.cycle.track,
                    s.low_hz,
                    s.high_hz,
                    s.cycle.rate_hz,
                    s.cycle.periodicity,
                    s.cycle.observations,
                    o.rows.len()
                );
            }
        }
    }
}
