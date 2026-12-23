//! Stereo delay: one independent observation per input, one timeline per
//! observation. Measure compact packets, not the peak of an assumed dry path.

mod details;
pub use details::{Details, Options, Preview, PreviewReturn, Request};
mod gate;
pub use gate::{Gate, GateProblem, Gated};
mod cluster;
pub use cluster::Cluster;
mod run;
pub use run::Report;

use crate::host::Diagnostic;
use crate::impulse::{self, Impulse, Kind, Marker, Tap};
use crate::probe::{Layout, Plan, Probe, Settings};
use rustfft::num_complex::Complex64;
use serde::Serialize;
use std::fmt;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, serde::Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub(crate) const BOTH: [Self; 2] = [Self::Left, Self::Right];

    pub fn name(self) -> &'static str {
        Layout::Stereo.channels()[self as usize]
    }
}

impl fmt::Display for Side {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(clap::Args, Clone, Copy, Debug, Serialize)]
pub struct Delay {
    /// Zeros inside the capture before the impulse, after settling.
    #[arg(long, default_value_t = Delay::DEFAULT.offset_frames)]
    pub offset_frames: usize,
    /// Signed linear sample value, nonzero and within [-1, 1].
    #[arg(long, allow_hyphen_values = true, default_value_t = Delay::DEFAULT.amplitude)]
    #[serde(serialize_with = "impulse::serialize_sample")]
    pub amplitude: f64,
    /// Absolute linear crossing threshold. Set above noise; readings need 4× headroom.
    #[arg(long, default_value_t = Delay::DEFAULT.threshold)]
    pub threshold: f32,
}

impl Delay {
    pub(crate) const DEFAULT: Self = Self {
        offset_frames: 0,
        amplitude: 0.5,
        threshold: 0.00001,
    };

    pub fn plans(self, settings: Settings) -> Result<[Plan; 2], Diagnostic> {
        let plan = |input| Plan::new(settings, Probe::Delay { input, pulse: self });
        Ok([plan(Side::Left)?, plan(Side::Right)?])
    }

    pub(crate) fn impulse(self) -> Impulse {
        Impulse {
            offset_frames: self.offset_frames,
            amplitude: self.amplitude,
            threshold: self.threshold,
            hold_frames: 1, // Only use the tap detector, not the tail hold.
        }
    }
}

#[derive(Serialize)]
pub struct Capture {
    #[serde(skip)]
    pub input: Side,
    pub stimulus_frame: usize,
    pub removed_frames: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Box<Details>>,
    pub tap_separation_frames: usize,
    pub low_hz: [f64; 2],
    pub high_hz: [f64; 2],
    pub outputs: [Path; 2],
    pub returns: Vec<Return>,
    pub fit: Option<Fit>,
    pub unavailable: Option<Reason>,
}

#[derive(Serialize)]
pub struct Path {
    pub channel: Side,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_gain: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<Cluster>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<Reason>,
    pub status: Status,
    pub returns: usize,
}

#[derive(Serialize)]
pub struct Return {
    pub channel: Side,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cluster: Option<Box<Cluster>>,
    pub onset_frame: usize,
    pub delay_frames: usize,
    pub peak: Marker,
    pub peak_gain_db: f64,
    pub gate: Option<Range<usize>>,
    pub low_db: Option<f64>,
    pub high_db: Option<f64>,
    pub low_change_db: Option<f64>,
    pub high_change_db: Option<f64>,
    pub unavailable: Option<Reason>,
    #[serde(skip)]
    energy: f64,
}

#[derive(Serialize)]
pub struct Fit {
    pub alternating: bool,
    pub first_crossed: bool,
    pub spacing_frames: f64,
    pub spacing_ms: f64,
    pub max_error_frames: f64,
    pub low_db_per_repeat: Option<f64>,
    pub high_db_per_repeat: Option<f64>,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Detected,
    Absent,
    Unresolved,
    InvalidAudio,
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Detected => "detected",
            Self::Absent => "absent",
            Self::Unresolved => "unresolved",
            Self::InvalidAudio => "invalid_audio",
        })
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    RejectedCapture,
    InvalidAudio,
    EarlyActivity,
    Overlap,
    CaptureLimit,
    Weak,
    AmbiguousCluster,
    UnresolvedReturn,
    InsufficientRepeats,
    IrregularSpacing,
    InconsistentRoute,
    Unstable,
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::RejectedCapture => "rejected capture",
            Self::InvalidAudio => "invalid audio",
            Self::EarlyActivity => "early activity",
            Self::Overlap => "overlap",
            Self::CaptureLimit => "capture limit",
            Self::Weak => "weak return",
            Self::AmbiguousCluster => "ambiguous cluster",
            Self::UnresolvedReturn => "unresolved return",
            Self::InsufficientRepeats => "insufficient repeats",
            Self::IrregularSpacing => "irregular spacing",
            Self::InconsistentRoute => "inconsistent route",
            Self::Unstable => "unstable decay or polarity",
        })
    }
}

// Nine uniformly spaced DTFT samples including the edges. Averaging *dB*
// makes a cascade additive, unlike the log of an integrated power ratio
// which reweights the band as the input spectrum changes on every pass.
const LOW: [f64; 2] = [1. / 64., 1. / 32.];
const HIGH: [f64; 2] = [1. / 4., 3. / 8.];

#[derive(Serialize)]
pub struct BandMinimum {
    pub frequency_hz: f64,
    /// Linear output magnitude, before dividing by the input impulse.
    pub magnitude: f64,
}

/// In priority order for exact ties between the three linear bounds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FloorSource {
    Threshold,
    SubthresholdSum,
    Roundoff,
}

impl fmt::Display for FloorSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Threshold => "threshold",
            Self::SubthresholdSum => "subthreshold_sum",
            Self::Roundoff => "roundoff",
        })
    }
}

impl Serialize for FloorSource {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[derive(Serialize)]
pub struct BandSupport {
    pub floor: f64,
    pub floor_source: FloorSource,
    pub low: BandMinimum,
    pub high: BandMinimum,
}

fn band(
    samples: &[f32],
    [lo, hi]: [f64; 2],
    reference: f64,
    floor: f64,
    rate: u32,
) -> (Option<f64>, BandMinimum) {
    let mut sum = 0.;
    let mut minimum = BandMinimum {
        frequency_hz: 0.,
        magnitude: f64::INFINITY,
    };
    for i in 0..=8 {
        let frequency = lo + (hi - lo) * f64::from(i) / 8.;
        let z = Complex64::from_polar(1., -std::f64::consts::TAU * frequency);
        let magnitude = samples
            .iter()
            .rev()
            .fold(Complex64::default(), |acc, &y| acc * z + f64::from(y))
            .norm();
        // Keep scanning after a failure. Strict comparison retains the
        // lowest frequency on an exact tie, including a flat response.
        if magnitude < minimum.magnitude {
            minimum = BandMinimum {
                frequency_hz: frequency * f64::from(rate),
                magnitude,
            };
        }
        if magnitude >= floor {
            sum += 20. * (magnitude / reference).log10();
        }
    }
    ((minimum.magnitude >= floor).then_some(sum / 9.), minimum)
}

struct PacketReadings {
    energy: f64,
    low_db: Option<f64>,
    high_db: Option<f64>,
    support: BandSupport,
}

fn readings(packet: &[f32], pulse: Delay, rate: u32) -> PacketReadings {
    let energy = packet.iter().map(|&y| f64::from(y).powi(2)).sum();
    let reference = f64::from(pulse.impulse().sample()).abs();
    // Bound coherent leakage from subthreshold padding. At very small
    // thresholds a true notch must not turn floating-point roundoff into
    // a measured band, even on an otherwise noise-free impulse.
    let mut padding = 0.;
    let mut total = 0.;
    for &sample in packet {
        total += f64::from(sample).abs();
        if sample.abs() < pulse.threshold {
            padding += f64::from(sample).abs();
        }
    }
    let roundoff = f64::EPSILON * packet.len() as f64 * total;
    let threshold = f64::from(pulse.threshold);
    let bound = threshold.max(padding).max(roundoff);
    let floor_source = if bound == threshold {
        FloorSource::Threshold
    } else if bound == padding {
        FloorSource::SubthresholdSum
    } else {
        FloorSource::Roundoff
    };
    let floor = 4. * bound;
    let (low_db, low) = band(packet, LOW, reference, floor, rate);
    let (high_db, high) = band(packet, HIGH, reference, floor, rate);
    PacketReadings {
        energy,
        low_db,
        high_db,
        support: BandSupport {
            floor,
            floor_source,
            low,
            high,
        },
    }
}

impl Return {
    fn measure(&mut self, packet: &[f32], pulse: Delay, rate: u32, previous: Option<&Self>) {
        let measured = readings(packet, pulse, rate);
        self.energy = measured.energy;
        self.low_db = measured.low_db;
        self.high_db = measured.high_db;
        if let Some(prev) = previous {
            self.low_change_db = self.low_db.zip(prev.low_db).map(|(b, a)| b - a);
            self.high_change_db = self.high_db.zip(prev.high_db).map(|(b, a)| b - a);
        }
    }
}

impl Delay {
    fn detect(
        self,
        details: bool,
        input: Side,
        window: Range<usize>,
        rate: u32,
        removed_frames: usize,
        samples: [Option<&[f32]>; 2],
    ) -> Capture {
        let channels = Layout::Stereo.channels().iter().copied().zip(samples);
        let detected = self
            .impulse()
            .analyze(window.clone(), rate, removed_frames, channels);
        let stimulus_frame = detected.stimulus_frame;
        let separation = detected.tap_separation_frames;
        // A missing output may hide intervening returns on the merged timeline.
        let invalid_audio = samples.contains(&None);
        let mut outputs = Side::BOTH.map(|channel| Path {
            channel,
            prompt: None,
            prompt_gain: samples[channel as usize].filter(|_| details).map(|audio| {
                f64::from(audio[self.offset_frames]) / f64::from(self.impulse().sample())
            }),
            unavailable: None,
            status: Status::Absent,
            returns: 0,
        });
        let mut early = false;
        let mut previous_end = window.start;
        let mut events = Vec::new();
        for (index, output) in detected.outputs.into_iter().enumerate() {
            let Some(echoes) = output.echoes else {
                if output.status == impulse::Status::InvalidAudio {
                    outputs[index].status = Status::InvalidAudio;
                    outputs[index].unavailable = details.then_some(Reason::InvalidAudio);
                }
                continue;
            };
            for tap in echoes.events {
                if tap.kind == Kind::Return {
                    events.push((index, tap));
                } else {
                    previous_end = previous_end.max(tap.active.end);
                    early |= tap.kind == Kind::Early;
                    // A prompt and a second spike inside one cluster are
                    // not evidence of an absent path.
                    let audio = samples[index].unwrap();
                    let compact = self.compact(&tap, audio, window.start, separation);
                    if details && tap.kind == Kind::Prompt {
                        outputs[index].prompt = Some(cluster(&tap, audio, window.start, !compact));
                    }
                    if tap.kind == Kind::Early || !compact {
                        outputs[index].status = Status::Unresolved;
                        outputs[index].unavailable =
                            details.then_some(if tap.kind == Kind::Early {
                                Reason::EarlyActivity
                            } else {
                                Reason::AmbiguousCluster
                            });
                    }
                }
            }
        }
        events.sort_by_key(|(_, tap)| tap.active.start);
        let mut returns: Vec<Return> = Vec::with_capacity(events.len());
        for (i, (index, tap)) in events.iter().enumerate() {
            let path = &mut outputs[*index];
            path.returns += 1;
            let onset = tap.active.start;
            let end = tap.active.end;
            // A long cluster on the other output can straddle multiple events.
            let overlap = (previous_end != window.start && onset < previous_end + separation)
                || events
                    .get(i + 1)
                    .is_some_and(|(_, next)| next.active.start < end + separation);
            previous_end = previous_end.max(end);
            let audio = samples[*index].expect("detected output has samples");
            let compact = self.compact(tap, audio, window.start, separation);
            let gate = if overlap {
                Err(Reason::Overlap)
            } else if onset < window.start + separation || end + separation > window.end {
                Err(Reason::CaptureLimit)
            } else if !compact {
                Err(Reason::AmbiguousCluster)
            } else if tap.marker.amplitude.abs() < 4. * self.threshold {
                Err(Reason::Weak)
            } else {
                let pad = separation / 2;
                Ok(onset - pad..end + pad)
            };
            let mut event = Return {
                channel: path.channel,
                cluster: details.then(|| Box::new(cluster(tap, audio, window.start, !compact))),
                onset_frame: onset,
                delay_frames: onset - stimulus_frame,
                peak: tap.marker,
                peak_gain_db: tap.gain_db(),
                gate: None,
                low_db: None,
                high_db: None,
                low_change_db: None,
                high_change_db: None,
                unavailable: None,
                energy: 0.,
            };
            match gate {
                Err(reason) => {
                    path.status = Status::Unresolved;
                    if details {
                        path.unavailable.get_or_insert(reason);
                    }
                    event.unavailable = Some(reason);
                }
                Ok(range) => {
                    if path.status == Status::Absent {
                        path.status = Status::Detected;
                    }
                    let packet = &audio[range.start - window.start..range.end - window.start];
                    event.gate = Some(range);
                    let previous = if invalid_audio { None } else { returns.last() };
                    event.measure(packet, self, rate, previous);
                }
            }
            returns.push(event);
        }
        let result = if invalid_audio {
            Err(Reason::InvalidAudio)
        } else if early {
            Err(Reason::EarlyActivity)
        } else if outputs.iter().any(|p| p.status == Status::Unresolved) {
            Err(Reason::UnresolvedReturn)
        } else {
            fit(input, &returns, rate)
        };
        Capture {
            input,
            details: None,
            stimulus_frame,
            removed_frames,
            tap_separation_frames: separation,
            low_hz: LOW.map(|f| f * f64::from(rate)),
            high_hz: HIGH.map(|f| f * f64::from(rate)),
            outputs,
            returns,
            unavailable: result.as_ref().err().copied(),
            fit: result.ok(),
        }
    }

    // Unlike a single-sample tap, a filtered packet can have many crossings.
    // Accept one compact lobe, never separated spikes hidden in one cluster.
    fn compact(self, tap: &Tap, audio: &[f32], start: usize, separation: usize) -> bool {
        let active = &audio[tap.active.start - start..tap.active.end - start];
        let peak = tap.marker.frame - tap.active.start;
        active.len() <= separation
            && active
                .iter()
                .all(|y| y.abs() >= self.threshold && y.signum() == tap.marker.amplitude.signum())
            && active[..=peak].windows(2).all(|s| s[0].abs() <= s[1].abs())
            && active[peak..].windows(2).all(|s| s[0].abs() >= s[1].abs())
    }
}

fn cluster(tap: &Tap, audio: &[f32], start: usize, ambiguous: bool) -> Cluster {
    Cluster::measure(
        tap.active.start,
        &audio[tap.active.start - start..tap.active.end - start],
        tap.marker.frame,
        tap.gain,
        ambiguous,
    )
}

fn fit(input: Side, events: &[Return], rate: u32) -> Result<Fit, Reason> {
    if events.len() < 3 {
        return Err(Reason::InsufficientRepeats);
    }
    let (spacing_frames, max_error_frames) = impulse::spacing(events, |e| e.delay_frames as i64)
        .map_err(|_| Reason::IrregularSpacing)?;
    let switches = |pair: &[Return]| pair[0].channel != pair[1].channel;
    let inverts =
        |pair: &[Return]| pair[0].peak.amplitude.signum() != pair[1].peak.amplitude.signum();
    let alternating = switches(events);
    for pair in events.windows(2) {
        if switches(pair) != alternating {
            return Err(Reason::InconsistentRoute);
        }
        if pair[1].energy >= pair[0].energy || inverts(pair) != inverts(events) {
            return Err(Reason::Unstable);
        }
    }
    Ok(Fit {
        alternating,
        first_crossed: events[0].channel != input,
        spacing_frames,
        spacing_ms: spacing_frames * 1000. / f64::from(rate),
        max_error_frames,
        low_db_per_repeat: loss(&events[1..], |e| e.low_change_db),
        high_db_per_repeat: loss(&events[1..], |e| e.high_change_db),
    })
}

// Check every adjacent pair before averaging. In a strictly alternating train
// the destination identifies the direction. Its fixed output EQ offset enters
// as +d one way and -d the other, even when one direction has an extra step.
fn loss(events: &[Return], change: impl Fn(&Return) -> Option<f64>) -> Option<f64> {
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    let mut directions = [(0., 0usize); 2];
    for event in events {
        let db = change(event)?;
        lo = lo.min(db);
        hi = hi.max(db);
        if hi >= 0. || hi - lo > 0.25 {
            return None;
        }
        let (sum, count) = &mut directions[event.channel as usize];
        *sum += db;
        *count += 1;
    }
    directions
        .into_iter()
        .filter(|&(_, count)| count > 0)
        .map(|(sum, count)| sum / count as f64)
        .reduce(|left, right| (left + right) / 2.)
}

pub(crate) fn db(value: Option<f64>) -> String {
    value.map_or_else(|| "—".into(), |x| format!("{x:+.4}"))
}

impl Capture {
    pub(crate) fn print(&self) {
        let input = self.input;
        println!(
            "  stimulus frame {} · removed {} frames · {} quiet frames",
            self.stimulus_frame, self.removed_frames, self.tap_separation_frames
        );
        for path in &self.outputs {
            println!(
                "  {input} → {}: {} · {} returns",
                path.channel, path.status, path.returns
            );
            if let Some(gain) = path.prompt_gain {
                println!("    prompt {gain:+.6} linear");
            }
        }
        if let Some(details) = &self.details {
            if let Some([lo, hi]) = details.supported_lag_frames {
                println!(
                    "  isolated lag {lo}–{hi} frames · {} overlapping returns",
                    details.overlap
                );
            }
            if let Some(ms) = details.suggested_measure_ms {
                println!(
                    "  capture ended inside a guard; try --measure-ms {}",
                    ms.ceil()
                );
            }
            for p in &details.previews {
                for o in &p.outputs {
                    println!(
                        "  preview {} · {input} → {}: {} · {} returns",
                        p.threshold, o.channel, o.status, o.returns
                    );
                }
            }
        }
        println!(
            "  low {}–{} Hz · high {}–{} Hz · gain vs input (change vs previous), dB",
            self.low_hz[0], self.low_hz[1], self.high_hz[0], self.high_hz[1]
        );
        if let Some(details) = &self.details {
            for g in &details.gates {
                let energy = g.energy.map_or_else(|| "—".into(), |x| format!("{x:.6e}"));
                println!(
                    "  {input} → {} gate [{}, {}) · energy {energy} · low {} / high {} dB{}",
                    g.channel,
                    g.lag_frames.start,
                    g.lag_frames.end,
                    db(g.low_db),
                    db(g.high_db),
                    g.unavailable
                        .map_or_else(String::new, |r| format!(" · {}", r.name()))
                );
                if let Some(s) = &g.support {
                    // Rounding can make a failing minimum look equal to the floor.
                    let minimum = |band: &BandMinimum| {
                        let note = if band.magnitude < s.floor {
                            " (below floor)"
                        } else {
                            ""
                        };
                        format!("{:.6e} at {} Hz{note}", band.magnitude, band.frequency_hz)
                    };
                    println!(
                        "    linear floor {:.6e} ({}) · low min {} · high min {}",
                        s.floor,
                        s.floor_source,
                        minimum(&s.low),
                        minimum(&s.high)
                    );
                }
            }
        }
        for event in &self.returns {
            print!(
                "    +{} frames → {} · peak {:+.4} dB",
                event.delay_frames, event.channel, event.peak_gain_db
            );
            if let Some(cluster) = &event.cluster {
                print!(
                    " · sample {:+.6} · gain {:+.6} linear · frames {}..{}",
                    event.peak.amplitude, cluster.strength, cluster.gate.start, cluster.gate.end
                );
            }
            if let Some(reason) = event.unavailable {
                println!(" · {reason}");
            } else {
                println!(
                    " · low {} ({}) · high {} ({})",
                    db(event.low_db),
                    db(event.low_change_db),
                    db(event.high_db),
                    db(event.high_change_db)
                );
            }
        }
        if let Some(fit) = &self.fit {
            let route = if fit.alternating {
                "consistent with ping-pong"
            } else {
                "single output"
            };
            println!(
                "  {route} · {:.3} frames ({:.6} ms) · estimated low {} / high {} dB/repeat",
                fit.spacing_frames,
                fit.spacing_ms,
                db(fit.low_db_per_repeat),
                db(fit.high_db_per_repeat)
            );
        } else if let Some(reason) = self.unavailable {
            println!("  no delay fit: {reason}");
        }
    }
}
