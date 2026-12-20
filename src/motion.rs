//! Sample a moving system with isolated broadband pulses. The lag origin and
//! local spectrum belong to the same pulse, in already compensated input time.

mod spectrum;
use crate::host::Diagnostic;
use crate::modulation::cycle::Recurrence;
use clap::Args;
use serde::{Deserialize, Serialize};
use std::ops::Range;

const MIN_STRENGTH: f64 = 0.02;
const MIN_PROMINENCE_DB: f64 = 3.;

#[derive(Args, Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
    pub rows: Vec<Row>,
    pub delays: Vec<Delay>,
    pub sweeps: Vec<Sweep>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ok,
    WeakInput,
    Silent,
    Overlap,
}

#[derive(Debug, Serialize)]
pub struct Row {
    pub frame: usize,
    pub status: Status,
    pub paths: Vec<Path>,
    pub gain_db: Vec<Option<f64>>,
    pub features: Vec<Feature>,
    pub comb_spacing_hz: Option<f64>,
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
    #[serde(skip)]
    resolved: bool,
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
    fn pulse_offset(self, i: usize) -> usize {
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
                row.paths.retain(|p| p.strength.abs() >= MIN_STRENGTH);
                row.features
                    .retain(|f| f.prominence_db >= MIN_PROMINENCE_DB);
            }
            capture
                .outputs
                .push(Output::summarize(channel, rows, &capture));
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
        let mut row = Row {
            frame,
            status,
            paths: vec![],
            gain_db: vec![],
            features: vec![],
            comb_spacing_hz: None,
        };
        if status == Status::Ok {
            // Delays require an isolated impulse, not just an excited band.
            if peak(&x[..offset]) == 0. && peak(&x[offset + 1..]) == 0. {
                row.paths = paths(&y[offset..end], x[offset], self.min_separation_frames);
            }
            row.gain_db = spectrum::gain(fft, x, y);
            row.features = spectrum::features(&row.gain_db, self.bin_hz);
            row.comb_spacing_hz = spectrum::spacing(&row.features, &row.gain_db, self.bin_hz);
        }
        row
    }
}

impl Row {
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
            if p.resolved && p.strength.abs() >= MIN_STRENGTH {
                p.track = id;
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

fn paths(samples: &[f32], pulse: f32, separation: usize) -> Vec<Path> {
    let mut hits = samples
        .iter()
        .enumerate()
        .filter_map(|(i, &sample)| {
            let strength = f64::from(sample) / f64::from(pulse);
            // Keep quieter competitors through clustering and association:
            // two fixed taps trading level must not look like one moving tap.
            (strength.abs() >= MIN_STRENGTH / 2.).then_some((i, strength))
        })
        .peekable();
    let mut paths = Vec::new();
    while let Some((start, mut strength)) = hits.next() {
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
        paths.push(Path {
            lag_frames,
            strength,
            prompt: lag_frames == 0,
            track: None,
            resolved,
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
    fn summarize(channel: &'static str, rows: Vec<Row>, grid: &Capture) -> Self {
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
        Self {
            channel,
            rows,
            delays,
            sweeps,
        }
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
        println!(
            "  lag 0–{} frames ({:.4} ms/frame), local gain every {:.3} Hz",
            self.max_lag_frames, self.lag_step_ms, self.bin_hz
        );
        for o in &self.outputs {
            let valid = o.rows.iter().filter(|r| r.status == Status::Ok).count();
            println!("  {}: {valid}/{} usable windows", o.channel, o.rows.len());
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
