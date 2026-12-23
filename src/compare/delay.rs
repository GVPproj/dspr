//! Compare delayed onsets per route, not ordinal positions in a feedback train.
use super::Reading;
use crate::delay::{Capture, GateProblem, Reason, Return, Side};
use crate::host::Diagnostic;
use serde::Serialize;

#[derive(Serialize)]
pub struct DelayComparison {
    pub input: Side,
    pub complete: bool,
    pub paths: [DelayPath; 2],
    pub gates: Vec<GateComparison>,
}

#[derive(Serialize)]
pub struct GateComparison {
    pub channel: Side,
    pub lag_frames: std::ops::Range<usize>,
    pub energy: Reading,
    pub low_db: Reading,
    pub high_db: Reading,
}

#[derive(Serialize)]
pub struct DelayPath {
    pub channel: Side,
    pub reference_count: usize,
    pub candidate_count: usize,
    pub matched: usize,
    pub events: Vec<DelayEvent>,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PairStatus {
    Matched,
    Unmatched,
    Ambiguous,
    Unresolved,
}

#[derive(Serialize)]
pub struct DelayEvent {
    pub status: PairStatus,
    pub reference: Option<Packet>,
    pub candidate: Option<Packet>,
    pub delta: Option<PacketDelta>,
}

#[derive(Serialize)]
pub struct Packet {
    pub lag_frames: usize,
    pub peak: f32,
    pub peak_gain_db: f64,
    pub low_db: Option<f64>,
    pub high_db: Option<f64>,
    pub unavailable: Option<Reason>,
}

impl From<&Return> for Packet {
    fn from(event: &Return) -> Self {
        Self {
            lag_frames: event.delay_frames,
            peak: event.peak.amplitude,
            peak_gain_db: event.peak_gain_db,
            low_db: event.low_db,
            high_db: event.high_db,
            unavailable: event.unavailable,
        }
    }
}

#[derive(Serialize)]
pub struct PacketDelta {
    pub lag_frames: i64,
    pub peak: f64,
    pub peak_gain_db: f64,
    pub polarity_changed: bool,
    pub low_db: Option<f64>,
    pub high_db: Option<f64>,
}

fn pair(a: &Return, b: &Return) -> DelayEvent {
    let resolved = a.unavailable.is_none() && b.unavailable.is_none();
    DelayEvent {
        status: if resolved {
            PairStatus::Matched
        } else {
            PairStatus::Unresolved
        },
        reference: Some(a.into()),
        candidate: Some(b.into()),
        delta: resolved.then(|| PacketDelta {
            lag_frames: b.delay_frames as i64 - a.delay_frames as i64,
            peak: f64::from(b.peak.amplitude) - f64::from(a.peak.amplitude),
            peak_gain_db: b.peak_gain_db - a.peak_gain_db,
            polarity_changed: a.peak.amplitude.signum() != b.peak.amplitude.signum(),
            low_db: b.low_db.zip(a.low_db).map(|(b, a)| b - a),
            high_db: b.high_db.zip(a.high_db).map(|(b, a)| b - a),
        }),
    }
}

// On a sorted route only the two neighbors can be nearest. Never remove a
// winner and try again: that could force a displaced tap onto a later one.
fn nearest(lag: usize, other: &[&Return], tolerance: usize) -> Result<usize, PairStatus> {
    let after = other.partition_point(|r| r.delay_frames < lag);
    let distance = |i: usize| {
        other
            .get(i)
            .map(|r| lag.abs_diff(r.delay_frames))
            .filter(|&d| d <= tolerance)
    };
    let before = after.wrapping_sub(1);
    match (distance(before), distance(after)) {
        (None, None) => Err(PairStatus::Unmatched),
        (Some(a), Some(b)) if a == b => Err(PairStatus::Ambiguous),
        (Some(a), Some(b)) if a < b => Ok(before),
        (Some(_), None) => Ok(before),
        _ => Ok(after),
    }
}

fn join(channel: Side, a: &Capture, b: &Capture, tolerance: usize) -> DelayPath {
    let [reference, candidate] = [a, b].map(|c| {
        c.returns
            .iter()
            .filter(|r| r.channel == channel)
            .collect::<Vec<_>>()
    });
    let choices = |from: &[&Return], to: &[&Return]| {
        from.iter()
            .map(|r| nearest(r.delay_frames, to, tolerance))
            .collect::<Vec<_>>()
    };
    let forward = choices(&reference, &candidate);
    let reverse = choices(&candidate, &reference);
    // A unique but nonreciprocal choice still competes for another pair.
    let gap = |choice: Result<usize, PairStatus>, reference, candidate| DelayEvent {
        status: choice.err().unwrap_or(PairStatus::Ambiguous),
        reference,
        candidate,
        delta: None,
    };
    let mut events = Vec::new();
    for (i, &choice) in forward.iter().enumerate() {
        if let Ok(j) = choice
            && reverse[j] == Ok(i)
        {
            events.push(pair(reference[i], candidate[j]));
        } else {
            events.push(gap(choice, Some(reference[i].into()), None));
        }
    }
    for (j, &choice) in reverse.iter().enumerate() {
        if !choice.is_ok_and(|i| forward[i] == Ok(j)) {
            events.push(gap(choice, None, Some(candidate[j].into())));
        }
    }
    events.sort_by_key(|e| {
        e.reference
            .as_ref()
            .or(e.candidate.as_ref())
            .unwrap()
            .lag_frames
    });
    DelayPath {
        channel,
        reference_count: reference.len(),
        candidate_count: candidate.len(),
        matched: events
            .iter()
            .filter(|e| e.status == PairStatus::Matched)
            .count(),
        events,
    }
}

impl DelayComparison {
    pub(super) fn print(&self) {
        use crate::delay::db;
        for path in &self.paths {
            println!(
                "{} → {}: {} matched · {} reference · {} candidate",
                self.input, path.channel, path.matched, path.reference_count, path.candidate_count
            );
            for row in &path.events {
                let packet = |p: &Packet| {
                    let problem = p
                        .unavailable
                        .map_or_else(String::new, |r| format!(" · {r}"));
                    format!(
                        "+{} frames · peak {:+.6} ({:+.4} dB) · low {} / high {} dB{problem}",
                        p.lag_frames,
                        p.peak,
                        p.peak_gain_db,
                        db(p.low_db),
                        db(p.high_db)
                    )
                };
                if let Some(a) = &row.reference {
                    println!("  reference {}", packet(a));
                }
                if let Some(b) = &row.candidate {
                    println!("  candidate {}", packet(b));
                }
                if let Some(d) = &row.delta {
                    let polarity = if d.polarity_changed {
                        "reversed"
                    } else {
                        "unchanged"
                    };
                    println!(
                        "  Δ {:+} frames · peak {:+.6} ({:+.4} dB) · polarity {polarity} · low {} / high {} dB",
                        d.lag_frames,
                        d.peak,
                        d.peak_gain_db,
                        db(d.low_db),
                        db(d.high_db)
                    );
                } else {
                    println!("  {:?} · no delta", row.status);
                }
            }
        }
        for gate in &self.gates {
            println!(
                "{} → {} gate [{}, {}) · Δ energy {} · low {} / high {} dB",
                self.input,
                gate.channel,
                gate.lag_frames.start,
                gate.lag_frames.end,
                gate.energy
                    .delta
                    .map_or_else(|| "—".into(), |x| format!("{x:+.6e}")),
                db(gate.low_db.delta),
                db(gate.high_db.delta)
            );
        }
    }
}

// Invalid audio prevents pairing, but a missing gate on the finite side
// is an independent failure with a higher exit code.
pub(super) fn with_gate_error(a: &Capture, b: &Capture, error: Diagnostic) -> Diagnostic {
    if error.exit == 1 {
        for (side, capture) in [("reference", a), ("candidate", b)] {
            if let Some(mut gate) = capture.gate_error() {
                gate.message = format!("{side}: {}; {}", gate.message, error.message);
                return gate;
            }
        }
    }
    error
}

/// Compare captures from the same validated delay plan. The caller checks
/// stimulus, windows, fingerprints and controls before joining the observations.
pub fn compare_delay(
    a: &Capture,
    b: &Capture,
    tolerance: usize,
) -> Result<DelayComparison, Diagnostic> {
    if a.input != b.input || a.stimulus_frame != b.stimulus_frame || a.low_hz != b.low_hz {
        return Err(Diagnostic::invalid(
            "incompatible_observations",
            "different delay stimuli",
        ));
    }
    if [a, b]
        .iter()
        .any(|c| c.unavailable == Some(Reason::InvalidAudio))
    {
        let error = Diagnostic {
            kind: "invalid_audio",
            message: "non-finite delay output".into(),
            exit: 1,
        };
        return Err(with_gate_error(a, b, error));
    }
    let [first, second] = [a, b].map(Capture::gates);
    if first.len() != second.len()
        || first
            .iter()
            .zip(second)
            .any(|(a, b)| a.channel != b.channel || a.lag_frames != b.lag_frames)
    {
        return Err(Diagnostic::invalid(
            "incompatible_observations",
            "different delay gates",
        ));
    }
    let gates: Vec<_> = first
        .iter()
        .zip(second)
        .map(|(a, b)| {
            let reading = |x, y| {
                Reading::new(
                    x,
                    y,
                    a.unavailable.map_or("", GateProblem::name),
                    b.unavailable.map_or("", GateProblem::name),
                )
            };
            GateComparison {
                channel: a.channel,
                lag_frames: a.lag_frames.clone(),
                energy: reading(a.energy, b.energy),
                low_db: reading(a.low_db, b.low_db),
                high_db: reading(a.high_db, b.high_db),
            }
        })
        .collect();
    let paths = Side::BOTH.map(|channel| join(channel, a, b, tolerance));
    let complete = paths.iter().any(|p| p.matched > 0)
        && paths
            .iter()
            .all(|p| p.matched == p.reference_count && p.matched == p.candidate_count)
        && [a, b].iter().all(|c| {
            c.outputs
                .iter()
                .all(|p| p.status != crate::delay::Status::Unresolved)
        })
        && gates
            .iter()
            .all(|g| g.low_db.delta.is_some() && g.high_db.delta.is_some());
    Ok(DelayComparison {
        input: a.input,
        paths,
        complete,
        gates,
    })
}
