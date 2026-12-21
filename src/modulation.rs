//! Follow one narrowband component on the already latency-aligned timeline.
//! A phase track can cross the branch cut, but never a dropout. One carrier
//! gives no information about the unknown number of whole turns of delay.

pub(crate) mod cycle;
mod pitch;
pub use cycle::{Cycle, Unit};
pub use pitch::{Pitch, PitchUnavailable, Shift};

use crate::host::Diagnostic;
use crate::phase::principal;
use clap::Args;
use rustfft::num_complex::Complex64;
use serde::{Deserialize, Serialize};
use std::f64::consts::{FRAC_PI_2, TAU};

const FLOOR: f64 = 1e-5;
const SIGMA_SECONDS: f64 = 0.00085;

#[derive(Args, Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Modulation {
    /// Sine carrier, at least 800 Hz away from DC and Nyquist.
    #[arg(long, default_value_t = crate::probe::DEFAULT_FREQUENCY_HZ)]
    pub frequency_hz: f64,
    /// Carrier peak above −100 and at most 0 dBFS.
    #[arg(long, allow_hyphen_values = true, default_value_t = crate::probe::DEFAULT_LEVEL_DBFS_PEAK)]
    pub level_dbfs_peak: f64,
}

impl std::fmt::Display for Modulation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "modulation {} Hz at {} dBFS peak",
            self.frequency_hz, self.level_dbfs_peak
        )
    }
}

#[derive(Debug, Serialize)]
pub struct Capture {
    pub window_frames: usize,
    pub hop_frames: usize,
    pub removed_frames: usize,
    pub outputs: Vec<Output>,
    pub stereo: Stereo,
}

#[derive(Debug, Default, Serialize)]
pub struct Stereo {
    pub amplitude_rad: Option<f64>,
    pub frequency_rad: Option<f64>,
    pub phase_rad: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub channel: &'static str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub compact: bool,
    pub points: Vec<Point>,
    #[serde(skip_serializing_if = "Pitch::implicit")]
    pub pitch: Pitch,
    pub amplitude: Option<Cycle>,
    pub frequency: Option<Cycle>,
    pub phase: Option<Cycle>,
}

#[derive(Debug, Serialize)]
pub struct Point {
    /// Center frame of an odd, complete window, in input time.
    pub frame: usize,
    pub amplitude_peak: f64,
    pub phase_rad: Option<f64>,
    pub deviation_hz: Option<f64>,
    // Retain the observed projection, but never score filter droop as tremolo.
    #[serde(skip)]
    out_of_band: bool,
}

fn radius(rate: u32) -> usize {
    (f64::from(rate) * 0.005).round() as usize
}

impl Modulation {
    pub(crate) fn validate(self, frames: usize, rate: u32) -> Result<(), Diagnostic> {
        if !(800.0..=f64::from(rate) / 2.0 - 800.0).contains(&self.frequency_hz) {
            return Err(Diagnostic::invalid(
                "invalid_frequency",
                "expected carrier at least 800 Hz from DC and Nyquist",
            ));
        }
        if !(self.level_dbfs_peak > -100.0 && self.level_dbfs_peak <= 0.0) {
            return Err(Diagnostic::invalid(
                "invalid_level",
                "expected -100 < carrier peak <= 0 dBFS",
            ));
        }
        if frames <= 2 * radius(rate) {
            return Err(Diagnostic::invalid(
                "unavailable_window",
                "allow one complete modulation window (over 10 ms)",
            ));
        }
        Ok(())
    }

    pub(crate) fn analyze<'a>(
        self,
        start: usize,
        rate: u32,
        removed_frames: usize,
        input: &[f32],
        channels: impl Iterator<Item = (&'static str, Option<&'a [f32]>)>,
    ) -> Capture {
        let hop_frames = (f64::from(rate) * 0.002).round() as usize;
        let point_rate = f64::from(rate) / hop_frames as f64;
        let kernel = Kernel::new(self.frequency_hz, rate, hop_frames);
        let window_frames = kernel.weights.len();
        let reference: Vec<_> = input
            .windows(window_frames)
            .step_by(hop_frames)
            .map(|samples| kernel.project(samples).0)
            .collect();
        let outputs: Vec<_> = channels
            .map(|(channel, samples)| {
                let mut points: Vec<_> = samples
                    .unwrap_or_default()
                    .windows(window_frames)
                    .step_by(hop_frames)
                    .zip(&reference)
                    .enumerate()
                    .map(|(i, (window, &carrier))| {
                        let frame = start + window_frames / 2 + i * hop_frames;
                        kernel.point(frame, window, carrier, hop_frames)
                    })
                    .collect();
                unwrap_phase_and_differentiate(&mut points, point_rate);
                Output::new(channel, points, point_rate, self.frequency_hz)
            })
            .collect();
        let stereo = match outputs.as_slice() {
            [l, r] => Stereo {
                amplitude_rad: cycle::offset(&l.amplitude, &r.amplitude),
                frequency_rad: cycle::offset(&l.frequency, &r.frequency),
                phase_rad: cycle::offset(&l.phase, &r.phase),
            },
            _ => Stereo::default(),
        };
        Capture {
            window_frames,
            hop_frames,
            removed_frames,
            outputs,
            stereo,
        }
    }
}

/// Average three Gaussian projections a half-hop apart with weights 1:2:1.
/// This puts a double zero at the actual point rate before decimation: motion
/// near that rate would otherwise fold into the slow band. The Gaussian
/// suppresses the higher images and fits inside the same ±5 ms window.
struct Kernel {
    weights: Vec<(Complex64, f64, f64)>,
    half_hop_sigma: f64,
}

impl Kernel {
    fn new(hz: f64, rate: u32, hop: usize) -> Self {
        let half = radius(rate);
        let half_hop_sigma = hop as f64 / (2.0 * f64::from(rate) * SIGMA_SECONDS);
        let gaussian = |u: f64| (-0.5 * u * u).exp();
        let mut sum = 0.0;
        let mut weights: Vec<_> = (0..=2 * half)
            .map(|i| {
                let t = (i as f64 - half as f64) / f64::from(rate);
                let u = t / SIGMA_SECONDS;
                let left = gaussian(u + half_hop_sigma);
                let right = gaussian(u - half_hop_sigma);
                let w = left + 2.0 * gaussian(u) + right;
                sum += w;
                // Each Gaussian's first moment is relative to its own center.
                let moment = u + half_hop_sigma * (left - right) / w;
                (Complex64::from_polar(2.0 * w, -TAU * hz * t), moment, w)
            })
            .collect();
        for (osc, _, w) in &mut weights {
            *osc /= sum;
            *w /= sum;
        }
        Self {
            weights,
            half_hop_sigma,
        }
    }

    fn project(&self, samples: &[f32]) -> (Complex64, Complex64, f64) {
        let mut z = Complex64::default();
        let mut moment = Complex64::default();
        let mut power = 0.0;
        for (&x, &(osc, u, w)) in samples.iter().zip(&self.weights) {
            let x = f64::from(x);
            let v = osc * x;
            z += v;
            moment += v * u;
            power += w * x * x;
        }
        (z, moment, power)
    }

    fn point(&self, frame: usize, samples: &[f32], carrier: Complex64, hop: usize) -> Point {
        let (z, moment, power) = self.project(samples);
        let mut amplitude_peak = z.norm();
        let mut phase_rad = None;
        let mut out_of_band = false;
        let center = samples.len() / 2;
        // A silent hop can straddle two points. Evidence on just one side
        // of either center must not join the phase runs across that gap.
        let audible = |slice: &[f32]| slice.iter().any(|x| f64::from(x.abs()) > FLOOR);
        let continuous = audible(&samples[center - hop / 2..center])
            && audible(&samples[center..center + hop / 2]);
        if amplitude_peak > FLOOR && continuous && carrier.norm() > FLOOR {
            // At a local offset ω radians per σ each moment is iω times
            // its projection. Undo both Gaussian and 1:2:1 filter droop so
            // vibrato alone doesn't appear as twice-rate tremolo.
            let omega = (moment / z).im;
            out_of_band = omega.abs() >= TAU * 125.0 * SIGMA_SECONDS;
            // Require at least half the local power in the projection
            // (a sine of peak |z| has power |z|²/2) before tracking phase.
            if !out_of_band && z.norm_sqr() >= power {
                let cosine = (0.5 * omega * self.half_hop_sigma).cos();
                amplitude_peak *= (0.5 * omega * omega).exp() / cosine.powi(2);
                phase_rad = Some((z * carrier.conj()).arg());
            }
        }
        Point {
            frame,
            amplitude_peak,
            phase_rad,
            deviation_hz: None,
            out_of_band,
        }
    }
}

fn unwrap_phase_and_differentiate(points: &mut [Point], point_rate: f64) {
    let mut last = None;
    for point in points.iter_mut() {
        if let (Some(prev), Some(current)) = (last, point.phase_rad) {
            let step = principal(current - prev);
            point.phase_rad = (step.abs() < FRAC_PI_2).then_some(prev + step);
        }
        last = point.phase_rad;
    }
    for run in points.split_mut(|p| p.phase_rad.is_none()) {
        for i in 1..run.len().saturating_sub(1) {
            let delta = run[i + 1].phase_rad.unwrap() - run[i - 1].phase_rad.unwrap();
            run[i].deviation_hz = Some(delta * point_rate / (2.0 * TAU));
        }
    }
}

impl Output {
    fn new(channel: &'static str, points: Vec<Point>, rate: f64, carrier_hz: f64) -> Self {
        // A fit must cover the whole trajectory. The centered derivative has
        // no samples at either edge even for a perfectly continuous carrier.
        let fit = |slice: &[Point], read: fn(&Point) -> Option<f64>, unit| {
            let values = slice.iter().map(read).collect::<Option<Vec<_>>>()?;
            Cycle::estimate(&values, rate, unit)
        };
        let amplitude = fit(
            &points,
            |p| (!p.out_of_band).then_some(p.amplitude_peak),
            Unit::Percent,
        );
        let phase = fit(&points, |p| p.phase_rad, Unit::Rad);
        let frequency = points
            .get(1..points.len().saturating_sub(1))
            .and_then(|inner| fit(inner, |p| p.deviation_hz, Unit::Hz));
        Self {
            channel,
            compact: false,
            pitch: Pitch::estimate(&points, carrier_hz, rate),
            points,
            amplitude,
            frequency,
            phase,
        }
    }
}

impl Capture {
    pub fn output(&self, channel: &str) -> Option<&Output> {
        self.outputs.iter().find(|o| o.channel == channel)
    }

    pub(crate) fn print(&self) {
        println!(
            "  modulation: {}-frame window, {}-frame hop",
            self.window_frames, self.hop_frames
        );
        for o in &self.outputs {
            println!(
                "  {}: {} points, {} with phase",
                o.channel,
                o.points.len(),
                o.points.iter().filter(|p| p.phase_rad.is_some()).count()
            );
            let pitch = &o.pitch;
            print!(
                "    pitch: {}/{} valid, longest run {} points",
                pitch.valid_points, pitch.total_points, pitch.longest_run_points
            );
            if let (Some(hz), Some(cents), Some(mad)) =
                (pitch.median_hz, pitch.median_cents, pitch.mad_hz)
            {
                print!(", median {hz:+.5} Hz ({cents:+.5} cents), MAD {mad:.5} Hz");
            }
            match pitch.unavailable {
                None => println!(", stable"),
                Some(reason) => println!(", no stable shift ({reason})"),
            }
            for (name, fit) in [
                ("amplitude", &o.amplitude),
                ("frequency", &o.frequency),
                ("phase", &o.phase),
            ] {
                if let Some(c) = fit {
                    println!(
                        "    {name}: {:.5} Hz, depth {:.5} {}, {:.2} cycles, periodicity {:.4}",
                        c.rate_hz, c.depth, c.depth_unit, c.cycles_observed, c.periodicity
                    );
                } else {
                    println!("    {name}: no stable cycle");
                }
            }
        }
        for (name, offset) in [
            ("amplitude", self.stereo.amplitude_rad),
            ("frequency", self.stereo.frequency_rad),
            ("phase", self.stereo.phase_rad),
        ] {
            if let Some(rad) = offset {
                println!("  {name} right − left: {rad:+.5} rad");
            }
        }
    }
}
