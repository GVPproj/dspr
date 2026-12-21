//! Stepped sine with continuous phase and plugin state. Unlike a response
//! curve, the same frequency can be revisited after a different history.

use crate::curve::{Unavailable, fundamental_gain_db};
use crate::host::Diagnostic;
use crate::measurement::measure;
use serde::Serialize;
use std::f64::consts::TAU;
use std::ops::Range;

#[derive(clap::Args, Clone, Debug, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Steps {
    /// 2–256 comma-separated frequencies below Nyquist, in playback order. Repeats allowed.
    #[arg(long, required = true, value_delimiter = ',')]
    pub frequencies_hz: Vec<f64>,
    /// Constant sine peak in dBFS, above −120 and at most 0.
    #[arg(long, allow_hyphen_values = true, default_value_t = crate::probe::DEFAULT_LEVEL_DBFS_PEAK)]
    pub level_dbfs_peak: f64,
    /// Skip this many input frames at the start of every step, including the first.
    #[arg(long, default_value_t = 0)]
    pub discard_frames: usize,
}

#[derive(Debug, Serialize)]
pub struct Capture {
    /// Full stimulus, including settling, frame-interleaved little-endian f32.
    pub sample_sha256: String,
    pub removed_frames: usize,
    pub rows: Vec<Row>,
}

#[derive(Debug, Serialize)]
pub struct Row {
    /// One-based in playback order, including repeated frequencies.
    pub step: usize,
    pub frequency_hz: f64,
    /// Absolute, half-open frame ranges on the input timeline.
    pub discard: Range<usize>,
    pub measurement: Range<usize>,
    pub input_rms: f64,
    pub outputs: Vec<Output>,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub channel: &'static str,
    pub output_rms: Option<f64>,
    pub rms_gain_db: Option<f64>,
    pub rms_unavailable: Option<RmsUnavailable>,
    pub fundamental_gain_db: Option<f64>,
    pub fundamental_unavailable: Option<Unavailable>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RmsUnavailable {
    SilentOutput,
    InvalidAudio,
}

impl Capture {
    pub(crate) fn print(&self) {
        fn gain(value: Option<f64>, reason: &Option<impl std::fmt::Debug>) -> String {
            match (value, reason) {
                (Some(db), _) => format!("{db:+.3} dB"),
                (_, Some(reason)) => format!("unavailable ({reason:?})"),
                _ => "unavailable".into(),
            }
        }
        println!("  stimulus sha256 {}", self.sample_sha256);
        for row in &self.rows {
            println!(
                "  step {} · {} Hz · discard [{}, {}) · measure [{}, {})",
                row.step,
                row.frequency_hz,
                row.discard.start,
                row.discard.end,
                row.measurement.start,
                row.measurement.end
            );
            for out in &row.outputs {
                println!(
                    "    {}  RMS gain {}  fundamental gain {}",
                    out.channel,
                    gain(out.rms_gain_db, &out.rms_unavailable),
                    gain(out.fundamental_gain_db, &out.fundamental_unavailable)
                );
            }
        }
    }
}

impl Steps {
    fn segments(&self, frames: Range<usize>) -> impl Iterator<Item = (Range<usize>, f64)> {
        let length = frames.len().div_ceil(self.frequencies_hz.len());
        crate::windows::ranges(frames, length, length).zip(self.frequencies_hz.iter().copied())
    }

    pub(crate) fn validate(&self, frames: Range<usize>, rate: u32) -> Result<(), Diagnostic> {
        let invalid = |message| Diagnostic::invalid("invalid_steps", message);
        if !(2..=256).contains(&self.frequencies_hz.len()) {
            return Err(invalid("expected 2–256 frequencies"));
        }
        if !(self.level_dbfs_peak > crate::curve::FLOOR_DBFS_PEAK && self.level_dbfs_peak <= 0.) {
            return Err(invalid("expected −120 < level ≤ 0 dBFS peak"));
        }
        let rate = f64::from(rate);
        if self
            .frequencies_hz
            .iter()
            .any(|&hz| !(hz > 0. && hz < rate / 2.))
        {
            return Err(invalid(
                "expected all frequencies above zero and below Nyquist",
            ));
        }
        if self
            .segments(frames)
            .filter(|(range, hz)| {
                range.len().saturating_sub(self.discard_frames) as f64 >= (10. * rate / hz).ceil()
            })
            .count()
            != self.frequencies_hz.len()
        {
            return Err(invalid(
                "each step needs ten cycles after discard; increase --measure-ms or reduce --discard-frames",
            ));
        }
        Ok(())
    }

    pub(crate) fn generate(&self, frames: Range<usize>, rate: u32) -> Vec<f32> {
        let mut input = Vec::with_capacity(frames.end);
        let mut phase = 0.;
        let peak = crate::signal::amplitude(self.level_dbfs_peak);
        for (segment, hz) in self.segments(frames) {
            let increment = TAU * hz / f64::from(rate);
            // Include settling at the first frequency. Advance the phase once
            // per segment to avoid accumulating sample-by-sample roundoff.
            let length = segment.end - input.len();
            input.extend((0..length).map(|i| (peak * (phase + i as f64 * increment).sin()) as f32));
            phase = (phase + length as f64 * increment) % TAU;
        }
        input
    }

    pub(crate) fn analyze<'a>(
        &self,
        frames: Range<usize>,
        rate: u32,
        removed_frames: usize,
        sample_sha256: String,
        stimulus: &[f32],
        aligned: impl Iterator<Item = (&'static str, Option<&'a [f32]>)> + Clone,
    ) -> Capture {
        let origin = frames.start;
        let mut rows = Vec::with_capacity(self.frequencies_hz.len());
        for (segment, frequency_hz) in self.segments(frames) {
            let discard = segment.start..segment.start + self.discard_frames;
            let measurement = discard.end..segment.end;
            let window = measurement.start - origin..measurement.end - origin;
            let input = &stimulus[window.clone()];
            let reference = measure(input).expect("validated step");
            let mut outputs = Vec::new();
            for (channel, samples) in aligned.clone() {
                let samples = samples.map(|s| &s[window.clone()]);
                let levels = samples.and_then(measure);
                let rms = levels.ok_or(RmsUnavailable::InvalidAudio).and_then(|l| {
                    l.rms_gain_db_from(&reference)
                        .filter(|db| db.is_finite())
                        .ok_or(RmsUnavailable::SilentOutput)
                });
                let fit = samples
                    .ok_or(Unavailable::InvalidAudio)
                    .and_then(|s| fundamental_gain_db(input, s, rate, frequency_hz));
                outputs.push(Output {
                    channel,
                    output_rms: levels.map(|l| l.rms),
                    rms_gain_db: rms.as_ref().ok().copied(),
                    rms_unavailable: rms.err(),
                    fundamental_gain_db: fit.as_ref().ok().copied(),
                    fundamental_unavailable: fit.err(),
                });
            }
            rows.push(Row {
                step: rows.len() + 1,
                frequency_hz,
                discard,
                measurement,
                input_rms: reference.rms,
                outputs,
            });
        }
        Capture {
            sample_sha256,
            removed_frames,
            rows,
        }
    }
}
