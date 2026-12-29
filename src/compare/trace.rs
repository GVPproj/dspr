//! Join input-time evidence, not inferred track identities or cycle fits.
use super::Reading;
use crate::{host::Diagnostic, probe::Analysis};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceMetric {
    DeviationHz,
    AmplitudePeak,
    PhaseRad,
    MotionPeakLagFrames,
    MotionSignedReturnLagFrames,
    TrajectoryLagFrames,
}

impl TraceMetric {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::DeviationHz => "Pitch deviation (Hz)",
            Self::AmplitudePeak => "Amplitude (peak)",
            Self::PhaseRad => "Phase (rad)",
            Self::MotionPeakLagFrames => "Pulse peak lag only (frames)",
            Self::MotionSignedReturnLagFrames => "Signed pulse return lag (frames)",
            Self::TrajectoryLagFrames => "Trajectory lag (frames)",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Trace {
    pub input: &'static str,
    pub channel: &'static str,
    pub metric: TraceMetric,
    pub total: usize,
    pub eligible: usize,
    pub matched: usize,
    pub coverage_ok: bool,
    pub errors: Option<Errors>,
    pub rows: Vec<TraceRow>,
}

#[derive(Debug, Serialize)]
pub struct TraceRow {
    pub frame: usize,
    pub eligible: bool,
    pub reading: Reading,
}

#[derive(Debug, Serialize)]
pub struct Errors {
    pub median_abs: f64,
    pub p95_abs: f64,
    pub worst_abs: f64,
    pub worst_frame: usize,
}

type Value = Result<f64, Missing>;

// Only shared geometric edges are ineligible, never weak evidence.
#[derive(Clone, Copy, PartialEq)]
enum Missing {
    Timestamp,
    DerivativeEdge,
    Truncated,
    UnsupportedPhase,
    PhaseGap,
    Lag,
    Crossing,
    Indistinguishable,
    InsufficientLookahead,
    Periodic,
    Silent,
    NonFinite,
    Weak,
    Ambiguous,
    PromptOnly,
    NoPeak,
    CompetingPeaks,
    SignedReturn(crate::motion::ReturnReason),
    Overlap,
    WeakInput,
}
impl Missing {
    fn reason(self) -> &'static str {
        match self {
            Self::Timestamp => "missing_timestamp",
            Self::DerivativeEdge => "derivative_edge",
            Self::Truncated => "truncated",
            Self::UnsupportedPhase => "unsupported_phase",
            Self::PhaseGap => "phase_gap",
            Self::Lag => "missing_lag",
            Self::Crossing => "crossing",
            Self::Indistinguishable => "indistinguishable",
            Self::InsufficientLookahead => "insufficient_lookahead",
            Self::Periodic => "periodic",
            Self::Silent => "silent",
            Self::NonFinite => "non_finite",
            Self::Weak => "weak",
            Self::Ambiguous => "ambiguous",
            Self::PromptOnly => "prompt_only",
            Self::NoPeak => "no_peak",
            Self::CompetingPeaks => "competing_peaks",
            Self::SignedReturn(reason) => reason.name(),
            Self::Overlap => "overlap",
            Self::WeakInput => "weak_input",
        }
    }
}

fn incompatible() -> Diagnostic {
    Diagnostic::invalid(
        "incompatible_observations",
        "different trace analyzers, inputs, outputs or grids",
    )
}

fn join(
    input: &'static str,
    channel: &'static str,
    metric: TraceMetric,
    a: impl Iterator<Item = (usize, Value)>,
    b: impl Iterator<Item = (usize, Value)>,
) -> Result<Trace, Diagnostic> {
    let mut by_frame = BTreeMap::<_, [Option<Value>; 2]>::new();
    for (i, (frame, value)) in a.map(|v| (0, v)).chain(b.map(|v| (1, v))) {
        if by_frame.entry(frame).or_default()[i]
            .replace(value)
            .is_some()
            || value.is_ok_and(|v| !v.is_finite())
        {
            return Err(incompatible());
        }
    }
    let mut errors = Vec::new();
    let mut eligible = 0;
    let mut rows = Vec::with_capacity(by_frame.len());
    for (frame, pair) in by_frame {
        let [a, b] = pair.map(|v| v.unwrap_or(Err(Missing::Timestamp)));
        let edge = matches!(a, Err(Missing::DerivativeEdge | Missing::Truncated)) && a == b;
        eligible += usize::from(!edge);
        let mut reading = Reading::new(
            a.ok(),
            b.ok(),
            a.err().map_or("", Missing::reason),
            b.err().map_or("", Missing::reason),
        );
        if metric == TraceMetric::PhaseRad {
            reading.delta = reading.delta.map(crate::phase::principal);
        }
        if let Some(delta) = reading.delta {
            errors.push((delta.abs(), frame));
        }
        rows.push(TraceRow {
            frame,
            eligible: !edge,
            reading,
        });
    }
    let matched = errors.len();
    errors.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)));
    let errors = errors.last().map(|&(worst_abs, worst_frame)| Errors {
        median_abs: (errors[(matched - 1) / 2].0 + errors[matched / 2].0) / 2.,
        p95_abs: errors[(95 * matched).div_ceil(100) - 1].0,
        worst_abs,
        worst_frame,
    });
    Ok(Trace {
        input,
        channel,
        metric,
        total: rows.len(),
        eligible,
        matched,
        coverage_ok: matched > 0 && matched * 100 >= 95 * eligible,
        errors,
        rows,
    })
}

/// Pair traces from the same validated plan and stimulus. The caller verifies
/// fingerprints, windows, control readback and finite audio as for `compare`.
/// Errors describe only paired readings. Require `coverage_ok` on every trace
/// before scoring a comparison; a complete absence of matches has no score.
pub fn compare_traces(
    reference: &Analysis,
    candidate: &Analysis,
) -> Result<Vec<Trace>, Diagnostic> {
    if reference.first_non_finite.is_some() || candidate.first_non_finite.is_some() {
        return Err(Diagnostic {
            kind: "invalid_audio",
            message: "non-finite comparison output".into(),
            exit: 1,
        });
    }
    let mut traces = vec![];
    if let (Some(a), Some(b)) = (&reference.modulation, &candidate.modulation) {
        if a.outputs.len() != b.outputs.len()
            || a.window_frames != b.window_frames
            || a.hop_frames != b.hop_frames
        {
            return Err(incompatible());
        }
        fn deviations(out: &crate::modulation::Output) -> impl Iterator<Item = (usize, Value)> {
            out.points.iter().enumerate().map(|(i, p)| {
                let reason = if i == 0 || i + 1 == out.points.len() {
                    Missing::DerivativeEdge
                } else if p.phase_rad.is_none() {
                    Missing::UnsupportedPhase
                } else {
                    Missing::PhaseGap
                };
                (p.frame, p.deviation_hz.ok_or(reason))
            })
        }
        for out in &a.outputs {
            let other = b.output(out.channel).ok_or_else(incompatible)?;
            if out.pitch.carrier_hz != other.pitch.carrier_hz {
                return Err(incompatible());
            }
            traces.push(join(
                "shared",
                out.channel,
                TraceMetric::DeviationHz,
                deviations(out),
                deviations(other),
            )?);
            // The raw projection can survive even when its carrier is unsupported.
            let amplitude = |p: &crate::modulation::Point| {
                (
                    p.frame,
                    p.phase_rad
                        .map(|_| p.amplitude_peak)
                        .ok_or(Missing::UnsupportedPhase),
                )
            };
            let phase = |p: &crate::modulation::Point| {
                (
                    p.frame,
                    p.phase_rad
                        .map(crate::phase::principal)
                        .ok_or(Missing::UnsupportedPhase),
                )
            };
            for (metric, read) in [
                (
                    TraceMetric::AmplitudePeak,
                    amplitude as fn(&crate::modulation::Point) -> _,
                ),
                (TraceMetric::PhaseRad, phase),
            ] {
                traces.push(join(
                    "shared",
                    out.channel,
                    metric,
                    out.points.iter().map(read),
                    other.points.iter().map(read),
                )?);
            }
        }
    } else if reference.modulation.is_some() || candidate.modulation.is_some() {
        return Err(incompatible());
    }
    if let (Some(a), Some(b)) = (&reference.motion, &candidate.motion) {
        let input = a.input.map_or("shared", |s| s.name());
        if a.input != b.input
            || a.return_gate != b.return_gate
            || a.outputs.len() != b.outputs.len()
            || a.window_frames != b.window_frames
            || a.hop_frames != b.hop_frames
        {
            return Err(incompatible());
        }
        let (metric, read) = if a.return_gate.is_some() {
            (
                TraceMetric::MotionSignedReturnLagFrames,
                signed_return as fn(&crate::motion::Row) -> _,
            )
        } else {
            (
                TraceMetric::MotionPeakLagFrames,
                peak as fn(&crate::motion::Row) -> _,
            )
        };
        for out in &a.outputs {
            let other = b.output(out.channel).ok_or_else(incompatible)?;
            traces.push(join(
                input,
                out.channel,
                metric,
                out.rows.iter().map(read),
                other.rows.iter().map(read),
            )?);
        }
    } else if reference.motion.is_some() || candidate.motion.is_some() {
        return Err(incompatible());
    }
    if let (Some(a), Some(b)) = (&reference.trajectory, &candidate.trajectory) {
        if a.input != b.input
            || a.output != b.output
            || a.window_frames != b.window_frames
            || a.hop_frames != b.hop_frames
        {
            return Err(incompatible());
        }
        traces.push(join(
            a.input,
            a.output,
            TraceMetric::TrajectoryLagFrames,
            a.rows.iter().map(lag),
            b.rows.iter().map(lag),
        )?);
    } else if reference.trajectory.is_some() || candidate.trajectory.is_some() {
        return Err(incompatible());
    }
    Ok(traces)
}

fn lag(row: &crate::trajectory::Row) -> (usize, Value) {
    use crate::trajectory::Status;
    let value = match row.status {
        Status::Supported => row.lag_frames.ok_or(Missing::Lag),
        Status::Crossing => Err(Missing::Crossing),
        Status::Indistinguishable => Err(Missing::Indistinguishable),
        Status::InsufficientLookahead => Err(Missing::InsufficientLookahead),
        Status::Periodic => Err(Missing::Periodic),
        Status::Truncated => Err(Missing::Truncated),
        Status::Silent => Err(Missing::Silent),
        Status::NonFinite => Err(Missing::NonFinite),
        Status::Weak => Err(Missing::Weak),
        Status::Ambiguous => Err(Missing::Ambiguous),
        Status::PromptOnly => Err(Missing::PromptOnly),
    };
    (row.frame, value)
}

fn signed_return(row: &crate::motion::Row) -> (usize, Value) {
    let value = match row.signed_return.as_deref() {
        Some(r) => match r.unavailable {
            Some(reason) => Err(Missing::SignedReturn(reason)),
            None => r.lag_frames.map(f64::from).ok_or(Missing::Lag),
        },
        None => Err(Missing::Lag),
    };
    (row.frame, value)
}

fn peak(row: &crate::motion::Row) -> (usize, Value) {
    use crate::motion::{Peak, Status};
    let value = match row.status {
        Status::Ok => match row.peak {
            Peak::Absent => Err(Missing::NoPeak),
            Peak::Competing => Err(Missing::CompetingPeaks),
            Peak::Lag(frames) => Ok(frames as f64),
        },
        Status::Overlap => Err(Missing::Overlap),
        Status::Silent => Err(Missing::Silent),
        Status::WeakInput => Err(Missing::WeakInput),
    };
    (row.frame, value)
}
