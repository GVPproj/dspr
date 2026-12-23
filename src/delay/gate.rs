//! Explicit windows are descriptive only. Read the same compensated samples
//! after detection and fitting; don't reinterpret a cluster as a resolved tap.
use super::{Capture, Delay, Side, readings};
use serde::Serialize;
use std::{ops::Range, str::FromStr};

#[derive(Clone, Debug, Serialize)]
pub struct Gate {
    pub input: Side,
    pub channel: Side,
    pub lag_frames: Range<usize>,
}

impl FromStr for Gate {
    type Err = &'static str;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let invalid = "expected INPUT:OUTPUT:START:END, e.g. left:right:4790:4900";
        let mut parts = value.split(':');
        let mut side = || match parts.next() {
            Some("left") => Ok(Side::Left),
            Some("right") => Ok(Side::Right),
            _ => Err(invalid),
        };
        let input = side()?;
        let channel = side()?;
        let mut frame = || parts.next().and_then(|s| s.parse().ok()).ok_or(invalid);
        let lag_frames = frame()?..frame()?;
        let gate = Self {
            input,
            channel,
            lag_frames,
        };
        (parts.next().is_none() && gate.valid_range())
            .then_some(gate)
            .ok_or(invalid)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GateProblem {
    InvalidAudio,
    CaptureLimit,
    WeakBand,
    NoReturn,
    Truncated,
    Overlap,
    Weak,
}

impl GateProblem {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::InvalidAudio => "invalid_audio",
            Self::CaptureLimit => "capture_limit",
            Self::WeakBand => "weak_band",
            Self::NoReturn => "no_return",
            Self::Truncated => "truncated",
            Self::Overlap => "overlap",
            Self::Weak => "weak",
        }
    }
}

#[derive(Serialize)]
pub struct Gated {
    pub channel: Side,
    pub lag_frames: Range<usize>,
    pub energy: Option<f64>,
    pub low_db: Option<f64>,
    pub high_db: Option<f64>,
    pub unavailable: Option<GateProblem>,
}

impl Capture {
    pub fn gates(&self) -> &[Gated] {
        self.details.as_ref().map_or(&[], |d| &d.gates)
    }

    pub(super) fn gate_error(&self) -> Option<super::Diagnostic> {
        self.gates().iter().find_map(|g| {
            let problem = g.unavailable?;
            (problem != GateProblem::InvalidAudio).then(|| {
                super::Diagnostic::invalid(
                    "unavailable_gate",
                    format!(
                        "{} → {} gate {:?}: {}",
                        self.input,
                        g.channel,
                        g.lag_frames,
                        problem.name()
                    ),
                )
            })
        })
    }
}

impl Gate {
    pub(super) fn valid_range(&self) -> bool {
        self.lag_frames.start > 0 && !self.lag_frames.is_empty()
    }

    pub(super) fn measure(
        &self,
        pulse: Delay,
        capture: &Capture,
        samples: [Option<&[f32]>; 2],
    ) -> Gated {
        let mut result = Gated {
            channel: self.channel,
            lag_frames: self.lag_frames.clone(),
            energy: None,
            low_db: None,
            high_db: None,
            unavailable: None,
        };
        match self.packet(pulse, capture, samples) {
            Err(reason) => result.unavailable = Some(reason),
            Ok(packet) => {
                let (energy, low, high) = readings(packet, pulse);
                result.energy = Some(energy);
                result.low_db = low;
                result.high_db = high;
                if low.is_none() || high.is_none() {
                    result.unavailable = Some(GateProblem::WeakBand);
                }
            }
        }
        result
    }

    fn packet<'a>(
        &self,
        pulse: Delay,
        capture: &Capture,
        samples: [Option<&'a [f32]>; 2],
    ) -> Result<&'a [f32], GateProblem> {
        use super::Reason;
        use GateProblem::*;
        let [Some(left), Some(right)] = samples else {
            return Err(InvalidAudio);
        };
        let audio = [left, right][self.channel as usize];
        let packet = audio[pulse.offset_frames..]
            .get(self.lag_frames.clone())
            .ok_or(CaptureLimit)?;
        let start = capture.stimulus_frame + self.lag_frames.start;
        let end = capture.stimulus_frame + self.lag_frames.end;
        let intersects = |range: &Range<usize>| range.start < end && range.end > start;
        // Details retain the full active interval, including subthreshold
        // gaps in a ringing packet. Never slice through it or join two taps.
        let mut hits = capture
            .returns
            .iter()
            .filter(|r| intersects(&r.cluster.as_ref().unwrap().gate));
        let Some(hit) = hits.next() else {
            return Err(NoReturn);
        };
        if hit.channel != self.channel
            || hits.next().is_some()
            || hit.unavailable == Some(Reason::Overlap)
        {
            return Err(Overlap);
        }
        let active = &hit.cluster.as_ref().unwrap().gate;
        if start > active.start || end < active.end {
            return Err(Truncated);
        }
        // A cluster starting before or at the stimulus can spill into
        // this gate without appearing in the delayed timeline.
        if [left, right].iter().any(|audio| {
            let before = &audio[pulse.offset_frames..][self.lag_frames.start..hit.delay_frames];
            before.iter().any(|s| s.abs() >= pulse.threshold)
        }) {
            return Err(Overlap);
        }
        if hit.unavailable == Some(Reason::CaptureLimit) {
            return Err(CaptureLimit);
        }
        if hit.peak.amplitude.abs() < 4. * pulse.threshold {
            return Err(Weak);
        }
        Ok(packet)
    }
}
