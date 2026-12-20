//! Resolve isolated peaks, not local maxima of a ringing response. Only fit
//! the observed returns; neither a dry sample nor extrapolated taps are data.

use super::Marker;
use serde::Serialize;
use std::fmt;

#[derive(Serialize)]
pub struct Echoes {
    /// Ordered cluster peaks. A successful fit uses every return in this list.
    pub events: Vec<Tap>,
    /// The last cluster is open or another interval would exceed the window.
    /// Independent of the tail's threshold hold and of fit quality.
    pub capture_limited: bool,
    pub fit: Option<RepeatFit>,
    pub unavailable: Option<Reason>,
}

#[derive(Serialize)]
pub struct Tap {
    #[serde(flatten)]
    pub marker: Marker,
    /// Classified by the first crossing, which can precede an ambiguous peak.
    pub kind: Kind,
    pub gain: f64,
    pub ambiguous: bool,
    /// First through last threshold crossing, in input time. A filtered echo
    /// can move its peak without moving the start of this interval.
    #[serde(skip)]
    pub(crate) active: std::ops::Range<usize>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Early,
    Prompt,
    Return,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    EarlyActivity,
    AmbiguousCluster,
    InsufficientRepeats,
    CaptureLimit,
    IrregularSpacing,
    InconsistentGain,
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::EarlyActivity => "activity before stimulus",
            Self::AmbiguousCluster => "ambiguous cluster",
            Self::InsufficientRepeats => "insufficient repeats",
            Self::CaptureLimit => "capture ended before final cluster resolved",
            Self::IrregularSpacing => "irregular spacing",
            Self::InconsistentGain => "inconsistent polarity or decay",
        })
    }
}

#[derive(Serialize)]
pub struct RepeatFit {
    pub observations: usize,
    pub spacing_frames: f64,
    pub spacing_ms: f64,
    pub repeat_gain: f64,
    pub decay_db_per_repeat: f64,
    pub max_error_frames: f64,
    pub max_error_db: f64,
    /// Fitted intercept, relative to the stimulus, for plotting in dB.
    pub first_gain_db: f64,
}

impl Tap {
    pub(super) fn new(marker: Marker, input: f32) -> Self {
        let kind = match marker.delay_frames {
            ..0 => Kind::Early,
            0 => Kind::Prompt,
            _ => Kind::Return,
        };
        Self {
            marker,
            kind,
            gain: f64::from(marker.amplitude) / f64::from(input),
            ambiguous: false,
            active: marker.frame..marker.frame + 1,
        }
    }

    pub(super) fn merge(&mut self, marker: Marker, input: f32) {
        // The first crossing identifies the cluster; report its strongest
        // sample (earliest on ties), even when it isn't the first crossing.
        self.ambiguous = true;
        self.active.end = marker.frame + 1;
        if marker.amplitude.abs() > self.marker.amplitude.abs() {
            self.marker = marker;
            self.gain = f64::from(marker.amplitude) / f64::from(input);
        }
    }

    pub(crate) fn gain_db(&self) -> f64 {
        20.0 * self.gain.abs().log10()
    }
}

impl Echoes {
    pub(crate) fn fitted_returns(&self) -> &[Tap] {
        match &self.fit {
            Some(fit) => &self.events[self.events.len() - fit.observations..],
            None => &[],
        }
    }

    pub(super) fn analyze(events: Vec<Tap>, quiet: usize, separation: usize, rate: u32) -> Self {
        let returns = &events[events.partition_point(|t| t.kind != Kind::Return)..];
        let interval = match returns {
            [.., a, b] => b.marker.frame - a.marker.frame,
            [a] => a.marker.delay_frames as usize,
            [] => 0,
        };
        let open = quiet < separation;
        // When there aren't enough returns, keep reporting prompt ringing.
        // Otherwise only ambiguity in the fitted events can veto the train.
        let candidates = if returns.len() < 3 {
            &events[..]
        } else {
            returns
        };
        let result = if events[0].kind == Kind::Early {
            Err(Reason::EarlyActivity)
        } else if candidates.iter().any(|t| t.ambiguous) {
            Err(Reason::AmbiguousCluster)
        } else if returns.len() < 3 {
            Err(Reason::InsufficientRepeats)
        } else if open {
            Err(Reason::CaptureLimit)
        } else {
            fit(returns, rate)
        };
        let (fit, unavailable) = match result {
            Ok(fit) => (Some(fit), None),
            Err(reason) => (None, Some(reason)),
        };
        Self {
            events,
            capture_limited: open || quiet < interval,
            fit,
            unavailable,
        }
    }

    pub(super) fn print(&self) {
        for tap in &self.events {
            let kind = match tap.kind {
                Kind::Early => "early",
                Kind::Prompt => "prompt",
                Kind::Return => "return",
            };
            let note = if tap.ambiguous {
                " (ambiguous cluster)"
            } else {
                ""
            };
            println!("    {kind} {} · gain {:+.6e}{note}", tap.marker, tap.gain);
        }
        if let Some(fit) = &self.fit {
            println!(
                "    consistent with feedback: {} returns · {:.3} frames ({:.6} ms) · gain {:+.6} · {:+.4} dB/repeat · max error {:.3} frames, {:.4} dB",
                fit.observations,
                fit.spacing_frames,
                fit.spacing_ms,
                fit.repeat_gain,
                fit.decay_db_per_repeat,
                fit.max_error_frames,
                fit.max_error_db
            );
        } else if let Some(reason) = self.unavailable {
            println!("    no repeat fit: {reason}");
        }
        if self.capture_limited {
            println!("    capture limited · extend the window to check for later returns");
        }
    }
}

// Regress integer lags on the doubled, centered index x = 2i - (n-1).
// sum(x²) = n(n²-1)/3. Keep the common denominator until after the inclusive
// half-frame check: even an exactly representable residual can round up if
// computed from a rounded slope. The render budget bounds n and lag by 2,880,000.
pub(crate) fn spacing<T>(taps: &[T], lag: impl Fn(&T) -> i64) -> Result<(f64, f64), Reason> {
    let n = taps.len() as i128;
    let x = |i: usize| 2 * i as i128 - (n - 1);
    let lag = |t: &T| i128::from(lag(t));
    let sum: i128 = taps.iter().map(lag).sum();
    let xy: i128 = taps.iter().enumerate().map(|(i, t)| x(i) * lag(t)).sum();
    let denominator = n * (n * n - 1);
    let mut max_error = 0;
    for (i, tap) in taps.iter().enumerate() {
        let predicted = sum * (n * n - 1) + 3 * x(i) * xy;
        max_error = max_error.max((lag(tap) * denominator - predicted).abs());
    }
    if 2 * max_error > denominator {
        return Err(Reason::IrregularSpacing);
    }
    Ok((
        (6 * xy) as f64 / denominator as f64,
        max_error as f64 / denominator as f64,
    ))
}

// Equal weight per return, so a loud first echo cannot mask divergent late taps.
fn decay(taps: &[Tap]) -> (f64, f64, f64) {
    let n = taps.len() as f64;
    let center = (n - 1.0) / 2.0;
    let mean = taps.iter().map(Tap::gain_db).sum::<f64>() / n;
    let mut xx = 0.0;
    let mut xy = 0.0;
    for (i, tap) in taps.iter().enumerate() {
        let x = i as f64 - center;
        xx += x * x;
        xy += x * (tap.gain_db() - mean);
    }
    let slope = xy / xx;
    let intercept = mean - slope * center;
    let error = taps
        .iter()
        .enumerate()
        .map(|(i, tap)| (tap.gain_db() - (intercept + slope * i as f64)).abs())
        .fold(0.0, f64::max);
    (intercept, slope, error)
}

fn fit(taps: &[Tap], rate: u32) -> Result<RepeatFit, Reason> {
    let (spacing_frames, max_error_frames) = spacing(taps, |t| t.marker.delay_frames)?;
    let polarity = |a: &Tap, b: &Tap| a.gain.signum() * b.gain.signum();
    let sign = polarity(&taps[0], &taps[1]);
    let (first_gain_db, decay_db_per_repeat, max_error_db) = decay(taps);
    if max_error_db > 0.25
        || taps.windows(2).any(|pair| {
            polarity(&pair[0], &pair[1]) != sign || pair[1].gain.abs() >= pair[0].gain.abs()
        })
    {
        return Err(Reason::InconsistentGain);
    }
    Ok(RepeatFit {
        observations: taps.len(),
        spacing_frames,
        spacing_ms: spacing_frames * 1000.0 / f64::from(rate),
        repeat_gain: sign * 10.0_f64.powf(decay_db_per_repeat / 20.0),
        decay_db_per_repeat,
        max_error_frames,
        max_error_db,
        first_gain_db,
    })
}
