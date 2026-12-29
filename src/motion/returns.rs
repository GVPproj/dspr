//! Per-pulse observations in compensated input time, independent of the
//! nonnegative path tracker. All lag bounds here are inclusive.
use super::{Capture, MIN_STRENGTH, Options, Status};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReturnReason {
    WeakInput,
    Silent,
    Overlap,
    NotIsolated,
    InsufficientWindow,
    InsufficientLookahead,
    ClippedPacket,
    MergedPrompt,
    AmbiguousPacket,
    PromptOnly,
    NoReturn,
    WeakReturn,
    CompetingPackets,
}

impl ReturnReason {
    pub fn name(self) -> &'static str {
        match self {
            Self::WeakInput => "weak_input",
            Self::Silent => "silent",
            Self::Overlap => "overlap",
            Self::NotIsolated => "not_isolated",
            Self::InsufficientWindow => "insufficient_window",
            Self::InsufficientLookahead => "insufficient_lookahead",
            Self::ClippedPacket => "clipped_packet",
            Self::MergedPrompt => "merged_prompt",
            Self::AmbiguousPacket => "ambiguous_packet",
            Self::PromptOnly => "prompt_only",
            Self::NoReturn => "no_return",
            Self::WeakReturn => "weak_return",
            Self::CompetingPackets => "competing_packets",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReturnGate {
    pub min_lag_frames: i32,
    pub max_lag_frames: i32,
    pub excluded_lag_frames: [i32; 2],
}

impl Options {
    pub(crate) fn return_gate(self) -> Option<ReturnGate> {
        let radius = self.exclude_prompt_frames? as i32;
        Some(ReturnGate {
            min_lag_frames: self.min_lag_frames?,
            max_lag_frames: self.max_lag_frames?,
            excluded_lag_frames: [-radius, radius],
        })
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReturnCoverage {
    pub detected: usize,
    pub rejected: std::collections::BTreeMap<ReturnReason, usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedReturn {
    pub supported_lag_frames: [i32; 2],
    pub lag_frames: Option<i32>,
    pub unavailable: Option<ReturnReason>,
    pub packet_count: usize,
    /// Strongest eight, sorted by absolute peak then earliest lag.
    pub packets: Vec<Packet>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Packet {
    pub first_lag_frames: i32,
    pub last_lag_frames: i32,
    pub peak_lag_frames: i32,
    pub strength: f64,
    pub polarity: i8,
}

impl ReturnGate {
    pub(super) fn measure(
        self,
        capture: &Capture,
        offset: usize,
        pulse: f32,
        y: &[f32],
        status: Status,
        isolated: bool,
    ) -> SignedReturn {
        let [left, right] = self.excluded_lag_frames;
        let before = offset - y.len() / 32;
        let lead = capture.removed_frames.min(before);
        let required = if self.min_lag_frames < left {
            self.min_lag_frames.unsigned_abs() as usize
        } else {
            0
        };
        let mut observation = SignedReturn {
            supported_lag_frames: [-(lead as i32), capture.max_lag_frames as i32],
            lag_frames: None,
            unavailable: match status {
                Status::WeakInput => Some(ReturnReason::WeakInput),
                Status::Silent => Some(ReturnReason::Silent),
                Status::Overlap => Some(ReturnReason::Overlap),
                Status::Ok if !isolated => Some(ReturnReason::NotIsolated),
                Status::Ok if required > before => Some(ReturnReason::InsufficientWindow),
                Status::Ok if required > capture.removed_frames => {
                    Some(ReturnReason::InsufficientLookahead)
                }
                Status::Ok => None,
            },
            packet_count: 0,
            packets: vec![],
        };
        if observation.unavailable.is_some() {
            return observation;
        }
        // Find whole packets before applying either mask. Seven quiet samples
        // separate even two packets with three-sample interpolation skirts.
        let lag = |i: usize| i as i32 - offset as i32;
        let mut prompt = false;
        for peak in super::packet_peaks(y, pulse, 8) {
            let first = lag(peak.start);
            let last = lag(peak.end);
            let touches_prompt = first <= right && last >= left;
            prompt |= touches_prompt && last >= observation.supported_lag_frames[0];
            let start = first.max(self.min_lag_frames);
            let end = last.min(self.max_lag_frames);
            if start > end || (start >= left && end <= right) {
                continue;
            }
            // Hits outside physical support can veto a cut packet but may
            // never be offered as evidence for a lead.
            if first < observation.supported_lag_frames[0] {
                observation.unavailable = Some(ReturnReason::ClippedPacket);
                continue;
            }
            let ambiguous = !peak.resolved
                || (peak.start..=peak.end).any(|i| {
                    i != peak.lag_frames
                        && y[i].abs() * std::f32::consts::SQRT_2 >= y[peak.lag_frames].abs()
                });
            let rejected = if touches_prompt {
                Some(ReturnReason::MergedPrompt)
            } else if first < self.min_lag_frames || last > self.max_lag_frames {
                Some(ReturnReason::ClippedPacket)
            } else if ambiguous {
                Some(ReturnReason::AmbiguousPacket)
            } else {
                None
            };
            observation.unavailable = observation.unavailable.or(rejected);
            observation.packets.push(Packet {
                first_lag_frames: first,
                last_lag_frames: last,
                peak_lag_frames: lag(peak.lag_frames),
                strength: peak.strength,
                polarity: peak.strength.signum() as i8,
            });
        }
        let packets = &mut observation.packets;
        packets.sort_by(|a, b| b.strength.abs().total_cmp(&a.strength.abs()));
        if observation.unavailable.is_none() {
            observation.unavailable = match packets.as_slice() {
                [] if prompt => Some(ReturnReason::PromptOnly),
                [] => Some(ReturnReason::NoReturn),
                [p, ..] if p.strength.abs() < MIN_STRENGTH => Some(ReturnReason::WeakReturn),
                [p, q, ..] if q.strength.abs() * std::f64::consts::SQRT_2 >= p.strength.abs() => {
                    Some(ReturnReason::CompetingPackets)
                }
                [p, ..] => {
                    observation.lag_frames = Some(p.peak_lag_frames);
                    None
                }
            };
        }
        observation.packet_count = packets.len();
        packets.truncate(8);
        packets.shrink_to_fit();
        observation
    }
}

impl Capture {
    /// A short per-side reading for both measure and compare, only in signed mode.
    pub fn print_signed(&self) {
        let Some(gate) = self.return_gate else { return };
        let [left, right] = gate.excluded_lag_frames;
        println!(
            "  signed returns {:+} to {:+} frames · exclude prompt {left:+} to {right:+}",
            gate.min_lag_frames, gate.max_lag_frames
        );
        let input = self.input.map_or("shared", |side| side.name());
        for out in &self.outputs {
            let Some(c) = &out.coverage else { continue };
            let Some(s) = &c.signed_returns else { continue };
            println!(
                "  {input} → {}: {}/{} isolated returns",
                out.channel, s.detected, c.total
            );
            for (reason, n) in &s.rejected {
                println!("    {}: {n}", reason.name());
            }
            // Include a rejection even when the first pulse was usable.
            for supported in [true, false] {
                let Some((row, r)) = out.rows.iter().find_map(|row| {
                    let r = row.signed_return.as_ref()?;
                    (r.lag_frames.is_some() == supported).then_some((row, r))
                }) else {
                    continue;
                };
                let prompt = row
                    .routing
                    .as_ref()
                    .and_then(|r| r.prompt_gain)
                    .map_or_else(
                        || "unavailable".to_string(),
                        |gain| format!("{gain:+.6} linear"),
                    );
                let result = match r.lag_frames {
                    Some(lag) => format!("return {lag:+} frames"),
                    None => r
                        .unavailable
                        .map_or("unavailable", ReturnReason::name)
                        .to_string(),
                };
                println!("    frame {}: prompt {prompt} · {result}", row.frame);
                for p in r.packets.iter().take(4) {
                    println!(
                        "      packet {:+} frames: {:+.6} linear",
                        p.peak_lag_frames, p.strength
                    );
                }
            }
        }
    }
}
