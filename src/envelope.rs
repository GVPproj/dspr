//! Matched RMS gain in input time. The caller has already validated the raw
//! channels and removed latency. Neither detector nor plot shifts them again.

use crate::host::Diagnostic;
use crate::measurement::measure;
use crate::signal::amplitude;
use clap::Args;
use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;
use std::ops::Range;

const MAX_REPETITIONS: usize = 32;
pub(crate) const FLOOR_DBFS_RMS: f64 = -120.0;
const STABLE_WINDOWS: usize = 5;
const STABLE_SPAN_DB: f64 = 0.1;
const MAX_MONOTONIC_DRIFT_DB: f64 = 0.01;
const MIN_INTERMEDIATE_WINDOWS: usize = 2;
const MIN_CHANGE_DB: f64 = 1.0;

#[derive(Args, Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    /// Phase-continuous sine frequency, above DC and below Nyquist.
    #[arg(long, default_value_t = 1000.0)]
    pub frequency_hz: f64,
    /// Low sine peak in dBFS, also used while settling.
    #[arg(long, allow_hyphen_values = true, default_value_t = -36.0)]
    pub low_dbfs_peak: f64,
    /// High sine peak in dBFS, above the low level and at most 0.
    #[arg(long, allow_hyphen_values = true, default_value_t = -12.0)]
    pub high_dbfs_peak: f64,
    /// Number of high–low pairs after the initial low segment (1–32).
    #[arg(long, default_value_t = 1)]
    pub repetitions: usize,
    /// Replace the low level with silence, including while settling.
    #[arg(long)]
    pub burst: bool,
    /// RMS window and hop: at least one cycle, at least five windows per segment.
    #[arg(long, default_value_t = 48)]
    pub window_frames: usize,
}

impl std::fmt::Display for Envelope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let low = if self.burst {
            "silence".to_owned()
        } else {
            format!("{} dBFS peak", self.low_dbfs_peak)
        };
        write!(
            f,
            "envelope {} Hz sine, {low} → {} dBFS peak → {low}, repetitions: {}",
            self.frequency_hz, self.high_dbfs_peak, self.repetitions
        )
    }
}

impl Envelope {
    pub(crate) fn validate(self, frames: usize, rate: u32) -> Result<(), Diagnostic> {
        if !(0.0 < self.frequency_hz && self.frequency_hz < f64::from(rate) / 2.0) {
            return Err(Diagnostic::invalid(
                "invalid_frequency",
                "expected 0 < carrier frequency < Nyquist",
            ));
        }
        let low = amplitude(self.low_dbfs_peak) as f32;
        let high = amplitude(self.high_dbfs_peak) as f32;
        if !(0.0 < low && low < high && self.high_dbfs_peak <= 0.0) {
            return Err(Diagnostic::invalid(
                "invalid_level",
                "expected distinct nonzero float32 peaks, low < high <= 0 dBFS",
            ));
        }
        if !(1..=MAX_REPETITIONS).contains(&self.repetitions) {
            return Err(Diagnostic::invalid(
                "invalid_repetitions",
                format!("expected 1–{MAX_REPETITIONS} repetitions"),
            ));
        }
        if (self.window_frames as f64) < f64::from(rate) / self.frequency_hz {
            return Err(Diagnostic::invalid(
                "invalid_window",
                "expected --window-frames to cover at least one carrier cycle",
            ));
        }
        if frames / (1 + 2 * self.repetitions) / self.window_frames < STABLE_WINDOWS {
            return Err(Diagnostic::invalid(
                "unavailable_window",
                format!(
                    "each low and high segment needs at least {STABLE_WINDOWS} complete RMS windows"
                ),
            ));
        }
        Ok(())
    }

    // Use the same integer boundaries for synthesis, detection and evidence.
    fn segments(self, window: Range<usize>) -> Vec<Segment> {
        let count = 1 + 2 * self.repetitions;
        let boundary = |i| window.start + window.len() * i / count;
        (0..count)
            .map(|i| {
                let frames = boundary(i)..boundary(i + 1);
                let end = frames.end - frames.len() % self.window_frames;
                Segment {
                    level_dbfs_peak: if i % 2 == 1 {
                        Some(self.high_dbfs_peak)
                    } else {
                        (!self.burst).then_some(self.low_dbfs_peak)
                    },
                    duration_frames: frames.len(),
                    plateau_frames: end - STABLE_WINDOWS * self.window_frames..end,
                    frames,
                }
            })
            .collect()
    }

    pub(crate) fn generate(self, window: Range<usize>, rate: u32) -> Vec<f32> {
        let radians = TAU * self.frequency_hz / f64::from(rate);
        let mut samples = Vec::with_capacity(window.end);
        for segment in self.segments(window) {
            let peak = segment.level_dbfs_peak.map_or(0.0, amplitude);
            // The first run includes settling. Absolute phase advances even in gaps.
            samples.extend(
                (samples.len()..segment.frames.end)
                    .map(|i| (peak * (i as f64 * radians).sin()) as f32),
            );
        }
        samples
    }

    pub(crate) fn analyze<'a>(
        self,
        window: Range<usize>,
        sample_rate_hz: u32,
        removed_frames: usize,
        stimulus: &[f32],
        channels: impl Iterator<Item = (&'static str, Option<&'a [f32]>)>,
    ) -> Capture {
        let segments = self.segments(window.clone());
        let detector = Detector {
            method: "matched_rectangular_rms",
            window_frames: self.window_frames,
            hop_frames: self.window_frames,
            timestamp: "window_center_input_frames",
            edge_policy: "complete_windows_from_each_segment_start",
            floor_dbfs_rms: FLOOR_DBFS_RMS,
            resolution_ms: self.window_frames as f64 * 1000.0 / f64::from(sample_rate_hz),
            // At most 512 buckets plus one split per step. With four points
            // per bucket this caps a channel at 4 × (512 + 64) = 2304 points.
            trace_bucket_windows: (window.len() / self.window_frames).div_ceil(512),
        };
        let outputs = channels
            .map(|(channel, samples)| {
                let mut trace = Vec::new();
                let mut transitions = Vec::new();
                let mut previous = None;
                for (i, segment) in segments.iter().enumerate() {
                    let start = segment.frames.start - window.start;
                    let end = segment.plateau_frames.end - window.start;
                    let points: Vec<_> = (start..end)
                        .step_by(self.window_frames)
                        .map(|offset| {
                            let frames = offset..offset + self.window_frames;
                            Point::detect(
                                window.start + offset,
                                &stimulus[frames.clone()],
                                samples.map(|s| &s[frames]),
                            )
                        })
                        .collect();
                    let current = plateau(&points);
                    if let Some(before) = previous {
                        transitions.push(Transition::analyze(
                            i,
                            segment.frames.start,
                            before,
                            current,
                            &points,
                            detector.resolution_ms,
                        ));
                    }
                    previous = Some(current);
                    for bucket in points.chunks(detector.trace_bucket_windows) {
                        append_bucket(&mut trace, bucket);
                    }
                }
                Output {
                    channel,
                    trace,
                    transitions,
                }
            })
            .collect();
        Capture {
            sample_rate_hz,
            removed_frames,
            settle_frames: window.start,
            frequency_hz: self.frequency_hz,
            phase_rad: 0.0,
            transition_shape: "step",
            repetitions: self.repetitions,
            segments,
            detector,
            timing: Timing {
                plateau: "mean_db_last_complete_windows",
                stable_windows: STABLE_WINDOWS,
                max_span_db: STABLE_SPAN_DB,
                max_monotonic_drift_db: MAX_MONOTONIC_DRIFT_DB,
                min_intermediate_windows: MIN_INTERMEDIATE_WINDOWS,
                min_change_db: MIN_CHANGE_DB,
                search: "step_to_last_complete_window_of_segment",
                crossing: "last_in_direction_linear_db_ms_from_step",
            },
            outputs,
        }
    }
}

#[derive(Serialize)]
pub struct Capture {
    pub sample_rate_hz: u32,
    pub removed_frames: usize,
    pub settle_frames: usize,
    pub frequency_hz: f64,
    /// Sine phase at input frame zero, before settling.
    pub phase_rad: f64,
    pub transition_shape: &'static str,
    pub repetitions: usize,
    pub segments: Vec<Segment>,
    pub detector: Detector,
    pub timing: Timing,
    pub outputs: Vec<Output>,
}

#[derive(Serialize)]
pub struct Segment {
    /// Half-open input-frame ranges. The plateau is the candidate stability window.
    pub frames: Range<usize>,
    pub plateau_frames: Range<usize>,
    pub duration_frames: usize,
    /// None means a silent gap, not 0 dBFS.
    pub level_dbfs_peak: Option<f64>,
}

#[derive(Serialize)]
pub struct Detector {
    pub method: &'static str,
    pub window_frames: usize,
    pub hop_frames: usize,
    pub timestamp: &'static str,
    pub edge_policy: &'static str,
    pub floor_dbfs_rms: f64,
    pub resolution_ms: f64,
    pub trace_bucket_windows: usize,
}

#[derive(Serialize)]
pub struct Timing {
    pub plateau: &'static str,
    pub stable_windows: usize,
    pub max_span_db: f64,
    pub max_monotonic_drift_db: f64,
    pub min_intermediate_windows: usize,
    pub min_change_db: f64,
    pub search: &'static str,
    pub crossing: &'static str,
}

#[derive(Serialize)]
pub struct Output {
    pub channel: &'static str,
    pub trace: Vec<Point>,
    pub transitions: Vec<Transition>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unavailable {
    InvalidAudio,
    BelowInputFloor,
    SilentOutput,
    UnstablePlateau,
    InsufficientChange,
    BelowResolution,
}

impl std::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidAudio => "invalid audio",
            Self::BelowInputFloor => "input below the RMS floor",
            Self::SilentOutput => "silent output",
            Self::UnstablePlateau => "unstable gain plateau",
            Self::InsufficientChange => "gain change below minimum",
            Self::BelowResolution => "insufficient windows between 10% and 90% crossings",
        })
    }
}

#[derive(Clone, Copy, Serialize)]
pub struct Point {
    pub center_frame: f64,
    pub input_dbfs_rms: Option<f64>,
    pub output_dbfs_rms: Option<f64>,
    pub gain_db: Option<f64>,
    pub unavailable: Option<Unavailable>,
}

impl Point {
    fn detect(start: usize, input: &[f32], output: Option<&[f32]>) -> Self {
        let rms = |samples: &[f32]| {
            measure(samples)
                .map(|m| m.rms_dbfs)
                .filter(|db| db.is_finite())
        };
        let input_dbfs_rms = rms(input);
        let output_dbfs_rms = output.and_then(rms);
        let gain = match (input_dbfs_rms, output_dbfs_rms) {
            _ if output.is_none() => Err(Unavailable::InvalidAudio),
            (Some(x), y) if x >= FLOOR_DBFS_RMS => {
                y.map(|y| y - x).ok_or(Unavailable::SilentOutput)
            }
            _ => Err(Unavailable::BelowInputFloor),
        };
        Self {
            center_frame: start as f64 + input.len() as f64 / 2.0,
            input_dbfs_rms,
            output_dbfs_rms,
            gain_db: gain.ok(),
            unavailable: gain.err(),
        }
    }

    fn gain(&self) -> Result<f64, Unavailable> {
        self.gain_db.ok_or_else(|| self.unavailable.unwrap())
    }
}

// Bound evidence, never timing. Keep extrema in time order; a bucket containing
// any missing reference is a gap, so the plot cannot bridge hidden silence.
fn append_bucket(trace: &mut Vec<Point>, points: &[Point]) {
    let (mut lo, mut hi) = (0, 0);
    for (i, p) in points.iter().enumerate() {
        if p.gain_db.is_none() {
            trace.push(*p);
            return;
        }
        if p.gain_db < points[lo].gain_db {
            lo = i;
        }
        if p.gain_db > points[hi].gain_db {
            hi = i;
        }
    }
    let mut previous = None;
    for i in [0, lo.min(hi), lo.max(hi), points.len() - 1] {
        if previous != Some(i) {
            trace.push(points[i]);
        }
        previous = Some(i);
    }
}

fn plateau(points: &[Point]) -> Result<f64, Unavailable> {
    let mut gains = [0.; STABLE_WINDOWS];
    for (gain, p) in gains
        .iter_mut()
        .zip(points.last_chunk::<STABLE_WINDOWS>().unwrap())
    {
        *gain = p.gain()?;
    }
    // A slow ramp can fit inside the ripple band without ever leveling off.
    let lo = gains.into_iter().fold(f64::INFINITY, f64::min);
    let hi = gains.into_iter().fold(f64::NEG_INFINITY, f64::max);
    let monotonic = gains.is_sorted() || gains.is_sorted_by(|a, b| a >= b);
    if hi - lo > STABLE_SPAN_DB || (monotonic && hi - lo > MAX_MONOTONIC_DRIFT_DB) {
        return Err(Unavailable::UnstablePlateau);
    }
    Ok(gains.iter().sum::<f64>() / STABLE_WINDOWS as f64)
}

/// Direction of the stimulus step, not the sign of the gain change.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Edge {
    Attack,
    Release,
}

impl Edge {
    // Measurement v1 records a boolean; suite selectors use the named edge.
    fn serialize_attack<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bool(*self == Self::Attack)
    }
}

impl std::fmt::Display for Edge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Attack => "attack",
            Self::Release => "release",
        })
    }
}

#[derive(Serialize)]
pub struct Transition {
    pub repetition: usize,
    #[serde(rename = "attack", serialize_with = "Edge::serialize_attack")]
    pub edge: Edge,
    pub step_frame: usize,
    pub before_db: Option<f64>,
    pub after_db: Option<f64>,
    /// Both crossings are relative to step_frame, not the start of the render.
    pub crossing_10_ms: Option<f64>,
    pub crossing_90_ms: Option<f64>,
    pub duration_ms: Option<f64>,
    pub overshoot_db: Option<f64>,
    pub unavailable: Option<Unavailable>,
}

impl Transition {
    fn analyze(
        index: usize,
        step_frame: usize,
        before: Result<f64, Unavailable>,
        after: Result<f64, Unavailable>,
        points: &[Point],
        resolution_ms: f64,
    ) -> Self {
        let mut result = Self {
            repetition: index.div_ceil(2),
            edge: if index % 2 == 1 {
                Edge::Attack
            } else {
                Edge::Release
            },
            step_frame,
            before_db: before.ok(),
            after_db: after.ok(),
            crossing_10_ms: None,
            crossing_90_ms: None,
            duration_ms: None,
            overshoot_db: None,
            unavailable: before.err().or(after.err()),
        };
        if let (Ok(g0), Ok(g1)) = (before, after) {
            result.unavailable = result.measure(g0, g1, points, resolution_ms).err();
        }
        result
    }

    fn measure(
        &mut self,
        g0: f64,
        g1: f64,
        points: &[Point],
        resolution_ms: f64,
    ) -> Result<(), Unavailable> {
        let change = g1 - g0;
        if change.abs() < MIN_CHANGE_DB {
            return Err(Unavailable::InsufficientChange);
        }
        // In normalized dB progress, g0 + p * (g1 - g0) always crosses upward.
        // Anchor g0 at the step. Replace a crossing only after falling back
        // below it; a touch followed by a flat run counts at first contact.
        let (mut prev, mut time) = (0.0, 0.0);
        let mut crossings = [None, None];
        let mut intermediate = 0;
        let mut overshoot = 0.0_f64;
        for (i, point) in points.iter().enumerate() {
            let gain = point.gain()?;
            let progress = (gain - g0) / change;
            let now = i as f64 + 0.5;
            // One mixed RMS window can turn an instantaneous jump into two
            // interpolated crossings more than a hop apart. Count independent
            // observations only after the last retreat below 10%.
            if progress < 0.1 {
                intermediate = 0;
            } else if progress > 0.1 && progress < 0.9 {
                intermediate += 1;
            }
            for (p, crossing) in [0.1, 0.9].into_iter().zip(&mut crossings) {
                if prev < p && progress >= p {
                    *crossing = Some(time + (now - time) * (p - prev) / (progress - prev));
                }
            }
            overshoot = overshoot.max((gain - g1) * change.signum());
            (prev, time) = (progress, now);
        }
        self.overshoot_db = Some(overshoot);
        let [Some(t10), Some(t90)] = crossings else {
            return Err(Unavailable::UnstablePlateau);
        };
        if t90 - t10 < 1.0 || intermediate < MIN_INTERMEDIATE_WINDOWS {
            return Err(Unavailable::BelowResolution);
        }
        self.crossing_10_ms = Some(t10 * resolution_ms);
        self.crossing_90_ms = Some(t90 * resolution_ms);
        self.duration_ms = Some((t90 - t10) * resolution_ms);
        Ok(())
    }
}

impl Capture {
    pub fn transition(&self, channel: &str, repetition: usize, edge: Edge) -> Option<&Transition> {
        self.outputs
            .iter()
            .find(|o| o.channel == channel)?
            .transitions
            .iter()
            .find(|t| t.repetition == repetition && t.edge == edge)
    }

    pub fn print(&self) {
        let d = &self.detector;
        println!(
            "  sine {} Hz, phase 0 rad at frame 0, steps after {} settling frames · removed {} frames",
            self.frequency_hz, self.settle_frames, self.removed_frames
        );
        println!(
            "  matched rectangular RMS · window {} frames, hop {} frames, center timestamp · resolution {:.6} ms · input floor {} dBFS RMS",
            d.window_frames, d.hop_frames, d.resolution_ms, d.floor_dbfs_rms
        );
        println!(
            "  plateau: mean gain in dB over last {STABLE_WINDOWS} complete windows per segment · max span {STABLE_SPAN_DB} dB · max monotonic drift {MAX_MONOTONIC_DRIFT_DB} dB · minimum change {MIN_CHANGE_DB} dB"
        );
        for s in &self.segments {
            let level = s
                .level_dbfs_peak
                .map_or_else(|| "silence".into(), |db| format!("{db} dBFS peak"));
            println!(
                "    frames {:?} ({} frames): {level} · plateau {:?}",
                s.frames, s.duration_frames, s.plateau_frames
            );
        }
        println!(
            "  last directed crossings in segment, linearly interpolated in dB · at least {MIN_INTERMEDIATE_WINDOWS} intermediate windows · times from each step"
        );
        let db = |v: Option<f64>| v.map_or_else(|| "n/a".to_owned(), |v| format!("{v:.3} dB"));
        for row in &self.outputs {
            for t in &row.transitions {
                let kind = t.edge;
                print!(
                    "  {} #{} {kind} at frame {}: {} → {} · overshoot {} · ",
                    row.channel,
                    t.repetition,
                    t.step_frame,
                    db(t.before_db),
                    db(t.after_db),
                    db(t.overshoot_db)
                );
                if let Some(reason) = t.unavailable {
                    println!("unavailable: {reason}");
                } else if let (Some(a), Some(b), Some(dt)) =
                    (t.crossing_10_ms, t.crossing_90_ms, t.duration_ms)
                {
                    println!("10% {a:.4} ms, 90% {b:.4} ms, interval {dt:.4} ms");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Direct gain observations at the centers of 48-frame windows, 48 kHz.
    fn transition(start: f64, gains: impl IntoIterator<Item = f64>) -> Transition {
        let points: Vec<_> = gains
            .into_iter()
            .enumerate()
            .map(|(i, gain)| Point {
                center_frame: (48 * i + 24) as f64,
                input_dbfs_rms: Some(-15.),
                output_dbfs_rms: Some(-15. + gain),
                gain_db: Some(gain),
                unavailable: None,
            })
            .collect();
        Transition::analyze(1, 0, Ok(start), plateau(&points), &points, 1.)
    }

    #[test]
    fn db_crossings_interpolate_in_either_direction_from_the_measured_baseline() {
        for (g0, g1, ramp_ms) in [
            (0., -10., 50.),
            (-10., 0., 100.),
            (-5., -15., 50.),
            (-15., -5., 100.),
        ] {
            let t = transition(
                g0,
                (0..120).map(|i| {
                    let progress = ((f64::from(i) + 0.5) / ramp_ms).min(1.);
                    g0 + (g1 - g0) * progress
                }),
            );
            assert_eq!(t.unavailable, None);
            assert!((t.crossing_10_ms.unwrap() - 0.1 * ramp_ms).abs() < 1e-10);
            assert!((t.crossing_90_ms.unwrap() - 0.9 * ramp_ms).abs() < 1e-10);
            assert!((t.duration_ms.unwrap() - 0.8 * ramp_ms).abs() < 1e-10);
            assert_eq!(t.overshoot_db, Some(0.));
        }
    }

    #[test]
    fn use_last_directed_recrossings_not_early_noise_or_maximum_excursion() {
        // Early touches of -1 and -9 are both followed by retreats. Final
        // crossings are halfway between centers at 2.5/3.5 and 6.5/7.5 ms.
        let t = transition(
            0.,
            [
                0., -1.1, -0.8, -1.2, -5., -9.2, -8.8, -9.2, -12., -10., -10., -10., -10., -10.,
            ],
        );
        assert!((t.crossing_10_ms.unwrap() - 3.).abs() < 1e-10);
        assert!((t.crossing_90_ms.unwrap() - 7.).abs() < 1e-10);
        assert!((t.duration_ms.unwrap() - 4.).abs() < 1e-10);
        assert_eq!(t.overshoot_db, Some(2.));
    }

    #[test]
    fn plateaus_allow_ripple_but_not_sustained_drift_in_either_direction() {
        for sign in [-1., 1.] {
            let end = |tail: [f64; 5]| transition(0., tail.map(|db| sign * db)).after_db;
            assert!(end([10., 10.02, 10.04, 10.06, 10.08]).is_none());
            assert!(end([10., 10.02, 10.02, 10.06, 10.08]).is_none());
            assert!(end([10., 10.04, 10.02, 10.06, 10.08]).is_some());
            assert!(end([10., 10.001, 10.002, 10.003, 10.004]).is_some());
        }
    }

    #[test]
    fn a_retreat_below_ten_percent_discards_earlier_intermediate_windows() {
        let t = transition(0., [-2., -5., 0., -3., -10., -10., -10., -10., -10.]);
        assert_eq!(t.unavailable, Some(Unavailable::BelowResolution));
        assert!(t.duration_ms.is_none());
    }

    #[test]
    fn detector_gap_inside_the_search_invalidates_otherwise_stable_timing() {
        let mut points: Vec<_> = (0..15)
            .map(|i| {
                let gain = 10_f32.powf(-0.05 * i.min(10) as f32);
                Point::detect(48 * i, &[1.; 48], Some(&[gain; 48]))
            })
            .collect();
        points[6] = Point::detect(48 * 6, &[0.; 48], Some(&[1.; 48]));
        let t = Transition::analyze(1, 0, Ok(0.), plateau(&points), &points, 1.);
        assert!(t.before_db.is_some() && t.after_db.is_some());
        assert_eq!(t.unavailable, Some(Unavailable::BelowInputFloor));
        assert!(t.duration_ms.is_none() && t.overshoot_db.is_none());
    }
}
