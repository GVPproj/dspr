//! One continuous render in input time. The caller checks the raw audio and
//! supplies just the measurement window, with declared latency removed once.

use crate::host::Diagnostic;
use clap::Args;
use serde::{Deserialize, Serialize};
use std::ops::Range;

#[derive(Args, Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// Initial linear level in [-1, 1], including during settling.
    #[arg(long, allow_hyphen_values = true, default_value_t = 0.0)]
    pub from: f32,
    /// Final linear level in [-1, 1]. Set equal to --from for constant DC.
    #[arg(long, allow_hyphen_values = true, default_value_t = 0.5)]
    pub to: f32,
    /// Frames at the initial level inside the window. Leave at least one frame on each side.
    #[arg(long, default_value_t = 480)]
    pub offset_frames: usize,
    /// Absolute linear tolerance on either side of the final hold mean.
    #[arg(long, default_value_t = 0.0001)]
    pub band: f64,
    /// Minimum consecutive in-band frames through the end of the window.
    #[arg(long, default_value_t = 48)]
    pub hold_frames: usize,
}

impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "step {:+?} → {:+?} linear, band ±{:?}, {}-frame hold",
            self.from, self.to, self.band, self.hold_frames
        )
    }
}

impl Step {
    pub(crate) fn validate(self, frames: usize) -> Result<(), Diagnostic> {
        if self.offset_frames == 0 || self.offset_frames >= frames {
            return Err(Diagnostic::invalid(
                "invalid_placement",
                format!("expected 0 < --offset-frames < {frames} for two measured plateaus"),
            ));
        }
        if !(-1.0..=1.0).contains(&self.from) || !(-1.0..=1.0).contains(&self.to) {
            return Err(Diagnostic::invalid(
                "invalid_level",
                "expected --from and --to in [-1, 1]",
            ));
        }
        if !self.band.is_finite() || self.band <= 0.0 {
            return Err(Diagnostic::invalid(
                "invalid_band",
                "expected a finite positive settling band",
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

    pub(crate) fn generate(self, window: Range<usize>) -> Vec<f32> {
        let mut samples = vec![self.from; window.end];
        samples[window.start + self.offset_frames..].fill(self.to);
        samples
    }

    pub(crate) fn analyze<'a>(
        self,
        window: Range<usize>,
        sample_rate_hz: u32,
        removed_frames: usize,
        channels: impl Iterator<Item = (&'static str, Option<&'a [f32]>)>,
    ) -> Capture {
        let baseline_frames = self.offset_frames.min(self.hold_frames);
        let input_change = f64::from(self.to) - f64::from(self.from);
        let outputs = channels
            .map(|(channel, samples)| {
                let mut row = Output {
                    channel,
                    status: Status::InvalidAudio,
                    baseline: None,
                    steady: None,
                    change: None,
                    residual_ratio: None,
                    rejection_db: None,
                    overshoot: None,
                    settling_frames: None,
                    settling_ms: None,
                };
                let Some(samples) = samples else { return row };
                let (before, after) = samples.split_at(self.offset_frames);
                let baseline = mean(&before[before.len() - baseline_frames..]);
                row.baseline = Some(baseline);
                row.status = Status::InsufficientFinalPlateau;
                if after.len() < self.hold_frames {
                    return row;
                }

                // A finite-window estimate, not an extrapolation to infinite time.
                // A recrossing, even after a full hold, restarts the clock.
                let steady = mean(&after[after.len() - self.hold_frames..]);
                let settling = after
                    .iter()
                    .rposition(|&y| (f64::from(y) - steady).abs() > self.band)
                    .map_or(0, |last| last + 1);
                if after.len() - settling < self.hold_frames {
                    return row;
                }
                let change = steady - baseline;
                row.steady = Some(steady);
                row.change = Some(change);
                if input_change == 0.0 {
                    row.status = Status::Constant;
                    return row;
                }

                row.status = Status::Settled;
                row.settling_frames = Some(settling);
                row.settling_ms = Some(settling as f64 * 1000.0 / f64::from(sample_rate_hz));
                let ratio = (change / input_change).abs();
                row.residual_ratio = Some(ratio);
                if change != 0.0 {
                    row.rejection_db = Some(20.0 * ratio.recip().log10());
                    // Follow the output direction, including polarity inversion.
                    let direction = change.signum();
                    row.overshoot = Some(after.iter().fold(0.0_f64, |peak, &y| {
                        peak.max(direction * (f64::from(y) - steady))
                    }));
                }
                row
            })
            .collect();
        Capture {
            transition_frame: window.start + self.offset_frames,
            pre_roll_frames: window.start,
            capture_frames: window.len(),
            from_frames: self.offset_frames,
            to_frames: window.len() - self.offset_frames,
            baseline_frames,
            removed_frames,
            input_change,
            outputs,
        }
    }
}

fn mean(samples: &[f32]) -> f64 {
    samples.iter().map(|&y| f64::from(y)).sum::<f64>() / samples.len() as f64
}

#[derive(Serialize)]
pub struct Capture {
    /// First frame at `to`, measured from the start of the render.
    pub transition_frame: usize,
    /// Discarded settling at `from`; the two measured plateaus exclude it.
    pub pre_roll_frames: usize,
    pub capture_frames: usize,
    pub from_frames: usize,
    pub to_frames: usize,
    pub baseline_frames: usize,
    pub removed_frames: usize,
    pub input_change: f64,
    pub outputs: Vec<Output>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Settled,
    Constant,
    InsufficientFinalPlateau,
    InvalidAudio,
}

#[derive(Serialize)]
pub struct Output {
    pub channel: &'static str,
    pub status: Status,
    /// Mean of the last baseline_frames measured before the transition.
    pub baseline: Option<f64>,
    /// Signed DC over the final hold, including any output bias.
    pub steady: Option<f64>,
    /// Steady minus baseline. For a constant input this measures drift.
    pub change: Option<f64>,
    /// |change / input_change|, undefined for constant input.
    pub residual_ratio: Option<f64>,
    /// -20 log10(residual_ratio); zero residual has no finite dB value.
    pub rejection_db: Option<f64>,
    /// Positive linear excess beyond steady in the direction of nonzero change.
    pub overshoot: Option<f64>,
    /// Offset from the transition to the start of the final uninterrupted in-band run.
    pub settling_frames: Option<usize>,
    pub settling_ms: Option<f64>,
}

impl Capture {
    pub fn output(&self, channel: &str) -> Option<&Output> {
        self.outputs.iter().find(|o| o.channel == channel)
    }

    pub fn print(&self) {
        println!(
            "  transition frame {}, pre-roll {} frames, capture {} + {} frames, removed {} frames",
            self.transition_frame,
            self.pre_roll_frames,
            self.from_frames,
            self.to_frames,
            self.removed_frames
        );
        println!(
            "  baseline over {} frames, input change {:+?} linear",
            self.baseline_frames, self.input_change
        );
        for row in &self.outputs {
            println!("  {}: {}", row.channel, row.levels());
            if let Some(response) = row.response() {
                println!("    {response}");
            }
        }
    }
}

impl Output {
    pub(crate) fn levels(&self) -> String {
        let Some(baseline) = self.baseline else {
            return "Invalid audio".into();
        };
        let (Some(steady), Some(change)) = (self.steady, self.change) else {
            return format!(
                "baseline {baseline:+.5e} · insufficient final plateau; steady DC unavailable"
            );
        };
        let kind = if self.status == Status::Constant {
            "drift (constant input)"
        } else {
            "change"
        };
        format!("baseline {baseline:+.5e} · steady DC {steady:+.5e} · {kind} {change:+.5e}")
    }

    pub(crate) fn response(&self) -> Option<String> {
        let frames = self.settling_frames?;
        let ms = self.settling_ms?;
        let unit = if frames == 1 { "frame" } else { "frames" };
        let response = match (self.overshoot, self.rejection_db) {
            (Some(peak), Some(db)) => {
                format!("overshoot {peak:.4e} · rejection {db:.3} dB vs input change")
            }
            _ => "zero steady change · overshoot undefined · zero residual".into(),
        };
        Some(format!(
            "settling {frames} {unit} ({ms:.3} ms) · {response}"
        ))
    }
}
