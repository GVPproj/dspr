//! Compare samples or paired response and distortion readings in input time.
//! The caller removes declared latency once. Never match gain or shift outputs
//! to improve agreement; a reported group delay is not a correction.

mod delay;
mod diff;
mod distortion;
mod mapping;
mod plot;
mod response;
mod run;
pub mod spectrum;
mod trace;
mod window;

pub use delay::*;
pub use diff::{Diff, DiffReport};
pub use trace::*;
pub use window::*;

use response::Response;
pub use run::{Comparison, Report};
use run::{Kind, Point};

use crate::host::Diagnostic;
use crate::measurement::{Levels, measure, measure_f64};
use crate::probe::{self, Layout};
use serde::Serialize;
use std::ops::Range;

/// A signed metric difference in the readings' own scale. Keep the missing
/// side and its reason even when the other measurement succeeded.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Reading {
    pub reference: Option<f64>,
    pub candidate: Option<f64>,
    pub delta: Option<f64>,
    pub reference_unavailable: Option<&'static str>,
    pub candidate_unavailable: Option<&'static str>,
}

impl Reading {
    fn new(
        reference: Option<f64>,
        candidate: Option<f64>,
        a: &'static str,
        b: &'static str,
    ) -> Self {
        Self {
            reference,
            candidate,
            delta: candidate.zip(reference).map(|(b, a)| b - a),
            reference_unavailable: reference.is_none().then_some(a),
            candidate_unavailable: candidate.is_none().then_some(b),
        }
    }
}

/// One observation, with half-open windows in frames from the start of the input.
/// The caller validates the stimulus samples; comparison checks their fingerprint,
/// not the source filename, generator settings or encoded file bytes.
#[derive(Clone)]
pub struct Observation<'a> {
    /// Caller-supplied SHA-256 hex digest of the entire stimulus, including
    /// settling, as interleaved little-endian f32 samples in layout order.
    pub sample_sha256: &'a str,
    pub sample_rate_hz: u32,
    pub layout: Layout,
    /// Total stimulus length, even if measurement ends before the last frame.
    pub frames: usize,
    pub settling: Range<usize>,
    pub measurement: Range<usize>,
    /// Exactly one channel per layout entry, in layout order.
    pub channels: Vec<Channel<'a>>,
}

#[derive(Clone, Copy)]
pub struct Channel<'a> {
    /// One output sample per input frame, excluding latency prefix and tail.
    pub output: &'a [f32],
    /// Unrounded readings from probe analysis for this measurement window.
    /// Levels and finite gain must agree with the samples; unavailable gain stays unavailable.
    pub metrics: &'a probe::Channel,
}

#[derive(Debug, Serialize)]
pub struct ChannelComparison {
    pub channel: &'static str,
    /// Levels of candidate minus reference, with 1.0 as full scale. Exact
    /// silence reads as −∞ dBFS (`null` in JSON).
    pub residual: Levels,
    /// Output peak and RMS (linear and dB differences), signed DC and RMS gain.
    pub deltas: [Delta; 6],
}

/// Difference of like readings, not a reading of the residual. Differences
/// between dBFS levels are in dB. Missing or non-finite readings yield `None`.
#[derive(Debug, Serialize)]
pub struct Delta {
    pub metric: &'static str,
    pub unit: &'static str,
    pub value: Option<f64>,
}

impl Observation<'_> {
    fn validate_shape(&self) -> Result<(), Diagnostic> {
        if self.sample_sha256.len() != 64
            || !self.sample_sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(Diagnostic::invalid(
                "invalid_stimulus",
                "expected a SHA-256 sample fingerprint",
            ));
        }
        if self.sample_rate_hz == 0 {
            return Err(Diagnostic::invalid(
                "invalid_sample_rate",
                "expected a positive sample rate",
            ));
        }
        if self.settling.start > self.settling.end
            || self.settling.end > self.measurement.start
            || self.measurement.is_empty()
            || self.measurement.end > self.frames
        {
            return Err(Diagnostic::invalid(
                "unavailable_window",
                "invalid settling or measurement window",
            ));
        }
        let names = self.layout.channels();
        if self.channels.len() != names.len() {
            return Err(Diagnostic::invalid(
                "invalid_layout",
                "unexpected output channel count",
            ));
        }
        for (channel, &name) in self.channels.iter().zip(names) {
            if channel.metrics.channel != name {
                return Err(Diagnostic::invalid(
                    "invalid_layout",
                    format!("expected channel {name}"),
                ));
            }
            if channel.output.len() != self.frames {
                return Err(Diagnostic::invalid(
                    "unavailable_window",
                    format!("expected {} output frames on {name}", self.frames),
                ));
            }
        }
        Ok(())
    }
}

impl Channel<'_> {
    fn validate_readings(&self, window: Range<usize>) -> Result<(), Diagnostic> {
        let metrics = self.metrics;
        let name = metrics.channel;
        if metrics.non_finite_count != 0 || self.output.iter().any(|x| !x.is_finite()) {
            return Err(Diagnostic {
                kind: "invalid_audio",
                message: format!("non-finite audio on {name}"),
                exit: 1,
            });
        }
        let levels = measure(&self.output[window]).expect("nonempty finite window");
        if metrics.output.is_some_and(|reported| reported != levels)
            || metrics
                .gain_db
                .filter(|gain| gain.is_finite())
                .is_some_and(|gain| Some(gain) != levels.rms_gain_db_from(&metrics.input))
        {
            return Err(Diagnostic::invalid(
                "inconsistent_metrics",
                format!("readings do not match the measurement window on {name}"),
            ));
        }
        Ok(())
    }
}

/// Compare outputs sample for sample over the same nonempty measurement window.
/// Both observations must contain complete, finite audio, including settling.
/// Returns results in layout order; all signed differences are candidate − reference.
pub fn compare(
    reference: &Observation<'_>,
    candidate: &Observation<'_>,
) -> Result<Vec<ChannelComparison>, Diagnostic> {
    validate_pair(reference, candidate)?;
    let window = reference.measurement.clone();
    Ok(reference
        .channels
        .iter()
        .zip(&candidate.channels)
        .map(|(a, b)| ChannelComparison {
            channel: a.metrics.channel,
            residual: residual(&a.output[window.clone()], &b.output[window.clone()]),
            deltas: deltas(a.metrics, b.metrics),
        })
        .collect())
}

fn validate_pair(
    reference: &Observation<'_>,
    candidate: &Observation<'_>,
) -> Result<(), Diagnostic> {
    let mismatch =
        |field| Diagnostic::invalid("incompatible_observations", format!("different {field}"));
    if !reference
        .sample_sha256
        .eq_ignore_ascii_case(candidate.sample_sha256)
    {
        return Err(mismatch("stimulus samples"));
    }
    if reference.sample_rate_hz != candidate.sample_rate_hz {
        return Err(mismatch("sample rates"));
    }
    if reference.layout != candidate.layout {
        return Err(mismatch("channel layouts"));
    }
    if reference.frames != candidate.frames {
        return Err(mismatch("frame counts"));
    }
    if reference.settling != candidate.settling || reference.measurement != candidate.measurement {
        return Err(mismatch("input-time windows"));
    }
    reference.validate_shape()?;
    candidate.validate_shape()?;
    if reference
        .channels
        .iter()
        .zip(&candidate.channels)
        .any(|(a, b)| a.metrics.input != b.metrics.input)
    {
        return Err(mismatch("input readings"));
    }

    let window = reference.measurement.clone();
    // A bad reading (exit 2) takes precedence over invalid audio (exit 1)
    // regardless of observation or channel order.
    if let Some(error) = reference
        .channels
        .iter()
        .chain(&candidate.channels)
        .filter_map(|channel| channel.validate_readings(window.clone()).err())
        .max_by_key(|error| error.exit)
    {
        return Err(error);
    }
    Ok(())
}

// Widen before subtracting so even opposite finite f32 extrema stay finite.
fn residual(reference: &[f32], candidate: &[f32]) -> Levels {
    measure_f64(
        reference
            .iter()
            .zip(candidate)
            .map(|(&a, &b)| f64::from(b) - f64::from(a)),
    )
    .expect("validated nonempty window of finite float32 samples")
}

fn deltas(reference: &probe::Channel, candidate: &probe::Channel) -> [Delta; 6] {
    let delta = |metric, unit, a: Option<f64>, b: Option<f64>| Delta {
        metric,
        unit,
        value: b.zip(a).map(|(b, a)| b - a).filter(|v| v.is_finite()),
    };
    let level = |metric, unit, read: fn(Levels) -> f64| {
        delta(
            metric,
            unit,
            reference.output.map(read),
            candidate.output.map(read),
        )
    };
    [
        level("peak", "linear", |l| l.peak),
        level("rms", "linear", |l| l.rms),
        level("peak_dbfs", "dB", |l| l.peak_dbfs),
        level("rms_dbfs", "dB", |l| l.rms_dbfs),
        level("dc_offset", "linear", |l| l.dc_offset),
        delta("gain_db", "dB", reference.gain_db, candidate.gain_db),
    ]
}
