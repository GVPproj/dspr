//! Windowed residuals use the same observation checks and compensated audio as
//! the global null. Frame numbers are absolute input time, including settling.

use super::{Observation, residual, validate_pair};
use crate::host::Diagnostic;
use crate::measurement::{Levels, measure, measure_f64};
use crate::probe::Layout;
use serde::Serialize;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Serialize)]
pub struct WindowSpec {
    pub window_frames: usize,
    pub hop_frames: usize,
    pub residual_threshold_dbfs: f64,
}

impl WindowSpec {
    pub(super) fn validate(self, frames: usize) -> Result<(), Diagnostic> {
        if !(1..=2_880_000).contains(&self.window_frames)
            || !(1..=self.window_frames).contains(&self.hop_frames)
            || !self.residual_threshold_dbfs.is_finite()
        {
            return Err(Diagnostic::invalid(
                "invalid_window",
                "expected 1 ≤ hop ≤ window ≤ 2880000 frames and a finite residual threshold (dBFS RMS)",
            ));
        }
        let count = frames.div_ceil(self.hop_frames);
        if count > 8192 || count.saturating_mul(self.window_frames.min(frames)) > 28_800_000 {
            return Err(Diagnostic::invalid(
                "invalid_window",
                "increase --hop-frames: at most 8192 windows and 28800000 windowed frames per channel",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Serialize)]
pub struct Windows {
    #[serde(flatten)]
    pub spec: WindowSpec,
    pub channels: Vec<Divergence>,
    pub rows: Vec<Window>,
    pub stereo_unavailable: Option<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct Divergence {
    pub channel: &'static str,
    /// Start of the first window strictly above the threshold, if any.
    pub first_above_frame: Option<usize>,
    /// Earliest maximum residual RMS, including partial windows.
    pub worst_frame: usize,
    pub worst_rms: f64,
}

#[derive(Debug, Serialize)]
pub struct Window {
    pub frames: Range<usize>,
    pub partial: bool,
    pub channels: Vec<WindowChannel>,
    pub stereo: Option<Stereo>,
}

#[derive(Debug, Serialize)]
pub struct Stereo {
    pub reference: MidSide,
    pub candidate: MidSide,
    pub residual: MidSide,
}

#[derive(Debug, Serialize)]
pub struct MidSide {
    pub mid: Levels,
    pub side: Levels,
    /// Linear RMS ratio. Silent side with non-silent mid is exactly zero.
    pub side_mid_ratio: Option<f64>,
    pub unavailable: Option<&'static str>,
}

fn mid_side(frames: Range<usize>, sample: impl Fn(usize, usize) -> f64) -> MidSide {
    let level = |sign: f64| {
        measure_f64(
            frames
                .clone()
                .map(|i| (sample(0, i) + sign * sample(1, i)) / 2.),
        )
        .expect("validated window")
    };
    let mid = level(1.);
    let side = level(-1.);
    MidSide {
        mid,
        side,
        side_mid_ratio: (!mid.silent).then(|| side.rms / mid.rms),
        unavailable: mid.silent.then_some("silent_mid"),
    }
}

#[derive(Debug, Serialize)]
pub struct WindowChannel {
    pub channel: &'static str,
    pub reference: Levels,
    pub candidate: Levels,
    pub residual: Levels,
}

/// Compare all windows starting inside the common measurement, retaining the
/// actual support (no padding) even when the last windows overlap.
pub fn compare_windows(
    reference: &Observation<'_>,
    candidate: &Observation<'_>,
    spec: WindowSpec,
) -> Result<Windows, Diagnostic> {
    validate_pair(reference, candidate)?;
    spec.validate(reference.measurement.len())?;
    Ok(measure_valid_pair(reference, candidate, spec))
}

pub(super) fn measure_valid_pair(
    reference: &Observation<'_>,
    candidate: &Observation<'_>,
    spec: WindowSpec,
) -> Windows {
    let mut channels: Vec<_> = reference
        .layout
        .channels()
        .iter()
        .map(|&channel| Divergence {
            channel,
            first_above_frame: None,
            worst_frame: reference.measurement.start,
            worst_rms: 0.,
        })
        .collect();
    let mut rows = Vec::new();
    let mono = reference.layout == Layout::Mono;
    for frames in crate::windows::ranges(
        reference.measurement.clone(),
        spec.window_frames,
        spec.hop_frames,
    ) {
        let levels = channels
            .iter_mut()
            .enumerate()
            .map(|(i, summary)| {
                let a = &reference.channels[i].output[frames.clone()];
                let b = &candidate.channels[i].output[frames.clone()];
                let residual = residual(a, b);
                if residual.rms_dbfs > spec.residual_threshold_dbfs {
                    summary.first_above_frame.get_or_insert(frames.start);
                }
                if residual.rms > summary.worst_rms {
                    summary.worst_frame = frames.start;
                    summary.worst_rms = residual.rms;
                }
                WindowChannel {
                    channel: summary.channel,
                    reference: measure(a).expect("validated window"),
                    candidate: measure(b).expect("validated window"),
                    residual,
                }
            })
            .collect();
        let stereo = (!mono).then(|| {
            let a = |ch: usize, i: usize| f64::from(reference.channels[ch].output[i]);
            let b = |ch: usize, i: usize| f64::from(candidate.channels[ch].output[i]);
            Stereo {
                reference: mid_side(frames.clone(), a),
                candidate: mid_side(frames.clone(), b),
                residual: mid_side(frames.clone(), |ch, i| b(ch, i) - a(ch, i)),
            }
        });
        rows.push(Window {
            partial: frames.len() < spec.window_frames,
            frames,
            channels: levels,
            stereo,
        });
    }
    Windows {
        spec,
        channels,
        rows,
        stereo_unavailable: mono.then_some("mono"),
    }
}
