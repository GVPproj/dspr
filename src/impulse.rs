//! Detect signed events in the input timebase. The caller validates the entire
//! raw render and removes declared latency exactly once, before this analysis.

mod echoes;
pub(crate) use echoes::spacing;
pub use echoes::{Echoes, Kind, Reason, RepeatFit, Tap};

use crate::host::Diagnostic;
use clap::Args;
use serde::{Serialize, Serializer};
use std::ops::Range;

#[derive(Args, Clone, Copy, Debug, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Impulse {
    /// Zeros inside the measurement window before the impulse, after settling.
    #[arg(long, default_value_t = 0)]
    pub offset_frames: usize,
    /// Signed linear sample value, nonzero and within [-1, 1].
    #[arg(long, allow_hyphen_values = true, default_value_t = 0.5)]
    #[serde(serialize_with = "serialize_sample")]
    pub amplitude: f64,
    /// Absolute output floor for arrival, tail and taps (linear; set above noise).
    #[arg(long, default_value_t = 0.00001)]
    pub threshold: f32,
    /// Quiet samples required after the last crossing for a tail duration, not a limit on later echoes.
    #[arg(long, default_value_t = 16)]
    pub hold_frames: usize,
}

// v1 reports the float32 stimulus, not the higher-precision request.
pub(crate) fn serialize_sample<S: Serializer>(
    amplitude: &f64,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_f32(*amplitude as f32)
}

impl std::fmt::Display for Impulse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "impulse {} linear, arrival |output| ≥ {}, {}-frame hold",
            self.sample(),
            self.threshold,
            self.hold_frames
        )
    }
}

impl Impulse {
    pub(crate) fn sample(self) -> f32 {
        self.amplitude as f32
    }

    pub(crate) fn validate(self, frames: usize) -> Result<(), Diagnostic> {
        if self.offset_frames >= frames {
            return Err(Diagnostic::invalid(
                "invalid_placement",
                format!("expected --offset-frames below the {frames}-frame capture budget"),
            ));
        }
        if !(-1.0..=1.0).contains(&self.amplitude) || self.sample() == 0.0 {
            return Err(Diagnostic::invalid(
                "invalid_level",
                "expected 0 < |amplitude| <= 1",
            ));
        }
        if !self.threshold.is_finite() || self.threshold <= 0.0 {
            return Err(Diagnostic::invalid(
                "invalid_threshold",
                "expected a finite positive threshold",
            ));
        }
        if self.hold_frames == 0 {
            return Err(Diagnostic::invalid(
                "invalid_hold",
                "expected at least one hold frame",
            ));
        }
        Ok(())
    }

    pub(crate) fn analyze<'a>(
        self,
        window: Range<usize>,
        sample_rate_hz: u32,
        removed_frames: usize,
        channels: impl Iterator<Item = (&'static str, Option<&'a [f32]>)>,
    ) -> Capture {
        let stimulus_frame = window.start + self.offset_frames;
        let tap_separation_frames = sample_rate_hz.div_ceil(1000) as usize;
        let outputs = channels
            .map(|(channel, samples)| {
                let missing = |status| Output {
                    channel,
                    status,
                    arrival: None,
                    peak: None,
                    tail: None,
                    echoes: None,
                };
                let Some(samples) = samples else {
                    return missing(Status::InvalidAudio);
                };
                let Some(first) = samples.iter().position(|y| y.abs() >= self.threshold) else {
                    return missing(Status::BelowThreshold);
                };
                let marker = |i: usize| {
                    let frame = window.start + i;
                    let delay_frames = frame as i64 - stimulus_frame as i64;
                    Marker {
                        frame,
                        delay_frames,
                        delay_ms: delay_frames as f64 * 1000.0 / f64::from(sample_rate_hz),
                        amplitude: samples[i],
                    }
                };
                let mut events = Vec::new();
                let mut cluster = Tap::new(marker(first), self.sample());
                let mut peak = first;
                let mut last = first;
                let mut post_peak: Option<usize> = None;
                for (i, sample) in samples.iter().enumerate().skip(first + 1) {
                    let magnitude = sample.abs();
                    if magnitude >= self.threshold {
                        if i - last > tap_separation_frames {
                            events.push(cluster);
                            cluster = Tap::new(marker(i), self.sample());
                        } else {
                            cluster.merge(marker(i), self.sample());
                        }
                        last = i;
                    }
                    // Keep earlier ties. A new peak changes where ringing starts.
                    if magnitude > samples[peak].abs() {
                        peak = i;
                        post_peak = None;
                    } else if magnitude > post_peak.map_or(0.0, |p| samples[p].abs()) {
                        post_peak = Some(i);
                    }
                }
                events.push(cluster);

                // Later echoes reset the hold. Quiet frames never extend the lower bound.
                let quiet_frames = samples.len() - last - 1;
                let observed = last + 1 - first;
                let length = if quiet_frames >= self.hold_frames {
                    Length::Complete {
                        duration_frames: observed,
                    }
                } else {
                    Length::Truncated {
                        lower_bound_frames: observed,
                    }
                };
                let tail = Tail {
                    length,
                    post_peak: post_peak.map(marker),
                    last_active: marker(last),
                    decay_db: 20.0
                        * (f64::from(samples[last]).abs() / f64::from(samples[peak]).abs()).log10(),
                    quiet_frames,
                };
                Output {
                    channel,
                    status: Status::Detected,
                    arrival: Some(marker(first)),
                    peak: Some(marker(peak)),
                    tail: Some(tail),
                    echoes: Some(Echoes::analyze(
                        events,
                        quiet_frames,
                        tap_separation_frames,
                        sample_rate_hz,
                    )),
                }
            })
            .collect();
        Capture {
            stimulus_frame,
            capture_frames: window.len(),
            removed_frames,
            detection: "first_abs_at_or_above_threshold",
            tap_separation_frames,
            outputs,
        }
    }
}

#[derive(Serialize)]
pub struct Capture {
    /// Also the total zero pre-roll: settling plus offset.
    pub stimulus_frame: usize,
    pub capture_frames: usize,
    pub removed_frames: usize,
    pub detection: &'static str,
    /// Minimum consecutive subthreshold frames separating two clusters.
    pub tap_separation_frames: usize,
    pub outputs: Vec<Output>,
}

#[derive(Serialize)]
pub struct Output {
    pub channel: &'static str,
    pub status: Status,
    pub arrival: Option<Marker>,
    pub peak: Option<Marker>,
    pub tail: Option<Tail>,
    pub echoes: Option<Echoes>,
}

impl Output {
    pub(crate) fn repeat_fit(&self) -> Option<&RepeatFit> {
        self.echoes.as_ref()?.fit.as_ref()
    }

    /// A single cluster still uses the original threshold hold. With distinct
    /// events, the hold can fall in a gap shorter than the observed interval.
    pub(crate) fn tail_may_repeat(&self) -> bool {
        self.echoes
            .as_ref()
            .is_some_and(|e| e.events.len() > 1 && e.capture_limited)
    }

    pub(crate) fn completed_duration_frames(&self) -> Option<usize> {
        match self.tail.as_ref()?.length {
            Length::Complete { duration_frames } => Some(duration_frames),
            Length::Truncated { .. } => None,
        }
    }
}

#[derive(Serialize)]
pub struct Tail {
    #[serde(flatten)]
    pub length: Length,
    /// Largest nonzero sample strictly after the peak (including subthreshold ringing).
    pub post_peak: Option<Marker>,
    pub last_active: Marker,
    /// Last active magnitude relative to the peak, not a fitted decay rate.
    pub decay_db: f64,
    pub quiet_frames: usize,
}

/// From arrival through the last sample at or above threshold, inclusive.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Length {
    Complete { duration_frames: usize },
    Truncated { lower_bound_frames: usize },
}

impl std::fmt::Display for Tail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (status, count) = match self.length {
            Length::Complete { duration_frames } => ("complete: ", duration_frames),
            Length::Truncated { lower_bound_frames } => ("truncated: ≥", lower_bound_frames),
        };
        let unit = |n| if n == 1 { "frame" } else { "frames" };
        write!(
            f,
            "tail {status}{count} {} · last active {} ({:.3} dB vs peak) · {} quiet {}",
            unit(count),
            self.last_active.frame,
            self.decay_db,
            self.quiet_frames,
            unit(self.quiet_frames)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Detected,
    BelowThreshold,
    InvalidAudio,
}

#[derive(Clone, Copy, Serialize)]
pub struct Marker {
    pub frame: usize,
    pub delay_frames: i64,
    pub delay_ms: f64,
    pub amplitude: f32,
}

impl std::fmt::Display for Marker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} at frame {} ({:+} frames, {:+.6} ms)",
            self.amplitude, self.frame, self.delay_frames, self.delay_ms
        )
    }
}

impl Capture {
    pub(crate) fn output(&self, channel: &str) -> Option<&Output> {
        self.outputs.iter().find(|o| o.channel == channel)
    }

    pub fn print(&self) {
        println!(
            "  stimulus frame {}, capture {} frames, removed {} frames · tap separation {} quiet frames",
            self.stimulus_frame,
            self.capture_frames,
            self.removed_frames,
            self.tap_separation_frames
        );
        for row in &self.outputs {
            print!("  {}: ", row.channel);
            match (row.arrival, row.peak) {
                (Some(first), Some(peak)) => println!("arrival {first}, peak {peak}"),
                _ if row.status == Status::InvalidAudio => println!("invalid audio"),
                _ => println!("no arrival at or above threshold"),
            }
            if let Some(tail) = &row.tail {
                print!("    {tail}");
                match tail.post_peak {
                    Some(ring) => println!(" · post-peak {ring}"),
                    None => println!(" · no post-peak signal observed"),
                }
            }
            if let Some(echoes) = &row.echoes {
                echoes.print();
            }
        }
    }
}
