use super::Expected;
use crate::curve::Fundamental;
use crate::envelope::Edge;
use crate::probe::{Analysis, Analyzer, Channel, Probe};
use serde::{Deserialize, Serialize};
use std::fmt::{self, Display};

// The YAML key, report field and reference table share each spelling.
macro_rules! metrics {
    ($kind:ident { $($variant:ident => $name:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
        pub(super) enum $kind {
            $(#[serde(rename = $name)] $variant),+
        }
        impl $kind {
            pub(super) const ALL: &'static [Self] = &[$(Self::$variant),+];
            pub(super) fn name(self) -> &'static str {
                match self { $(Self::$variant => $name),+ }
            }
        }
    };
}

metrics!(Scalar {
    GainDb => "gain_db",
    Rms => "rms",
    RmsDbfs => "rms_dbfs",
    Peak => "peak",
    PeakDbfs => "peak_dbfs",
    DcOffset => "dc_offset",
    TrajectoryRatio => "trajectory_ratio",
    TrajectoryJumpFrames => "trajectory_jump_frames",
    ResidualDelayFrames => "residual_delay_frames",
    TailDurationFrames => "tail_duration_frames",
    RepeatSpacingFrames => "repeat_spacing_frames",
    RepeatGain => "repeat_gain",
    DecayDbPerRepeat => "decay_db_per_repeat",
    AmplitudeRateHz => "amplitude_rate_hz",
    AmplitudeDepthPercent => "amplitude_depth_percent",
    FrequencyRateHz => "frequency_rate_hz",
    FrequencyDepthHz => "frequency_depth_hz",
    PhaseRateHz => "phase_rate_hz",
    PhaseDepthRad => "phase_depth_rad",
    PitchHz => "pitch_hz",
    PitchCents => "pitch_cents",
    MotionPromptGain => "motion_prompt_gain",
    MotionReturnFraction => "motion_return_fraction",
    DelayCenterMs => "delay_center_ms",
    DelayExcursionMs => "delay_excursion_ms",
    DelayRateHz => "delay_rate_hz",
    SweepRangeHz => "sweep_range_hz",
    SweepRateHz => "sweep_rate_hz",
    Steady => "steady",
    Change => "change",
    Overshoot => "overshoot",
    SettlingFrames => "settling_frames",
});
metrics!(DelayMetric {
    SameReturns => "same_returns",
    CrossReturns => "cross_returns",
    Alternating => "alternating",
    FirstCrossed => "first_crossed",
    DelaySpacingFrames => "delay_spacing_frames",
    LowDbPerRepeat => "low_db_per_repeat",
    HighDbPerRepeat => "high_db_per_repeat",
});
metrics!(BinMetric { ResponseGainDb => "response_gain_db", Coherence => "coherence" });
metrics!(StepsMetric { Rms => "rms_gain_db", Fundamental => "fundamental_gain_db" });
metrics!(TimingMetric { DurationMs => "duration_ms", OvershootDb => "overshoot_db" });

impl Scalar {
    pub(super) fn analyzer(self) -> Option<Analyzer> {
        Some(match self {
            Self::GainDb => return None,
            Self::Rms | Self::RmsDbfs => Analyzer::Rms,
            Self::Peak | Self::PeakDbfs => Analyzer::Peak,
            Self::DcOffset => Analyzer::Dc,
            Self::TrajectoryRatio | Self::TrajectoryJumpFrames => Analyzer::Trajectory,
            Self::ResidualDelayFrames
            | Self::TailDurationFrames
            | Self::RepeatSpacingFrames
            | Self::RepeatGain
            | Self::DecayDbPerRepeat => Analyzer::Impulse,
            Self::AmplitudeRateHz
            | Self::AmplitudeDepthPercent
            | Self::FrequencyRateHz
            | Self::FrequencyDepthHz
            | Self::PhaseRateHz
            | Self::PhaseDepthRad
            | Self::PitchHz
            | Self::PitchCents => Analyzer::Modulation,
            Self::MotionPromptGain
            | Self::MotionReturnFraction
            | Self::DelayCenterMs
            | Self::DelayExcursionMs
            | Self::DelayRateHz
            | Self::SweepRangeHz
            | Self::SweepRateHz => Analyzer::Motion,
            Self::Steady | Self::Change | Self::Overshoot | Self::SettlingFrames => Analyzer::Step,
        })
    }

    fn read(
        self,
        channel: &Channel,
        analysis: &Analysis,
        fits: Option<&[Fundamental]>,
        expected: Expected,
    ) -> Option<f64> {
        let levels = channel.output?;
        let impulse = || analysis.impulse.as_ref()?.output(channel.channel);
        let repeat = || impulse()?.repeat_fit();
        let modulation = || analysis.modulation.as_ref()?.output(channel.channel);
        let motion = || analysis.motion.as_ref()?.output(channel.channel);
        let delay = || motion()?.single_delay();
        let sweep = || motion()?.single_notch();
        let step = || analysis.step.as_ref()?.output(channel.channel);
        let value = match self {
            Self::GainDb => match fits {
                Some(fits) => {
                    fits.iter()
                        .find(|f| f.channel == channel.channel)?
                        .fundamental_gain_db?
                }
                None => channel.gain_db?,
            },
            Self::RmsDbfs => levels.rms_dbfs,
            Self::PeakDbfs => levels.peak_dbfs,
            Self::Rms => levels.rms,
            Self::Peak => levels.peak,
            Self::DcOffset => levels.dc_offset,
            Self::TrajectoryRatio | Self::TrajectoryJumpFrames => {
                let capture = analysis
                    .trajectory
                    .as_ref()
                    .filter(|c| c.output == channel.channel)?;
                match self {
                    Self::TrajectoryRatio => capture.single_ratio()?,
                    _ => capture.single_jump_frames()?,
                }
            }
            Self::ResidualDelayFrames => impulse()?.arrival?.delay_frames as f64,
            Self::TailDurationFrames => {
                let output = impulse()?;
                let duration = output.completed_duration_frames()? as f64;
                if output.tail_may_repeat() && !expected.decided_by_lower_bound(duration) {
                    return None;
                }
                duration
            }
            Self::RepeatSpacingFrames => repeat()?.spacing_frames,
            Self::RepeatGain => repeat()?.repeat_gain,
            Self::DecayDbPerRepeat => repeat()?.decay_db_per_repeat,
            Self::AmplitudeRateHz => modulation()?.amplitude.as_ref()?.rate_hz,
            Self::AmplitudeDepthPercent => modulation()?.amplitude.as_ref()?.depth,
            Self::FrequencyRateHz => modulation()?.frequency.as_ref()?.rate_hz,
            Self::FrequencyDepthHz => modulation()?.frequency.as_ref()?.depth,
            Self::PhaseRateHz => modulation()?.phase.as_ref()?.rate_hz,
            Self::PhaseDepthRad => modulation()?.phase.as_ref()?.depth,
            Self::PitchHz => modulation()?.pitch.stable?.hz,
            Self::PitchCents => modulation()?.pitch.stable?.cents,
            Self::MotionPromptGain => motion()?.prompt_gain()?,
            Self::MotionReturnFraction => motion()?.return_fraction()?,
            Self::DelayCenterMs => delay()?.center_ms,
            Self::DelayExcursionMs => delay()?.excursion_ms,
            Self::DelayRateHz => delay()?.cycle.rate_hz,
            Self::SweepRateHz => sweep()?.cycle.rate_hz,
            Self::SweepRangeHz => sweep()?.range_hz,
            Self::SettlingFrames => step()?.settling_frames? as f64,
            Self::Overshoot => step()?.overshoot?,
            Self::Change => step()?.change?,
            Self::Steady => step()?.steady?,
        };
        value.is_finite().then_some(value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RequiredSignal {
    Impulse,
    Step,
    Steps,
    Envelope,
    Modulation,
    Motion,
    Noise,
}

impl RequiredSignal {
    pub(super) fn matches(self, probe: Probe) -> bool {
        matches!(
            (self, probe),
            (Self::Impulse, Probe::Impulse(_))
                | (Self::Step, Probe::Step(_))
                | (Self::Steps, Probe::Steps)
                | (Self::Modulation, Probe::Modulation(_))
                | (Self::Motion, Probe::Motion(_))
                | (Self::Envelope, Probe::Envelope(_))
                | (Self::Noise, Probe::Noise(_))
        )
    }
}

impl Analyzer {
    pub fn required_signal(self) -> Option<RequiredSignal> {
        match self {
            Self::Rms | Self::Peak | Self::Dc => None,
            Self::Impulse => Some(RequiredSignal::Impulse),
            Self::Step => Some(RequiredSignal::Step),
            Self::Steps => Some(RequiredSignal::Steps),
            Self::Modulation => Some(RequiredSignal::Modulation),
            Self::Motion => Some(RequiredSignal::Motion),
            Self::Envelope => Some(RequiredSignal::Envelope),
            Self::Response | Self::Trajectory => Some(RequiredSignal::Noise),
        }
    }

    /// YAML assertion section and its accepted metric keys.
    pub fn assertions(self) -> (&'static str, Vec<&'static str>) {
        match self {
            Self::Response => (
                "expect_bins",
                BinMetric::ALL.iter().map(|m| m.name()).collect(),
            ),
            Self::Steps => (
                "expect_steps",
                StepsMetric::ALL.iter().map(|m| m.name()).collect(),
            ),
            Self::Envelope => (
                "expect_transitions",
                TimingMetric::ALL.iter().map(|m| m.name()).collect(),
            ),
            _ => (
                "expect",
                Scalar::ALL
                    .iter()
                    .filter(|m| m.analyzer() == Some(self))
                    .map(|m| m.name())
                    .collect(),
            ),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(untagged)]
pub(super) enum Metric {
    Scalar {
        metric: Scalar,
    },
    Delay {
        metric: DelayMetric,
    },
    Bin {
        metric: BinMetric,
        frequency_hz: f64,
        bin: usize,
    },
    Steps {
        metric: StepsMetric,
        step: usize,
    },
    Timing {
        metric: TimingMetric,
        repetition: usize,
        transition: Edge,
    },
    Distortion(DistortionMetric),
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "metric", rename_all = "snake_case")]
pub(crate) enum DistortionMetric {
    HarmonicDbfsPeak { order: usize },
    HarmonicDbc { order: usize },
    ThdPercent,
    ThdnPercent,
}

impl DistortionMetric {
    pub(crate) fn order(self) -> Option<usize> {
        match self {
            Self::HarmonicDbfsPeak { order } | Self::HarmonicDbc { order } => Some(order),
            Self::ThdPercent | Self::ThdnPercent => None,
        }
    }

    fn read(self, channel: &str, analysis: &Analysis) -> Option<f64> {
        let output = analysis
            .distortion
            .as_ref()?
            .iter()
            .find(|o| o.channel == channel)?;
        // Even absolute harmonic limits require a usable carrier.
        output.fundamental_dbfs_peak?;
        let line = |order| output.harmonics.iter().find(|h| h.order == order);
        match self {
            Self::HarmonicDbfsPeak { order } => line(order)?.dbfs_peak,
            Self::HarmonicDbc { order } => line(order)?.dbc,
            Self::ThdPercent => output.thd_percent,
            Self::ThdnPercent => output.thdn_percent,
        }
    }
}

impl Display for DistortionMetric {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::HarmonicDbfsPeak { .. } => "harmonic_dbfs_peak",
            Self::HarmonicDbc { .. } => "harmonic_dbc",
            Self::ThdPercent => "thd_percent",
            Self::ThdnPercent => "thdn_percent",
        })
    }
}

impl Display for Metric {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Scalar { metric } => metric.name(),
            Self::Delay { metric } => metric.name(),
            Self::Bin { metric, .. } => metric.name(),
            Self::Timing { metric, .. } => metric.name(),
            Self::Steps { metric, .. } => metric.name(),
            Self::Distortion(metric) => return metric.fmt(f),
        })
    }
}

impl Metric {
    pub(super) fn print_selector(self) {
        match self {
            Self::Distortion(metric) => {
                if let Some(order) = metric.order() {
                    print!(" H{order}");
                }
            }
            Self::Bin {
                frequency_hz, bin, ..
            } => print!(" at {frequency_hz} Hz (bin {bin})"),
            Self::Timing {
                repetition,
                transition,
                ..
            } => print!(" {transition:?} (repetition {repetition})"),
            Self::Steps { step, .. } => print!(" at step {step}"),
            Self::Scalar { .. } | Self::Delay { .. } => {}
        }
    }

    pub(super) fn needs_pulse_details(self) -> bool {
        matches!(
            self,
            Self::Scalar {
                metric: Scalar::MotionPromptGain | Scalar::MotionReturnFraction
            } | Self::Delay {
                metric: DelayMetric::SameReturns | DelayMetric::CrossReturns
            }
        )
    }

    pub(super) fn print_value(self, actual: f64, delta: f64) {
        use DistortionMetric::*;
        use Scalar::*;
        let (unit, error_unit) = match self {
            Self::Distortion(HarmonicDbfsPeak { .. }) => ("dBFS peak", "dB"),
            Self::Distortion(HarmonicDbc { .. }) => ("dBc", "dB"),
            Self::Distortion(ThdPercent | ThdnPercent)
            | Self::Scalar {
                metric: AmplitudeDepthPercent,
            } => ("%", "percentage points"),
            Self::Scalar {
                metric:
                    AmplitudeRateHz | FrequencyRateHz | PhaseRateHz | FrequencyDepthHz | DelayRateHz
                    | SweepRateHz | SweepRangeHz | PitchHz,
            } => ("Hz", "Hz"),
            Self::Scalar { metric: PitchCents } => ("cents", "cents"),
            Self::Scalar {
                metric: PhaseDepthRad,
            } => ("rad", "rad"),
            Self::Scalar {
                metric: DelayCenterMs | DelayExcursionMs,
            }
            | Self::Timing {
                metric: TimingMetric::DurationMs,
                ..
            } => ("ms", "ms"),
            Self::Timing {
                metric: TimingMetric::OvershootDb,
                ..
            }
            | Self::Bin {
                metric: BinMetric::ResponseGainDb,
                ..
            }
            | Self::Steps { .. }
            | Self::Scalar { metric: GainDb } => ("dB", "dB"),
            Self::Delay {
                metric: DelayMetric::LowDbPerRepeat | DelayMetric::HighDbPerRepeat,
            }
            | Self::Scalar {
                metric: DecayDbPerRepeat,
            } => ("dB/repeat", "dB/repeat"),
            Self::Delay {
                metric: DelayMetric::DelaySpacingFrames,
            }
            | Self::Scalar {
                metric: RepeatSpacingFrames,
            } => ("frames", "frames"),
            Self::Scalar {
                metric: RmsDbfs | PeakDbfs,
            } => ("dBFS", "dB"),
            Self::Delay {
                metric: DelayMetric::Alternating | DelayMetric::FirstCrossed,
            }
            | Self::Scalar {
                metric: ResidualDelayFrames | TailDurationFrames | SettlingFrames,
            } => return print!(" {actual} (error {delta:+})"),
            _ => return print!(" {actual:.6e} (error {delta:+.6e})"),
        };
        print!(" {actual:.6} {unit} (error {delta:+.6} {error_unit})");
    }

    pub(super) fn read(
        self,
        channel: &Channel,
        analysis: &Analysis,
        fits: Option<&[Fundamental]>,
        expected: Expected,
    ) -> Option<f64> {
        match self {
            Self::Scalar { metric } => metric.read(channel, analysis, fits, expected),
            Self::Delay { metric } => {
                let delay = analysis
                    .delay
                    .as_ref()
                    .filter(|d| d.input.name() == channel.channel)?;
                let fit = delay.fit.as_ref();
                match metric {
                    DelayMetric::SameReturns | DelayMetric::CrossReturns => {
                        let cross = metric == DelayMetric::CrossReturns;
                        delay.return_count(cross).map(|n| n as f64)
                    }
                    DelayMetric::Alternating => Some(f64::from(fit?.alternating)),
                    DelayMetric::FirstCrossed => Some(f64::from(fit?.first_crossed)),
                    DelayMetric::DelaySpacingFrames => Some(fit?.spacing_frames),
                    DelayMetric::LowDbPerRepeat => fit?.low_db_per_repeat,
                    DelayMetric::HighDbPerRepeat => fit?.high_db_per_repeat,
                }
            }
            Self::Bin { metric, bin, .. } => {
                let output = analysis
                    .spectrum
                    .as_ref()?
                    .outputs
                    .iter()
                    .find(|o| o.channel == channel.channel)?;
                let bins = output.response.as_ref()?;
                let index = bins.binary_search_by_key(&bin, |b| b.bin).ok()?;
                match metric {
                    BinMetric::ResponseGainDb => bins[index].gain_db,
                    BinMetric::Coherence => bins[index].coherence,
                }
            }
            Self::Timing {
                metric,
                repetition,
                transition,
            } => {
                let timing = analysis.envelope.as_ref()?.transition(
                    channel.channel,
                    repetition,
                    transition,
                )?;
                match metric {
                    TimingMetric::DurationMs => timing.duration_ms,
                    TimingMetric::OvershootDb => timing.overshoot_db,
                }
            }
            Self::Steps { metric, step } => {
                let row = analysis.steps.as_ref()?.rows.get(step - 1)?;
                let output = row.outputs.iter().find(|o| o.channel == channel.channel)?;
                match metric {
                    StepsMetric::Rms => output.rms_gain_db,
                    StepsMetric::Fundamental => output.fundamental_gain_db,
                }
            }
            Self::Distortion(metric) => metric.read(channel.channel, analysis),
        }
    }
}
