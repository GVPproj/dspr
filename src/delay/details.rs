//! Threshold previews rerun the same detector, never the renderer. Only the
//! requested threshold contributes to a fit or suite score.
use super::{Capture, Cluster, Delay, Diagnostic, Path, Plan, Range, Reason, Settings, Side};
use serde::Serialize;

#[derive(clap::Args, Clone, Debug, Default, Serialize)]
pub struct Options {
    /// Include signed prompt and delayed cluster gates and coverage in JSON.
    #[arg(long)]
    pub pulse_details: bool,
    /// Also inspect up to four absolute floors on this audio (comma-separated).
    /// Includes pulse details. Only --threshold is scored.
    #[arg(long, value_delimiter = ',')]
    pub preview_thresholds: Vec<f32>,
    /// Inspect an isolated return, even if ringing. Half-open frame lags from the
    /// impulse, e.g. left:right:4790:4900. Up to 256; no overlap per path.
    /// Missing energy or bands exit 2. Never used for feedback fits.
    #[arg(long = "gate", value_name = "INPUT:OUTPUT:START:END")]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub gates: Vec<super::Gate>,
}

impl Options {
    pub(crate) fn validate(&self) -> Result<(), Diagnostic> {
        if self.gates.len() > 256
            || self.gates.iter().enumerate().any(|(i, g)| {
                !g.valid_range()
                    || self.gates[..i].iter().any(|prev| {
                        g.input == prev.input
                            && g.channel == prev.channel
                            && g.lag_frames.start < prev.lag_frames.end
                            && prev.lag_frames.start < g.lag_frames.end
                    })
            })
        {
            return Err(Diagnostic::invalid(
                "invalid_gate",
                "expected up to 256 positive, nonempty gates without overlap on the same path",
            ));
        }
        let values = &self.preview_thresholds;
        if values.len() > 4
            || values
                .iter()
                .enumerate()
                .any(|(i, &v)| !v.is_finite() || v <= 0. || values[..i].contains(&v))
        {
            return Err(Diagnostic::invalid(
                "invalid_threshold",
                "expected up to four distinct, finite positive preview thresholds",
            ));
        }
        Ok(())
    }
}

#[derive(clap::Args, Debug)]
pub struct Request {
    #[command(flatten)]
    pub pulse: Delay,
    #[command(flatten)]
    pub options: Options,
}

impl Request {
    pub fn plans(&self, settings: Settings) -> Result<[Plan; 2], Diagnostic> {
        let [left, right] = self.pulse.plans(settings)?;
        Ok([
            left.with_delay_details(self.options.clone())?,
            right.with_delay_details(self.options.clone())?,
        ])
    }
}

#[derive(Serialize)]
pub struct Details {
    /// Inclusive geometric limits for a single-sample return with both quiet guards.
    pub supported_lag_frames: Option<[usize; 2]>,
    pub usable: usize,
    pub overlap: usize,
    pub capture_limit: usize,
    pub weak: usize,
    pub ambiguous_cluster: usize,
    pub suggested_measure_ms: Option<f64>,
    pub previews: Vec<Preview>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub gates: Vec<super::Gated>,
}

#[derive(Serialize)]
pub struct Preview {
    pub threshold: f32,
    pub outputs: [Path; 2],
    /// First 32 events across both outputs. Output counts cover all events.
    pub returns: Vec<PreviewReturn>,
    pub truncated: bool,
}

#[derive(Serialize)]
pub struct PreviewReturn {
    pub channel: Side,
    pub cluster: Box<Cluster>,
    pub unavailable: Option<Reason>,
}

impl Capture {
    /// Count only on an unambiguous timeline with room for an isolated packet.
    pub fn return_count(&self, cross: bool) -> Option<usize> {
        self.details.as_ref()?.supported_lag_frames?;
        if self
            .outputs
            .iter()
            .any(|o| !matches!(o.status, super::Status::Detected | super::Status::Absent))
        {
            return None;
        }
        Some(self.outputs[self.input as usize ^ usize::from(cross)].returns)
    }
}

impl Delay {
    pub(crate) fn analyze(
        self,
        input: Side,
        window: Range<usize>,
        rate: u32,
        removed: usize,
        samples: [Option<&[f32]>; 2],
        options: Option<&Options>,
    ) -> Capture {
        let detect = |pulse: Self| {
            pulse.detect(
                options.is_some(),
                input,
                window.clone(),
                rate,
                removed,
                samples,
            )
        };
        let mut capture = detect(self);
        let Some(options) = options else {
            return capture;
        };
        let separation = capture.tap_separation_frames;
        let min = separation.saturating_sub(self.offset_frames).max(1);
        let max = (window.end - capture.stimulus_frame).saturating_sub(separation + 1);
        let count = |reason| {
            capture
                .returns
                .iter()
                .filter(|r| r.unavailable == reason)
                .count()
        };
        let limited = capture
            .returns
            .iter()
            .any(|r| r.cluster.as_ref().unwrap().gate.end + separation > window.end);
        let previews = options
            .preview_thresholds
            .iter()
            .map(|&threshold| {
                let preview = detect(Self { threshold, ..self });
                Preview {
                    threshold,
                    outputs: preview.outputs,
                    truncated: preview.returns.len() > 32,
                    returns: preview
                        .returns
                        .into_iter()
                        .take(32)
                        .map(|r| PreviewReturn {
                            channel: r.channel,
                            cluster: r.cluster.unwrap(),
                            unavailable: r.unavailable,
                        })
                        .collect(),
                }
            })
            .collect();
        capture.details = Some(Box::new(Details {
            supported_lag_frames: (max >= min).then_some([min, max]),
            usable: count(None),
            overlap: count(Some(Reason::Overlap)),
            capture_limit: count(Some(Reason::CaptureLimit)),
            weak: count(Some(Reason::Weak)),
            ambiguous_cluster: count(Some(Reason::AmbiguousCluster)),
            suggested_measure_ms: limited.then_some(2000. * window.len() as f64 / f64::from(rate)),
            previews,
            gates: options
                .gates
                .iter()
                .filter(|g| g.input == input)
                .map(|gate| gate.measure(self, &capture, samples))
                .collect(),
        }));
        capture
    }
}
