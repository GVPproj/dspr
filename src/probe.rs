//! A single continuous, frame-budgeted observation. Generated stereo inputs
//! are shared except for delay, isolated motion, and noise trajectories,
//! which excite one input. A supplied WAV preserves each channel separately.
//! Validate raw output before measuring in the input timebase.

mod wav;
pub use wav::Source;

use crate::host::{self, Diagnostic, Format};
use crate::measurement::{Levels, measure};
use clap::{Args, Subcommand, ValueEnum};
use serde::Serialize;
use std::ops::Range;
use std::path::{Path, PathBuf};

const FRAME_BUDGET: usize = 2_880_000;
const SAMPLE_RATES: std::ops::RangeInclusive<i64> = 8000..=384000;
const BLOCK_SIZES: std::ops::RangeInclusive<i64> = 1..=8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    Mono,
    Stereo,
}

impl Layout {
    pub fn channels(self) -> &'static [&'static str] {
        match self {
            Self::Mono => &["mono"],
            Self::Stereo => &["left", "right"],
        }
    }
}

pub(crate) const DEFAULT_SETTINGS: Settings = Settings {
    sample_rate_hz: 48_000,
    block_frames: 512,
    layout: Layout::Stereo,
    settle_ms: 500.0,
    measure_ms: 500.0,
};
pub(crate) const DEFAULT_FREQUENCY_HZ: f64 = 1000.0;
pub(crate) const DEFAULT_LEVEL_DBFS_PEAK: f64 = -18.0;

#[derive(Clone, Copy, Debug, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub sample_rate_hz: u32,
    pub block_frames: u32,
    pub layout: Layout,
    pub settle_ms: f64,
    pub measure_ms: f64,
}

impl Settings {
    fn validate(self) -> Result<(), Diagnostic> {
        if !SAMPLE_RATES.contains(&i64::from(self.sample_rate_hz))
            || !BLOCK_SIZES.contains(&i64::from(self.block_frames))
        {
            return Err(Diagnostic::invalid(
                "invalid_settings",
                "expected 8000–384000 Hz and 1–8192 frames per block",
            ));
        }
        if !self.settle_ms.is_finite()
            || self.settle_ms < 0.0
            || !self.measure_ms.is_finite()
            || self.measure_ms <= 0.0
        {
            return Err(Diagnostic::invalid(
                "invalid_duration",
                "expected finite --settle-ms >= 0 and --measure-ms > 0",
            ));
        }
        Ok(())
    }
}

/// Keep explicit requests distinct from defaults until the source is known.
#[derive(Args, Clone, Copy, Debug)]
pub struct Options {
    /// Offline rate, 8000–384000 Hz (default: 48000, or match the WAV).
    #[arg(long, global = true, value_parser = clap::value_parser!(u32).range(SAMPLE_RATES))]
    pub sample_rate_hz: Option<u32>,
    /// Maximum processing block size, 1–8192 frames.
    #[arg(long, global = true, default_value_t = DEFAULT_SETTINGS.block_frames, value_parser = clap::value_parser!(u32).range(BLOCK_SIZES))]
    pub block_frames: u32,
    /// Matching input and output layout (default: stereo, or match the WAV).
    #[arg(long, global = true, value_enum)]
    pub layout: Option<Layout>,
    /// Initial time to discard, rounded up to frames (default: 500 ms, WAV: 0).
    #[arg(long, global = true)]
    pub settle_ms: Option<f64>,
    /// Window rounded up to frames (default: 500 ms, WAV: through EOF).
    #[arg(long, global = true)]
    pub measure_ms: Option<f64>,
}

impl Options {
    pub fn generated(self) -> Settings {
        Settings {
            sample_rate_hz: self
                .sample_rate_hz
                .unwrap_or(DEFAULT_SETTINGS.sample_rate_hz),
            block_frames: self.block_frames,
            layout: self.layout.unwrap_or(DEFAULT_SETTINGS.layout),
            settle_ms: self.settle_ms.unwrap_or(DEFAULT_SETTINGS.settle_ms),
            measure_ms: self.measure_ms.unwrap_or(DEFAULT_SETTINGS.measure_ms),
        }
    }
}

impl From<Settings> for Options {
    fn from(settings: Settings) -> Self {
        Self {
            sample_rate_hz: Some(settings.sample_rate_hz),
            block_frames: settings.block_frames,
            layout: Some(settings.layout),
            settle_ms: Some(settings.settle_ms),
            measure_ms: Some(settings.measure_ms),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Probe {
    Wav,
    /// Variable-length frequency list lives on the plan. Use `Plan::steps`.
    Steps,
    Silence,
    Tone {
        frequency_hz: f64,
        level_dbfs_peak: f64,
    },
    Imd(crate::imd::Imd),
    Foldback(crate::foldback::Foldback),
    Noise(crate::noise::Noise),
    Sweep(crate::sweep::Sweep),
    Impulse(crate::impulse::Impulse),
    Delay {
        input: crate::delay::Side,
        #[serde(flatten)]
        pulse: crate::delay::Delay,
    },
    Step(crate::step::Step),
    Envelope(crate::envelope::Envelope),
    Modulation(crate::modulation::Modulation),
    Motion(crate::motion::Motion),
}

#[derive(Args, Clone, Copy, Debug)]
pub struct Tone {
    /// Sine frequency, strictly between zero and half the sample rate.
    #[arg(long, default_value_t = DEFAULT_FREQUENCY_HZ)]
    frequency_hz: f64,
    /// Sine peak relative to full scale, at most 0 dBFS.
    #[arg(long, allow_hyphen_values = true, default_value_t = DEFAULT_LEVEL_DBFS_PEAK)]
    level_dbfs_peak: f64,
}

#[derive(Subcommand, Clone, Debug)]
pub enum Single {
    /// Measure per-channel peak, RMS, signed DC and RMS gain on a local WAV.
    ///
    /// Use a mono or stereo PCM16 or finite float32 RIFF file with only
    /// fmt and data chunks. Play all frames once from a fresh start, without
    /// conversion or padding. Rate and layout flags must match. Settling
    /// consumes file frames; the measurement must fit entirely in the file.
    /// On non-finite output, --artifacts includes a copy of the input audio.
    #[command(after_help = "Example: dspr measure ./Filter.vst3 wav ./input.wav --json")]
    Wav {
        /// Local input file, up to 2,880,000 frames including latency flush.
        path: PathBuf,
    },
    /// Track leading or delayed copies of seeded broadband noise or an unchanged WAV.
    ///
    /// Generated stereo excites only the selected input. Correlate complete
    /// windows at one input → output pair, after removing declared latency.
    /// When pulses are inconclusive, try --min-lag-frames -64 to include leads.
    /// Prompt gain is separate; ambiguous windows never form a trajectory.
    #[command(
        after_help = "Example: dspr measure ./Delay.vst3 trajectory --input left --output right --measure-ms 8000 --json"
    )]
    Trajectory(crate::trajectory::Request),
    /// Render zeros and measure output peak, RMS and signed DC without gain.
    Silence,
    /// Measure peak, RMS, signed DC and RMS gain over at least ten sine cycles.
    Tone(Tone),
    /// Compare total RMS gain and fitted fundamental gain on continuous stepped tones.
    ///
    /// Settle at the first frequency. Split --measure-ms across all steps
    /// (round up each length, shorten the last). Discard the start of each
    /// step for analysis only. Leave at least ten cycles per retained window.
    /// Phase and plugin state continue across steps, unlike response.
    /// Missing fits (including peaks below −120 dBFS) exit 2; invalid audio exits 1.
    #[command(
        after_help = "Example: dspr measure ./Delay.vst3 steps --frequencies-hz 500,1000,500 --measure-ms 300 --discard-frames 480 --json"
    )]
    Steps(crate::steps::Steps),
    /// Recover a band-limited impulse response from a swept sine.
    ///
    /// Assumes a linear time-invariant effect. Settling sends zeros.
    /// The window (≤65536 frames) includes the sweep and its silent tail.
    /// The inverse uses the measured input. Lag zero is the sweep start
    /// after removing declared latency, not the largest peak. Also report
    /// phase (rad) and group delay (s in JSON) inside reliable regions.
    /// If all channels lack a reconstruction, check the tail and input
    /// excitation (exit 2); non-finite audio still exits 1.
    #[command(
        after_help = "Example: dspr measure ./Filter.vst3 sweep --law log --from-hz 50 --to-hz 18000 --artifacts trace --json"
    )]
    Sweep(crate::sweep::Sweep),
    /// Measure arrival, peak, tail, delay taps and feedback from one signed impulse.
    ///
    /// Settling sends zeros. The measurement includes the offset and all
    /// following samples. Delays already exclude declared latency. Tail length
    /// runs from arrival through the last sample at or above threshold; an
    /// unfinished hold gives only a lower bound. A quiet gap cannot rule
    /// out later echoes. Allow at least three delayed returns for a fit.
    /// Taps need 1 ms of quiet separation. Ringing in the prompt is
    /// excluded from the fit. A regular decay is consistent with feedback,
    /// not proof of it.
    #[command(
        after_help = "Example: dspr measure ./Delay.vst3 impulse --settle-ms 0 --offset-frames 511 --measure-ms 1600 --artifacts trace --json"
    )]
    Impulse(crate::impulse::Impulse),
    /// Measure DC rejection, directional overshoot and settling after a signed step.
    ///
    /// Hold the starting level throughout settling, then switch once inside
    /// the measurement. Levels and the settling band are linear sample values.
    #[command(
        after_help = "Example: dspr measure ./Filter.vst3 step --from 0.25 --to -0.25 --offset-frames 511 --artifacts trace --json"
    )]
    Step(crate::step::Step),
    /// Trace gain over a continuous low–high–low tone or bursts with silent gaps.
    ///
    /// Divide the measurement into alternating plateaus. Attack and release
    /// use 10–90% of the measured gain change in dB, not the knob positions.
    /// A silent gap supplies no gain reference.
    #[command(
        after_help = "Example: dspr measure ./Compressor.vst3 envelope --measure-ms 600 --window-frames 48 --artifacts trace --json"
    )]
    Envelope(crate::envelope::Envelope),
    /// Track steady pitch shifts, tremolo, autopan and vibrato on a continuous sine.
    ///
    /// Trace output peak, phase relative to input (not absolute delay)
    /// and frequency deviation every ~2 ms. Allow more than three cycles
    /// of stable modulation (up to 20 Hz), e.g. 8 s for 0.5 Hz.
    /// Missing phase breaks the trace. Signed pitch (Hz and cents) needs no cycle.
    /// A stable shift needs ≥95% coverage, a 100 ms run and ≤0.1 Hz span.
    /// Use --json for individual points; add --pitch for per-channel pitch evidence.
    #[command(
        after_help = "Example: dspr measure ./Tremolo.vst3 modulation --measure-ms 8000 --artifacts trace --json"
    )]
    Modulation(crate::modulation::Modulation),
    /// Track delay paths, spectral notches and peaks on one render of spaced pulses.
    ///
    /// Each pulse measures a local response, not a static transfer function.
    /// Allow returns to die away within three quarters of a window after
    /// each pulse. Longer windows improve frequency resolution but sample motion
    /// less often. Allow more than three cycles for a fit. Use --json for
    /// time-stamped paths, gains and gaps, or --artifacts for heatmaps.
    /// Save full JSON without --compact for offline dspr diff.
    #[command(
        after_help = "Example: dspr measure ./Chorus.vst3 motion --measure-ms 8000 --artifacts trace --json"
    )]
    Motion {
        #[command(flatten)]
        motion: crate::motion::Motion,
        #[command(flatten)]
        options: crate::motion::Options,
    },
    /// Identify selected two-tone intermodulation products (not a standards test).
    ///
    /// Use one coherent rectangular FFT (even, ≤65536 frames). Report
    /// peak dBFS, dBc and root-sum-square percent relative to the output
    /// reference. Reject collisions through third order and flag fourth-order
    /// overlaps. A bin match does not prove origin.
    #[command(
        after_help = format!("{}\n\nExample: dspr measure ./Shaper.vst3 imd --preset ccif --sample-rate-hz 96000 --artifacts trace --json", crate::lines::resolution_help())
    )]
    Imd(crate::imd::Imd),
    /// Compare source lines, possible aliases and unclassified output bins.
    ///
    /// Use one coherent rectangular FFT (even, ≤65536 frames). Compare
    /// matched input/output peak levels from DC through Nyquist. Fold
    /// predicted harmonics, not the source. A match does not prove origin.
    #[command(
        after_help = "Example: dspr measure ./Shaper.vst3 foldback --frequency-hz 10000 --max-order 3 --artifacts trace --json"
    )]
    Foldback(crate::foldback::Foldback),
    /// Measure input and output spectra on one tone render.
    ///
    /// Average power across complete segments. Report bin-centered sine
    /// amplitude (dBFS peak), one-sided density (dBFS/Hz) and band RMS
    /// (dBFS RMS), referenced to sample magnitude 1. Not filter gain.
    #[command(
        after_help = "Example: dspr measure ./Filter.vst3 spectrum --fft-length 4800 --window rectangular --json"
    )]
    Spectrum {
        #[command(flatten)]
        tone: Tone,
        #[command(flatten)]
        fft: crate::spectrum::Options,
    },
    /// Measure levels, spectra, H1 response (dB) and coherence on one noise render.
    ///
    /// Source limits (--from-hz, --to-hz) control generation, not the
    /// analysis band. Compare density (dBFS/Hz) or integrated RMS (dBFS).
    /// Gain requires ≥4 segments, input ≥−120 dBFS/Hz and coherence ≥0.9.
    /// Phase (rad) and group delay (s in JSON) use reliable H1 bins only.
    /// Delay needs stronger coherence across three bins. For noisy slopes
    /// try --window hann --overlap-frames 2400 --measure-ms 10000 with
    /// the default FFT length.
    #[command(
        after_help = "Example: dspr measure ./Filter.vst3 noise --color pink --seed 42 --level-dbfs-rms -18 --measure-ms 10000 --json"
    )]
    Noise {
        #[command(flatten)]
        noise: crate::noise::Noise,
        #[command(flatten)]
        fft: crate::spectrum::Options,
    },
}

impl Single {
    pub fn plan(self, options: impl Into<Options>) -> Result<Plan, Diagnostic> {
        let options = options.into();
        let settings = options.generated();
        let sine = |tone: Tone| {
            Plan::new(
                settings,
                Probe::Tone {
                    frequency_hz: tone.frequency_hz,
                    level_dbfs_peak: tone.level_dbfs_peak,
                },
            )
        };
        match self {
            Self::Wav { path } => Plan::wav(&path, options),
            Self::Trajectory(request) => request.plan(options),
            Self::Silence => Plan::new(settings, Probe::Silence),
            Self::Tone(tone) => sine(tone),
            Self::Steps(steps) => Plan::steps(settings, steps),
            Self::Sweep(p) => Plan::new(settings, Probe::Sweep(p)),
            Self::Imd(p) => Plan::new(settings, Probe::Imd(p)),
            Self::Foldback(p) => Plan::new(settings, Probe::Foldback(p)),
            Self::Impulse(pulse) => Plan::new(settings, Probe::Impulse(pulse)),
            Self::Step(step) => Plan::new(settings, Probe::Step(step)),
            Self::Envelope(envelope) => Plan::new(settings, Probe::Envelope(envelope)),
            Self::Modulation(p) => Plan::new(settings, Probe::Modulation(p)),
            Self::Motion { motion, options } => {
                Plan::new(settings, Probe::Motion(motion))?.with_motion(options)
            }
            Self::Spectrum { tone, fft } => sine(tone)?.with_fft(fft),
            Self::Noise { noise, fft } => Plan::new(settings, Probe::Noise(noise))?.with_fft(fft),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Analyzer {
    Rms,
    Peak,
    Dc,
    Trajectory,
    Impulse,
    Step,
    Steps,
    Envelope,
    Modulation,
    Motion,
    Response,
}

#[derive(Clone, Debug, Serialize)]
pub struct Plan {
    pub settings: Settings,
    pub probe: Probe,
    #[serde(skip_serializing_if = "Option::is_none")]
    motion_options: Option<crate::motion::Options>,
    #[serde(skip_serializing_if = "Option::is_none")]
    delay_options: Option<Box<crate::delay::Options>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<Box<Source>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    steps_plan: Option<Box<crate::steps::Steps>>,
    /// Decoded WAV or a generated stimulus shared across independent renders.
    #[serde(skip)]
    prepared: Option<std::sync::Arc<[Vec<f32>]>>,
    /// Verify stable readback of every editable control at block boundaries.
    #[serde(skip)]
    pub(crate) strict_controls: bool,
    #[serde(skip)]
    pub(crate) changes: Vec<crate::schedule::Change>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub schedule: Vec<crate::schedule::Event>,
    pub settling: Range<usize>,
    pub measurement: Range<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fft: Option<Box<crate::spectrum::Grid>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_source: Option<Box<crate::lines::Source>>,
    #[serde(rename = "distortion_plan", skip_serializing_if = "Option::is_none")]
    pub distortion: Option<Box<crate::distortion::AnalysisPlan>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub analyze: Vec<Analyzer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) trajectory_plan: Option<crate::trajectory::Options>,
}

// Compare in the caller's units: converting an exact frame duration back to
// frames can overshoot by an ulp. A genuinely longer duration still rounds up.
fn duration_frames(ms: f64, rate: f64) -> f64 {
    let nearest = (ms * rate / 1000.0).round();
    if ms > nearest * 1000.0 / rate {
        nearest + 1.0
    } else {
        nearest
    }
}

pub(crate) fn check_budget(frames: usize, latency_frames: u32) -> Result<(), Diagnostic> {
    if frames.saturating_add(latency_frames as usize) > FRAME_BUDGET {
        return Err(budget_error());
    }
    Ok(())
}

fn budget_error() -> Diagnostic {
    Diagnostic::invalid(
        "frame_budget",
        format!("total input + latency exceeds {FRAME_BUDGET} frames"),
    )
}

impl Plan {
    /// Prepare the exact input once. Each helper has its own latency flush;
    /// analyze_channels verifies its copy bit for bit before accepting readings.
    pub(crate) fn prepare_shared(&mut self) -> Result<&[Vec<f32>], Diagnostic> {
        if self.prepared.is_none() {
            self.prepared = Some(self.input(0)?.into());
        }
        self.strict_controls = true;
        Ok(self.prepared.as_deref().unwrap())
    }

    pub(crate) fn pair(mut self) -> Result<([Self; 2], String), Diagnostic> {
        if let Some(options) = self.trajectory_plan {
            // The stimulus is shared, but both searches run and both
            // captures survive in the comparison report.
            let mut budget = crate::trajectory::Budget::default();
            budget.charge(&self, options)?;
            budget.charge(&self, options)?;
        }
        let digest = self.source.as_ref().map(|s| s.sample_sha256.clone());
        let input = self.prepare_shared()?;
        let digest = digest.unwrap_or_else(|| sample_sha256(input));
        Ok(([self.clone(), self], digest))
    }

    fn base(settings: Settings, probe: Probe, measurement: Range<usize>) -> Self {
        Self {
            settings,
            probe,
            motion_options: None,
            delay_options: None,
            source: None,
            steps_plan: None,
            prepared: None,
            changes: Vec::new(),
            schedule: Vec::new(),
            strict_controls: matches!(
                probe,
                Probe::Delay { .. } | Probe::Modulation(_) | Probe::Motion(_)
            ),
            settling: 0..measurement.start,
            measurement,
            fft: None,
            line_source: None,
            distortion: None,
            analyze: Vec::new(),
            trajectory_plan: None,
        }
    }

    /// One phase-continuous render. `measure_ms` spans the entire sequence,
    /// including the discard prefix of each step, after initial settling.
    pub fn steps(settings: Settings, steps: crate::steps::Steps) -> Result<Self, Diagnostic> {
        Self::generated(settings, Probe::Steps, Some(steps))
    }

    pub fn steps_plan(&self) -> Option<&crate::steps::Steps> {
        self.steps_plan.as_deref()
    }

    pub fn new(settings: Settings, probe: Probe) -> Result<Self, Diagnostic> {
        Self::generated(settings, probe, None)
    }

    fn generated(
        settings: Settings,
        probe: Probe,
        steps: Option<crate::steps::Steps>,
    ) -> Result<Self, Diagnostic> {
        settings.validate()?;
        let rate = f64::from(settings.sample_rate_hz);
        let minimum = match probe {
            Probe::Wav => {
                return Err(Diagnostic::invalid(
                    "invalid_wav",
                    "expected a WAV file; use Plan::wav",
                ));
            }
            Probe::Silence
            | Probe::Steps
            | Probe::Noise(_)
            | Probe::Sweep(_)
            | Probe::Impulse(_)
            | Probe::Delay { .. }
            | Probe::Step(_)
            | Probe::Imd(_)
            | Probe::Foldback(_)
            | Probe::Motion(_)
            | Probe::Modulation(_)
            | Probe::Envelope(_) => 1.0,
            Probe::Tone {
                frequency_hz,
                level_dbfs_peak,
            } => {
                if !(frequency_hz > 0.0 && frequency_hz < rate / 2.0) {
                    return Err(Diagnostic::invalid(
                        "invalid_frequency",
                        format!("expected 0 < frequency < {} Hz (Nyquist)", rate / 2.0),
                    ));
                }
                if !level_dbfs_peak.is_finite()
                    || level_dbfs_peak > 0.0
                    || (crate::signal::amplitude(level_dbfs_peak) as f32) == 0.0
                {
                    return Err(Diagnostic::invalid(
                        "invalid_level",
                        "expected a nonzero float32 amplitude at or below 0 dBFS peak",
                    ));
                }
                (10.0 * rate / frequency_hz).ceil()
            }
        };
        let start = duration_frames(settings.settle_ms, rate);
        let end = start + duration_frames(settings.measure_ms, rate).max(minimum);
        if end > FRAME_BUDGET as f64 {
            return Err(budget_error());
        }
        let measurement = start as usize..end as usize;
        let mut plan = Self::base(settings, probe, measurement);
        match probe {
            Probe::Steps => {
                let steps =
                    steps.ok_or_else(|| Diagnostic::invalid("invalid_steps", "use Plan::steps"))?;
                steps.validate(plan.measurement.clone(), settings.sample_rate_hz)?;
                plan.steps_plan = Some(Box::new(steps));
                plan.strict_controls = true;
            }
            Probe::Imd(p) => plan.prepare_lines(|grid| p.source(grid))?,
            Probe::Foldback(p) => plan.prepare_lines(|grid| p.source(grid))?,
            Probe::Noise(noise) => noise.validate(end as usize, settings.sample_rate_hz)?,
            Probe::Sweep(p) => p.validate(plan.measurement.len(), settings.sample_rate_hz)?,
            Probe::Impulse(pulse) => pulse.validate((end - start) as usize)?,
            Probe::Delay { pulse, .. } => {
                if settings.layout != Layout::Stereo {
                    return Err(Diagnostic::invalid(
                        "invalid_layout",
                        "delay requires stereo",
                    ));
                }
                pulse.impulse().validate(plan.measurement.len())?;
            }
            Probe::Motion(p) => p.validate(plan.measurement.len())?,
            Probe::Modulation(p) => p.validate(plan.measurement.len(), settings.sample_rate_hz)?,
            Probe::Step(step) => step.validate((end - start) as usize)?,
            Probe::Envelope(envelope) => {
                envelope.validate((end - start) as usize, settings.sample_rate_hz)?
            }
            _ => {}
        }
        Ok(plan)
    }

    fn prepare_lines(
        &mut self,
        source: impl FnOnce(&crate::spectrum::Grid) -> Result<crate::lines::Source, Diagnostic>,
    ) -> Result<(), Diagnostic> {
        let grid = crate::lines::grid(self.settings.sample_rate_hz, self.measurement.clone())?;
        self.line_source = Some(Box::new(source(&grid)?));
        self.fft = Some(Box::new(grid));
        Ok(())
    }

    /// Request signed cluster evidence and optional sensitivity previews.
    pub fn with_delay_details(
        mut self,
        options: crate::delay::Options,
    ) -> Result<Self, Diagnostic> {
        if !matches!(self.probe, Probe::Delay { .. }) {
            return Err(Diagnostic::invalid(
                "invalid_signal",
                "expected a stereo delay probe",
            ));
        }
        options.validate()?;
        self.delay_options = (options.pulse_details
            || !options.preview_thresholds.is_empty()
            || !options.gates.is_empty())
        .then(|| Box::new(options));
        Ok(self)
    }

    /// Isolated motion uses one exact stereo reference, including for shared renders.
    pub fn with_motion(mut self, options: crate::motion::Options) -> Result<Self, Diagnostic> {
        let Probe::Motion(motion) = self.probe else {
            return Err(Diagnostic::invalid(
                "invalid_signal",
                "expected motion pulses",
            ));
        };
        if self.prepared.is_some() {
            return Err(Diagnostic::invalid(
                "invalid_signal",
                "motion input already prepared",
            ));
        }
        if options.input.is_some() && (self.settings.layout != Layout::Stereo || self.fft.is_some())
        {
            return Err(Diagnostic::invalid(
                "invalid_layout",
                "isolated motion requires stereo without a shared FFT",
            ));
        }
        options.validate(motion)?;
        self.motion_options = options.needs_details().then_some(options);
        Ok(self)
    }

    pub(crate) fn motion_input(&self) -> Option<crate::delay::Side> {
        self.motion_options?.input
    }

    pub fn trajectory_options(&self) -> Option<crate::trajectory::Options> {
        self.trajectory_plan
    }

    /// Bind a channel pair and budget the complete search before hosting.
    pub fn with_trajectory(
        mut self,
        options: crate::trajectory::Options,
    ) -> Result<Self, Diagnostic> {
        options.validate(&self)?;
        self.strict_controls = true;
        self.trajectory_plan = Some(options);
        if !self.analyze.contains(&Analyzer::Trajectory) {
            self.analyze.push(Analyzer::Trajectory);
        }
        Ok(self)
    }

    pub fn with_fft(mut self, options: crate::spectrum::Options) -> Result<Self, Diagnostic> {
        if matches!(self.probe, Probe::Steps) {
            return Err(Diagnostic::invalid(
                "invalid_fft",
                "steps uses individual sine fits, not a shared FFT",
            ));
        }
        if self.trajectory_plan.is_some() && self.settings.layout == Layout::Stereo {
            return Err(Diagnostic::invalid(
                "invalid_fft",
                "isolated stereo has no shared FFT reference",
            ));
        }
        if self.source.is_some() {
            return Err(Diagnostic::invalid(
                "invalid_fft",
                "WAV supports levels only",
            ));
        }
        if matches!(self.probe, Probe::Delay { .. }) || self.motion_input().is_some() {
            return Err(Diagnostic::invalid(
                "invalid_fft",
                "one-sided pulses have no shared FFT reference",
            ));
        }
        if self.line_source.is_some() {
            return Err(Diagnostic::invalid(
                "invalid_fft",
                "cannot replace the coherent source grid",
            ));
        }
        let grid = options.grid(self.settings.sample_rate_hz, self.measurement.clone())?;
        self.fft = Some(Box::new(grid));
        Ok(self)
    }

    pub(crate) fn output_window(&self, latency: usize) -> Range<usize> {
        self.measurement.start + latency..self.measurement.end + latency
    }

    /// Compare decoded samples bit for bit, including signed zeros and channel order.
    pub(crate) fn matches_prepared(&self, channels: &[impl AsRef<[f32]>]) -> bool {
        let Some(prepared) = &self.prepared else {
            return false;
        };
        channels.len() == prepared.len()
            && channels
                .iter()
                .zip(prepared.iter())
                .all(|(channel, expected)| {
                    let actual = channel.as_ref();
                    actual.len() == expected.len()
                        && actual
                            .iter()
                            .zip(expected)
                            .all(|(a, b)| a.to_bits() == b.to_bits())
                })
    }

    /// The one nonzero input sample, in the unflushed input timebase.
    fn delay_impulse(&self) -> Option<(crate::delay::Side, usize, f32)> {
        let Probe::Delay { input, pulse } = self.probe else {
            return None;
        };
        let frame = self.measurement.start + pulse.offset_frames;
        Some((input, frame, pulse.impulse().sample()))
    }

    fn isolated_channel(&self) -> Option<usize> {
        if self.settings.layout != Layout::Stereo || self.source.is_some() {
            return None;
        }
        self.motion_input()
            .map(|s| s as usize)
            .or_else(|| self.trajectory_plan.map(|p| p.input_index()))
    }

    /// Prepare one buffer per channel. Latency flush is not part of the input.
    pub fn input(&self, latency_frames: u32) -> Result<Vec<Vec<f32>>, Diagnostic> {
        if let Some(samples) = &self.prepared {
            check_budget(samples[0].len(), latency_frames)?;
            return Ok(samples.to_vec());
        }
        if let Some((input, frame, amplitude)) = self.delay_impulse() {
            check_budget(self.measurement.end, latency_frames)?;
            let mut samples = vec![vec![0.; self.measurement.end]; 2];
            samples[input as usize][frame] = amplitude;
            return Ok(samples);
        }
        if let Some(active) = self.isolated_channel() {
            let mut channels = vec![vec![], vec![]];
            channels[active] = self.generated_channel(latency_frames)?;
            channels[1 - active] = vec![0.; self.measurement.end];
            return Ok(channels);
        }
        Ok(vec![
            self.stimulus(latency_frames)?;
            self.settings.layout.channels().len()
        ])
    }

    /// Generate one shared channel, checking the declared latency before allocation.
    pub fn stimulus(&self, latency_frames: u32) -> Result<Vec<f32>, Diagnostic> {
        if self.isolated_channel().is_some() {
            return Err(Diagnostic::invalid(
                "invalid_layout",
                "use Plan::input for channel-specific audio",
            ));
        }
        self.generated_channel(latency_frames)
    }

    fn generated_channel(&self, latency_frames: u32) -> Result<Vec<f32>, Diagnostic> {
        let frames = self.measurement.end;
        check_budget(frames, latency_frames)?;
        match self.probe {
            Probe::Delay { .. } => Err(Diagnostic::invalid(
                "invalid_layout",
                "use Plan::input for channel-specific audio",
            )),
            Probe::Wav => Err(Diagnostic::invalid(
                "invalid_wav",
                "use Plan::input for channel-specific audio",
            )),
            Probe::Silence => Ok(vec![0.0; frames]),
            Probe::Steps => Ok(self
                .steps_plan
                .as_ref()
                .unwrap()
                .generate(self.measurement.clone(), self.settings.sample_rate_hz)),
            Probe::Imd(_) | Probe::Foldback(_) => {
                Ok(self.line_source.as_ref().unwrap().generate(frames))
            }
            Probe::Sweep(p) => {
                Ok(p.generate(self.measurement.clone(), self.settings.sample_rate_hz))
            }
            Probe::Step(step) => Ok(step.generate(self.measurement.clone())),
            Probe::Envelope(envelope) => {
                Ok(envelope.generate(self.measurement.clone(), self.settings.sample_rate_hz))
            }
            Probe::Impulse(pulse) => {
                let mut samples = vec![0.0; frames];
                samples[self.measurement.start + pulse.offset_frames] = pulse.sample();
                Ok(samples)
            }
            Probe::Motion(p) => Ok(p.generate(self.measurement.clone())),
            Probe::Noise(noise) => noise.generate(frames, self.settings.sample_rate_hz),
            Probe::Modulation(crate::modulation::Modulation {
                frequency_hz,
                level_dbfs_peak,
            })
            | Probe::Tone {
                frequency_hz,
                level_dbfs_peak,
            } => Ok(crate::signal::sine(
                frames,
                self.settings.sample_rate_hz,
                frequency_hz,
                level_dbfs_peak,
            )),
        }
    }
}

/// Fingerprint the full input in frame-major layout order, without latency flush.
pub(crate) fn sample_sha256(channels: &[impl AsRef<[f32]>]) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for frame in 0..channels[0].as_ref().len() {
        for channel in channels {
            hash.update(channel.as_ref()[frame].to_le_bytes());
        }
    }
    format!("{:x}", hash.finalize())
}

#[derive(Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plugin {
    pub bundle: PathBuf,
    pub format: Format,
    pub class_id: String,
    pub name: String,
    #[serde(deserialize_with = "serde::Deserialize::deserialize")]
    pub plugin_version: Option<String>,
    pub binary_sha256: String,
}

#[derive(Clone, Serialize)]
pub struct EffectiveParameter {
    pub id: u64,
    /// Exclude read-only meters from control comparisons across instances.
    #[serde(skip)]
    pub editable: bool,
    pub title: String,
    pub effective_normalized: Option<f64>,
    pub display: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub setting: Option<crate::controls::Setting>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_mismatch: Option<BoundaryReading>,
}

/// Compare readbacks by ID, never enumeration order or read-only meter values.
pub(crate) fn editable_controls(
    parameters: &[EffectiveParameter],
) -> Result<std::collections::BTreeMap<u64, &EffectiveParameter>, Diagnostic> {
    let mut controls = std::collections::BTreeMap::new();
    for p in parameters.iter().filter(|p| p.editable) {
        if p.effective_normalized.is_none() || controls.insert(p.id, p).is_some() {
            return Err(Diagnostic::invalid(
                "readback_mismatch",
                format!(
                    "missing or ambiguous effective position for #{} {}",
                    p.id, p.title
                ),
            ));
        }
    }
    Ok(controls)
}

#[derive(Clone, Debug, Serialize, serde::Deserialize)]
pub struct BoundaryReading {
    /// Raw frames completed at observation (zero before processing).
    /// This is not necessarily the instant a control changed.
    pub processed_frames: usize,
    pub effective_normalized: Option<f64>,
    pub display: Option<String>,
}

impl BoundaryReading {
    /// Tolerate rounding when applying a request, never between two readbacks.
    /// Numeric labels may change formatting without changing their value.
    pub fn changed_from(&self, initial: &Self, units: Option<&str>) -> bool {
        use crate::controls::Readback;
        let before = Readback {
            display: initial.display.as_deref(),
            units,
        };
        let after = Readback {
            display: self.display.as_deref(),
            units,
        };
        self.effective_normalized != initial.effective_normalized
            || (self.display != initial.display && !before.equivalent(after))
    }
}

impl std::fmt::Display for BoundaryReading {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.effective_normalized {
            Some(value) => write!(f, "{value}")?,
            None => f.write_str("unknown")?,
        }
        write!(f, " ({})", self.display.as_deref().unwrap_or("no display"))
    }
}

pub(crate) struct Audio {
    pub input: Vec<Vec<f32>>,
    pub output: Vec<Vec<f32>>,
}

pub(crate) struct Rendered {
    pub schedule: Vec<crate::schedule::Event>,
    pub audio: Option<Audio>,
    pub rejection: Option<Diagnostic>,
    pub plugin: Plugin,
    pub host_version: &'static str,
    pub latency_frames: u32,
    pub parameters: Vec<EffectiveParameter>,
    pub diagnostics: Vec<String>,
}

#[derive(Serialize)]
pub struct Channel {
    pub channel: &'static str,
    pub input: Levels,
    pub non_finite_count: usize,
    pub output: Option<Levels>,
    pub gain_db: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct SampleFault {
    pub channel: &'static str,
    pub raw_frame: usize,
    /// Signed input-time frame; negative in the discarded latency prefix.
    pub frame: i64,
}

/// Only standalone motion measurements need these fields. Live comparisons
/// already record their own identity and ordered map alongside each render.
#[derive(Serialize)]
struct MotionVerification {
    sample_sha256: String,
    frames: usize,
    editable_ids: std::collections::BTreeSet<u64>,
    control_edits: Vec<ControlEdit>,
}

#[derive(Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct ControlEdit {
    pub id: u64,
    #[serde(deserialize_with = "serde::Deserialize::deserialize")]
    pub units: Option<String>,
    pub discrete: bool,
    pub intervals: u32,
}

#[derive(Serialize)]
pub struct Analysis {
    #[serde(flatten)]
    verification: Option<Box<MotionVerification>>,
    pub channels: Vec<Channel>,
    pub first_non_finite: Option<SampleFault>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spectrum: Option<crate::spectrum::Spectrum>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub imd: Option<crate::imd::Capture>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub foldback: Option<crate::foldback::Capture>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distortion: Option<Vec<crate::distortion::Output>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sweep: Option<crate::sweep::Capture>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub impulse: Option<crate::impulse::Capture>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delay: Option<crate::delay::Capture>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<crate::step::Capture>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steps: Option<crate::steps::Capture>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub envelope: Option<crate::envelope::Capture>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modulation: Option<crate::modulation::Capture>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub motion: Option<crate::motion::Capture>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stimulus: Option<crate::noise::Stimulus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trajectory: Option<crate::trajectory::Capture>,
}

impl Analysis {
    /// Discard raw rows only after all plots and checks have consumed them.
    pub fn compact_traces(&mut self) {
        if let Some(c) = &mut self.trajectory {
            c.compact();
        }
        if let Some(c) = &mut self.modulation {
            for o in &mut c.outputs {
                o.compact = !o.points.is_empty();
                o.points.clear();
            }
        }
        if let Some(c) = &mut self.motion {
            for o in &mut c.outputs {
                o.compact = !o.rows.is_empty() && o.coverage.is_some();
                if o.compact {
                    o.rows.clear();
                }
            }
        }
    }

    pub fn print_timing(&self) {
        if let Some(capture) = &self.trajectory {
            capture.print();
        }
        if let Some(capture) = &self.sweep {
            capture.print();
        }
        if let Some(capture) = &self.delay {
            capture.print();
        }
        if let Some(capture) = &self.impulse {
            capture.print();
        }
        if let Some(capture) = &self.steps {
            capture.print();
        }
        if let Some(capture) = &self.step {
            capture.print();
        }
        if let Some(capture) = &self.modulation {
            capture.print();
        }
        if let Some(capture) = &self.motion {
            capture.print();
        }
        if let Some(capture) = &self.envelope {
            capture.print();
        }
    }
}

/// Analyze one render. The input never includes latency flush or tail. The
/// output is raw (not latency-trimmed), including any returned tail.
pub fn analyze(
    plan: &Plan,
    input: &[f32],
    output: &[Vec<f32>],
    latency: usize,
    tail: usize,
) -> Result<Analysis, Diagnostic> {
    if plan.source.is_some()
        || matches!(plan.probe, Probe::Delay { .. })
        || plan.isolated_channel().is_some()
    {
        return Err(Diagnostic::invalid(
            "invalid_layout",
            "use analyze_channels for channel-specific audio",
        ));
    }
    analyze_channels(
        plan,
        &[input; 2][..plan.settings.layout.channels().len()],
        output,
        latency,
        tail,
    )
}

/// Analyze independent input channels in layout order, without latency flush.
/// For modulation and stepped tones use the exact generated reference: the
/// frequency and phase used for analysis come from the plan, not a fit to the input.
pub fn analyze_channels(
    plan: &Plan,
    inputs: &[impl AsRef<[f32]>],
    output: &[Vec<f32>],
    latency: usize,
    tail: usize,
) -> Result<Analysis, Diagnostic> {
    let names = plan.settings.layout.channels();
    if inputs.len() != names.len() || output.len() != names.len() {
        return Err(Diagnostic::invalid(
            "invalid_layout",
            "unexpected input or output channel count",
        ));
    }
    let missing = || {
        Diagnostic::invalid(
            "unavailable_window",
            "missing or invalid measurement samples",
        )
    };
    let input = inputs[0].as_ref();
    if plan.prepared.is_some() {
        if !plan.matches_prepared(inputs) {
            return Err(missing());
        }
    } else if plan.isolated_channel().is_some() || plan.trajectory_plan.is_some() {
        let mut regenerated = plan.clone();
        regenerated.prepare_shared()?;
        if !regenerated.matches_prepared(inputs) {
            return Err(missing());
        }
    } else if let Some((side, frame, amplitude)) = plan.delay_impulse() {
        for (ch, source) in inputs.iter().enumerate() {
            let samples = source.as_ref();
            if samples.len() != plan.measurement.end
                || samples.iter().enumerate().any(|(i, &v)| {
                    v != if ch == side as usize && i == frame {
                        amplitude
                    } else {
                        0.
                    }
                })
            {
                return Err(Diagnostic::invalid(
                    "invalid_stimulus",
                    "expected an isolated one-sided impulse",
                ));
            }
        }
    } else if inputs.iter().skip(1).any(|s| s.as_ref() != input) {
        // Generated spectra, timing and fingerprints use one shared reference.
        return Err(Diagnostic::invalid(
            "invalid_stimulus",
            "generated input must match on all channels",
        ));
    }
    if plan.prepared.is_none()
        && matches!(plan.probe, Probe::Steps | Probe::Modulation(_))
        && input != plan.stimulus(0)?
    {
        return Err(Diagnostic::invalid(
            "invalid_stimulus",
            "expected the planned carrier or phase-continuous sequence",
        ));
    }
    let raw_frames = input
        .len()
        .checked_add(latency)
        .and_then(|n| n.checked_add(tail))
        .ok_or_else(missing)?;
    if output.iter().any(|samples| samples.len() != raw_frames) {
        return Err(missing());
    }
    let noise = if matches!(plan.probe, Probe::Noise(_)) {
        if input.len() != plan.measurement.end {
            return Err(missing());
        }
        Some(crate::noise::Stimulus::measure(
            inputs,
            plan.settings.layout,
            plan.trajectory_plan.map_or(0, |p| p.input_index()),
        )?)
    } else {
        None
    };
    let stimulus = input.get(plan.measurement.clone()).ok_or_else(missing)?;
    let window = plan.output_window(latency);
    let mut channels = Vec::new();
    let mut first_non_finite: Option<SampleFault> = None;
    for ((&channel, samples), source) in names.iter().zip(output).zip(inputs) {
        let input = measure(&source.as_ref()[plan.measurement.clone()]).ok_or_else(missing)?;
        let weak_reference = matches!(plan.probe, Probe::Envelope(_))
            && input.rms_dbfs < crate::envelope::FLOOR_DBFS_RMS;
        let mut non_finite_count = 0;
        for (raw_frame, sample) in samples.iter().enumerate() {
            if !sample.is_finite() {
                non_finite_count += 1;
                if first_non_finite
                    .as_ref()
                    .is_none_or(|first| raw_frame < first.raw_frame)
                {
                    first_non_finite = Some(SampleFault {
                        channel,
                        raw_frame,
                        frame: raw_frame as i64 - latency as i64,
                    });
                }
            }
        }
        let output = if non_finite_count == 0 {
            Some(measure(&samples[window.clone()]).ok_or_else(missing)?)
        } else {
            None
        };
        let gain_db = output
            .as_ref()
            .filter(|_| !weak_reference)
            .and_then(|levels| levels.rms_gain_db_from(&input))
            .filter(|v| v.is_finite());
        channels.push(Channel {
            channel,
            input,
            non_finite_count,
            output,
            gain_db,
        });
    }
    let aligned_channel = |i: usize| channels[i].output.map(|_| &output[i][window.clone()]);
    let aligned = || {
        channels
            .iter()
            .enumerate()
            .map(|(i, row)| (row.channel, aligned_channel(i)))
    };
    let trajectory = plan
        .trajectory_plan
        .map(|o| o.capture(plan, inputs, aligned_channel(o.output_index()), latency));
    let frames = plan.measurement.clone();
    let rate = plan.settings.sample_rate_hz;
    let steps = plan.steps_plan.as_ref().map(|p| {
        p.analyze(
            frames.clone(),
            rate,
            latency,
            sample_sha256(inputs),
            stimulus,
            aligned(),
        )
    });
    let (mut impulse, mut step, mut envelope, mut sweep) = (None, None, None, None);
    let mut delay = None;
    let mut modulation = None;
    let mut motion = None;
    match plan.probe {
        Probe::Sweep(p) => {
            sweep = Some(p.analyze(frames.start, rate, latency, stimulus, aligned()))
        }
        Probe::Impulse(p) => impulse = Some(p.analyze(frames, rate, latency, aligned())),
        Probe::Delay { input, pulse } => {
            delay = Some(pulse.analyze(
                input,
                frames,
                rate,
                latency,
                std::array::from_fn(aligned_channel),
                plan.delay_options.as_deref(),
            ));
        }
        Probe::Motion(p) => {
            let source = plan.motion_input().map_or(0, |side| side as usize);
            motion = Some(p.analyze(
                frames.start,
                rate,
                latency,
                plan.motion_options.unwrap_or_default(),
                &inputs[source].as_ref()[frames],
                aligned(),
            ))
        }
        Probe::Modulation(p) => {
            modulation = Some(p.analyze(frames.start, rate, latency, stimulus, aligned()))
        }
        Probe::Step(p) => step = Some(p.analyze(frames, rate, latency, aligned())),
        Probe::Envelope(p) => {
            envelope = Some(p.analyze(frames, rate, latency, stimulus, aligned()))
        }
        _ => {}
    }
    let spectrum = plan.fft.as_ref().map(|grid| {
        let source = match plan.probe {
            Probe::Noise(n) => Some([n.from_hz, n.to_hz]),
            _ => None,
        };
        grid.analyze(stimulus, aligned(), source, latency)
    });
    let distortion = plan.distortion.as_ref().map(|plan| plan.analyze(aligned()));
    let (mut imd, mut foldback) = (None, None);
    if let (Some(grid), Some(source), Some(spectrum)) = (&plan.fft, &plan.line_source, &spectrum) {
        match plan.probe {
            Probe::Imd(p) => imd = Some(p.preset.analyze(grid, spectrum)),
            Probe::Foldback(p) => foldback = Some(p.analyze(grid, source, spectrum)),
            _ => {}
        }
    }
    Ok(Analysis {
        verification: None,
        imd,
        foldback,
        distortion,
        channels,
        first_non_finite,
        spectrum,
        sweep,
        impulse,
        delay,
        step,
        steps,
        envelope,
        modulation,
        motion,
        stimulus: noise,
        trajectory,
    })
}

#[derive(Serialize)]
pub struct Report {
    pub tool_version: &'static str,
    pub host_version: &'static str,
    pub os: &'static str,
    pub cpu: &'static str,
    pub plugin: Plugin,
    pub parameters: Vec<EffectiveParameter>,
    pub sample_format: &'static str,
    #[serde(flatten)]
    pub plan: Plan,
    pub latency_frames: u32,
    #[serde(flatten)]
    pub analysis: Option<Analysis>,
    #[serde(rename = "error", skip_serializing_if = "Option::is_none")]
    pub rejection: Option<Diagnostic>,
    pub diagnostics: Vec<String>,
}

impl Report {
    /// Preserve the original closed v1 output shape for legacy CLI requests.
    /// The typed readings and text summary remain available.
    pub fn omit_pitch_json(&mut self) {
        if let Some(capture) = self.analysis.as_mut().and_then(|a| a.modulation.as_mut()) {
            for output in &mut capture.outputs {
                output.pitch.omit_from_json = true;
            }
        }
    }

    /// Keep the measured packets for diagnostics, but never infer a route or
    /// feedback loss from a rejected render or a different plugin configuration.
    pub(crate) fn verify_point(&mut self, first: Option<&Self>) {
        if self.rejection.is_none() {
            self.rejection = crate::curve::verify_point(self, first).err();
        }
        if self.rejection.is_some()
            && let Some(delay) = self.analysis.as_mut().and_then(|a| a.delay.as_mut())
            && delay.fit.is_some()
        {
            delay.fit = None;
            delay.unavailable = Some(crate::delay::Reason::RejectedCapture);
        }
    }

    /// Show requested edits alongside their resolved positions and readback.
    pub fn print_settings(&self) {
        crate::schedule::print(&self.plan.schedule);
        for p in &self.parameters {
            if let Some(setting) = &p.setting {
                let rounded = if setting.quantized {
                    " (quantized)"
                } else {
                    ""
                };
                println!(
                    "#{} {}: {} → {}{rounded}, effective {} ({})",
                    p.id,
                    p.title,
                    setting.original.request,
                    setting.resolved_normalized,
                    p.effective_normalized
                        .map_or_else(|| "unknown".into(), |v| v.to_string()),
                    p.display.as_deref().unwrap_or("unknown")
                );
            }
        }
    }
}

pub fn run(
    path: &Path,
    class_id: Option<&str>,
    settings: Settings,
    probe: Probe,
    controls: crate::controls::Overrides,
) -> Result<Report, Diagnostic> {
    run_with_artifacts(
        path,
        class_id,
        settings,
        probe,
        controls,
        &mut Default::default(),
    )
}

pub fn run_with_artifacts(
    path: &Path,
    class_id: Option<&str>,
    settings: Settings,
    probe: Probe,
    controls: crate::controls::Overrides,
    artifacts: &mut crate::artifacts::Artifacts,
) -> Result<Report, Diagnostic> {
    run_plan(
        path,
        class_id,
        Plan::new(settings, probe)?,
        controls,
        artifacts,
    )
}

pub fn run_plan(
    path: &Path,
    class_id: Option<&str>,
    plan: Plan,
    controls: crate::controls::Overrides,
    artifacts: &mut crate::artifacts::Artifacts,
) -> Result<Report, Diagnostic> {
    use crate::controls::Origin;
    let mut requests = controls.requests()?;
    if matches!(plan.probe, Probe::Motion(_)) {
        for (index, request) in requests.iter_mut().enumerate() {
            request.origin = Origin::Capture(index);
        }
    }
    let (mut report, audio) = render(path, class_id, plan, &requests)?;
    if report.plan.strict_controls {
        report.verify_point(None);
    }
    if report.rejection.is_none()
        && let (Some(analysis), Some(audio)) = (&mut report.analysis, &audio)
        && analysis.motion.is_some()
        && analysis.first_non_finite.is_none()
    {
        let mut edits = std::collections::BTreeMap::new();
        for parameter in &report.parameters {
            if let Some(setting) = &parameter.setting
                && let Origin::Capture(index) = setting.original.origin
            {
                edits.insert(
                    index,
                    ControlEdit {
                        id: parameter.id,
                        units: setting.units.clone(),
                        discrete: setting.discrete,
                        intervals: setting.intervals,
                    },
                );
            }
        }
        analysis.verification = Some(Box::new(MotionVerification {
            sample_sha256: sample_sha256(&audio.input),
            frames: audio.input[0].len(),
            editable_ids: report
                .parameters
                .iter()
                .filter(|p| p.editable)
                .map(|p| p.id)
                .collect(),
            control_edits: edits.into_values().collect(),
        }));
    }
    artifacts.invalid_audio(1, &report, audio.as_ref());
    if let Some(audio) = &audio {
        artifacts.single_plot(1, &report, audio);
    }
    // Keep diagnostic plots and channel statuses for unavailable readings.
    if report.rejection.is_none()
        && let Some(analysis) = &report.analysis
        && analysis.first_non_finite.is_none()
        && let Some(sweep) = &analysis.sweep
        && sweep.outputs.iter().all(|o| o.unavailable.is_some())
    {
        report.rejection = Some(Diagnostic::invalid(
            "unavailable_sweep",
            "no channel yielded an impulse response; check excitation and capture tail",
        ));
    }
    if report.rejection.is_none()
        && let Some(analysis) = &report.analysis
        && analysis.first_non_finite.is_none()
        && let Some(steps) = &analysis.steps
        && let Some((step, channel)) = steps.rows.iter().find_map(|row| {
            row.outputs
                .iter()
                .find(|o| o.fundamental_gain_db.is_none())
                .map(|o| (row.step, o.channel))
        })
    {
        report.rejection = Some(Diagnostic::invalid(
            "unavailable_fundamental",
            format!("step {step} {channel}: fundamental unresolved or below floor"),
        ));
    }
    if report.rejection.is_none()
        && let Some(imd) = report.analysis.as_ref().and_then(|a| a.imd.as_ref())
        && let Some(output) = imd.outputs.iter().find(|o| o.ambiguous())
    {
        report.rejection = Some(Diagnostic::invalid(
            "unavailable_imd",
            format!(
                "{}: ambiguous product or unavailable reference",
                output.channel
            ),
        ));
    }
    Ok(report)
}

/// Keep this point's buffers for additional analysis only after raw validation.
pub(crate) fn render(
    path: &Path,
    class_id: Option<&str>,
    plan: Plan,
    requests: &[crate::controls::Request],
) -> Result<(Report, Option<Audio>), Diagnostic> {
    let mut plan = plan;
    if plan.isolated_channel().is_some() || plan.trajectory_plan.is_some() {
        plan.prepare_shared()?;
    }
    let render = host::render(path, class_id, &plan, requests, None, None)?;
    observe(plan, render)
}

pub(crate) fn observe(
    mut plan: Plan,
    render: Rendered,
) -> Result<(Report, Option<Audio>), Diagnostic> {
    let analysis = render
        .audio
        .as_ref()
        .map(|audio| {
            analyze_channels(
                &plan,
                &audio.input,
                &audio.output,
                render.latency_frames as usize,
                0,
            )
        })
        .transpose()?;
    // Reports can span hundreds of independent pairs; retain no input buffers.
    if plan.strict_controls && plan.source.is_none() {
        plan.prepared = None;
    }
    plan.schedule = render.schedule;
    let report = Report {
        tool_version: env!("CARGO_PKG_VERSION"),
        host_version: render.host_version,
        os: std::env::consts::OS,
        cpu: std::env::consts::ARCH,
        plugin: render.plugin,
        parameters: render.parameters,
        sample_format: "float32",
        plan,
        latency_frames: render.latency_frames,
        analysis,
        rejection: render.rejection,
        diagnostics: render.diagnostics,
    };
    Ok((report, render.audio))
}
