//! SVG is a view of completed observations. Neither the renderer nor the
//! assertion evaluator is involved in drawing a curve.

use crate::curve::{Curve, Fundamental};
use crate::probe::{Probe, Report};
use crate::suite::{Check, Expected};
use std::io::{self, Write};

pub(crate) enum Point<'a> {
    Measured {
        tone: &'a Report,
        fundamental: Option<&'a [Fundamental]>,
        checks: &'a [Check],
    },
    // The last attempted point can be in the middle of the sorted trace.
    Gap(Probe),
}

impl Point<'_> {
    pub(super) fn stimulus(&self) -> (f64, f64) {
        let probe = match self {
            Self::Measured { tone, .. } => tone.plan.probe,
            Self::Gap(probe) => *probe,
        };
        let Probe::Tone {
            frequency_hz,
            level_dbfs_peak,
        } = probe
        else {
            unreachable!("curve points are tones")
        };
        (frequency_hz, level_dbfs_peak)
    }

    fn gain(&self, curve: Curve, channel: usize) -> Option<f64> {
        let Self::Measured {
            tone, fundamental, ..
        } = *self
        else {
            return None;
        };
        if tone.rejection.is_some() {
            return None;
        }
        match curve {
            Curve::Response => fundamental?[channel].fundamental_gain_db,
            Curve::Transfer => tone.analysis.as_ref()?.channels[channel].gain_db,
            Curve::Distortion => unreachable!("distortion plots levels, not gain"),
        }
    }

    pub(super) fn checks(&self) -> &[Check] {
        match self {
            Self::Measured { checks, .. } => checks,
            Self::Gap(_) => &[],
        }
    }

    fn marker(&self, channel: &str) -> Option<(Expected, bool)> {
        self.checks().iter().find_map(|c| c.marker(channel))
    }
}

// Only insert plugin text into text nodes. XML 1.0 also forbids most C0 controls.
pub(super) fn label(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{fffe}' | '\u{ffff}'))
        .take(80)
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

const HEIGHT: f64 = 172.0;

pub(super) struct Scale {
    pub(super) low: f64,
    pub(super) high: f64,
}

impl Scale {
    // Share a scale between channels and include all visible reference bars.
    fn new(curve: Curve, points: &[Point<'_>], channels: &[&str]) -> Self {
        let mut scale = Scale { low: -1., high: 1. };
        for point in points {
            for (ch, name) in channels.iter().enumerate() {
                if let Some(gain) = point.gain(curve, ch) {
                    let (lo, hi) = point
                        .marker(name)
                        .map_or((None, None), |(expected, _)| expected.bounds());
                    for value in [Some(gain), lo, hi].into_iter().flatten() {
                        scale.low = scale.low.min(value);
                        scale.high = scale.high.max(value);
                    }
                }
            }
        }
        scale
    }

    pub(super) fn y(&self, value: f64) -> f64 {
        // Halve first: even two finite bounds can span more than f64::MAX.
        HEIGHT * ((self.high / 2. - value / 2.) / (self.high / 2. - self.low / 2.))
    }

    pub(super) fn ticks(&self, out: &mut impl Write) -> io::Result<()> {
        for tick in 0..=4 {
            let fraction = f64::from(tick) / 4.;
            let value = self.high * (1. - fraction) + self.low * fraction;
            let y = fraction * HEIGHT;
            writeln!(
                out,
                r##"<path stroke="#d3dee7" d="M92 {y}H844"/><text x="80" y="{}" text-anchor="end">{value:.2}</text>"##,
                y + 5.
            )?;
        }
        Ok(())
    }
}

pub(super) fn x_tick(out: &mut impl Write, x: f64, value: f64) -> io::Result<()> {
    writeln!(
        out,
        r##"<path stroke="#e6edf2" d="M{x} 0V172"/><text x="{x}" y="195" text-anchor="middle">{value:.2}</text>"##
    )
}

pub(super) fn header(
    out: &mut impl Write,
    case: usize,
    first: &Report,
    title: &str,
    fixed: &str,
    height: usize,
) -> io::Result<()> {
    let settings = first.plan.settings;
    let name = label(&first.plugin.name);
    let controls = first
        .parameters
        .iter()
        .filter(|p| p.setting.is_some())
        .map(|p| match (&p.display, p.effective_normalized) {
            (Some(display), _) => format!("{}: {display}", p.title),
            (_, Some(value)) => format!("{}: {value} normalized", p.title),
            _ => format!("{}: unknown", p.title),
        })
        .collect::<Vec<_>>()
        .join(" · ");
    let controls = if controls.chars().count() > 80 {
        "Configured controls omitted — see settings.json for all values".to_owned()
    } else {
        label(&controls)
    };
    writeln!(
        out,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 900 {height}" font-family="system-ui, sans-serif" font-size="14" fill="#19334b">
<title>{title} · case {case} · {name}</title>
<rect width="100%" height="100%" fill="white"/>
<text x="28" y="32" font-size="20" font-weight="bold">{title} · case {case} · {name}</text>
<text x="28" y="58">Sine at {fixed} · {} Hz sample rate · {} frames/block · {} ms settle · {} ms requested window</text>
<text x="28" y="81">{controls}</text>"##,
        settings.sample_rate_hz, settings.block_frames, settings.settle_ms, settings.measure_ms
    )
}

pub(super) fn write(
    out: &mut impl Write,
    case: usize,
    curve: Curve,
    first: &Report,
    points: &[Point<'_>],
) -> io::Result<()> {
    let channels = first.plan.settings.layout.channels();
    let (hz, peak) = points[0].stimulus();
    let (title, fixed, x_label, y_label) = match curve {
        Curve::Response => (
            "Response",
            format!("{peak} dBFS peak"),
            "Frequency (Hz, logarithmic)",
            "Fundamental gain (dB)",
        ),
        Curve::Transfer => (
            "Transfer",
            format!("{hz} Hz"),
            "Sine input peak (dBFS)",
            "RMS gain (dB) = output RMS − input RMS (dBFS)",
        ),
        Curve::Distortion => return super::distortion::write(out, case, first, points),
    };
    let height = 158 + 242 * channels.len();
    header(out, case, first, title, &fixed, height)?;
    let grid = grid(curve, points);
    let scale = Scale::new(curve, points, channels);
    for (ch, channel) in channels.iter().enumerate() {
        let top = 126 + ch * 242;
        writeln!(
            out,
            r#"<g transform="translate(0 {top})" data-channel="{channel}">
<text x="28" y="-16" font-weight="bold">{channel} · {y_label}</text>"#
        )?;
        scale.ticks(out)?;
        let mut last_tick = -100.;
        for &GridPoint { stimulus, x, .. } in &grid {
            if x - last_tick >= 100. && (x <= 744. || x == 844.) {
                x_tick(out, x, stimulus)?;
                last_tick = x;
            }
        }
        let mut previous = None;
        let mut samples = Vec::new();
        for &GridPoint { index, stimulus, x } in &grid {
            let point = &points[index];
            let Some(gain) = point.gain(curve, ch) else {
                previous = None;
                continue;
            };
            let y = scale.y(gain);
            if let Some((px, py)) = previous {
                writeln!(
                    out,
                    r##"<path class="segment" stroke="#006994" stroke-width="2.5" d="M{px} {py}L{x} {y}"/>"##
                )?;
            }
            previous = Some((x, y));
            samples.push(Sample {
                index: index + 1,
                stimulus,
                gain,
                x,
                y,
                marker: point.marker(channel),
            });
        }
        // Paint the markers last so that a line cannot obscure a failed check.
        if samples.is_empty() {
            writeln!(
                out,
                r#"<text x="468" y="80" text-anchor="middle">No available gain</text>"#
            )?;
        }
        for sample in samples {
            sample.draw(out, channel, &scale)?;
        }
        writeln!(out, "</g>")?;
    }
    writeln!(
        out,
        r#"<text x="468" y="{}" text-anchor="middle">{x_label}</text>"#,
        height - 46
    )?;
    let legend = if points.iter().any(|p| !p.checks().is_empty()) {
        r##" · <tspan fill="#876000">bar: allowed</tspan> · <tspan fill="#007258">green: pass</tspan> · <tspan fill="#b42318">red #: failed point in report.json</tspan>"##
    } else {
        " · hover for point number in report.json"
    };
    writeln!(
        out,
        r#"<text x="28" y="{}">Blue: measured · gaps: unavailable{legend}</text></svg>"#,
        height - 16
    )
}

struct GridPoint {
    index: usize,
    stimulus: f64,
    x: f64,
}

fn grid(curve: Curve, points: &[Point<'_>]) -> Vec<GridPoint> {
    // Sort only the drawing, retaining the report index on every point.
    let mut grid: Vec<_> = points
        .iter()
        .enumerate()
        .map(|(index, p)| {
            let (hz, peak) = p.stimulus();
            let (stimulus, x) = match curve {
                Curve::Response => (hz, hz.log10()),
                Curve::Transfer | Curve::Distortion => (peak, peak),
            };
            GridPoint { index, stimulus, x }
        })
        .collect();
    grid.sort_by(|a, b| a.stimulus.total_cmp(&b.stimulus));
    let start = grid[0].x;
    let end = grid.last().unwrap().x;
    for point in &mut grid {
        point.x = if start == end {
            468.0
        } else {
            92.0 + 752.0 * ((point.x - start) / (end - start))
        };
    }
    grid
}

pub(super) fn expected_attributes(out: &mut impl Write, expected: Expected) -> io::Result<()> {
    match expected {
        Expected::Target { target, tolerance } => write!(
            out,
            r#" data-target="{target}" data-tolerance="{tolerance}""#
        )?,
        Expected::Bounds { min, max } => {
            if let Some(v) = min {
                write!(out, r#" data-min="{v}""#)?;
            }
            if let Some(v) = max {
                write!(out, r#" data-max="{v}""#)?;
            }
        }
    }
    Ok(())
}

struct Sample {
    index: usize,
    stimulus: f64,
    gain: f64,
    x: f64,
    y: f64,
    marker: Option<(Expected, bool)>,
}

impl Sample {
    fn draw(self, out: &mut impl Write, channel: &str, scale: &Scale) -> io::Result<()> {
        let Self {
            index,
            stimulus,
            gain,
            x,
            y,
            marker,
        } = self;
        write!(
            out,
            r#"<g data-point-index="{index}" data-x="{stimulus}" data-gain-db="{gain}""#
        )?;

        if let Some((expected, pass)) = marker {
            write!(
                out,
                r#" data-status="{}""#,
                if pass { "pass" } else { "fail" }
            )?;
            expected_attributes(out, expected)?;
        }
        write!(out, "><title>#{index} · {channel} · {stimulus} · {gain} dB")?;
        if let Some((expected, _)) = marker {
            write!(out, " · expected {expected} dB")?;
        }
        writeln!(out, "</title>")?;
        // Give isolated observations a visible trace and all samples a hover target.
        writeln!(
            out,
            r##"<path stroke="#006994" stroke-linecap="round" stroke-width="2.5" d="M{x} {y}h0"/><rect x="{}" y="{}" width="14" height="14" fill="transparent"/>"##,
            x - 7.,
            y - 7.
        )?;

        if let Some((expected, pass)) = marker {
            let (lo, hi) = expected.bounds();
            let bottom = lo.map_or(HEIGHT, |v| scale.y(v));
            let top = hi.map_or(0., |v| scale.y(v));
            writeln!(
                out,
                r##"<path stroke="#876000" stroke-width="3" d="M{x} {top}V{bottom}"/>"##
            )?;
            for limit in [lo, hi].into_iter().flatten() {
                writeln!(
                    out,
                    r##"<path stroke="#876000" stroke-width="2" d="M{} {}h18"/>"##,
                    x - 9.,
                    scale.y(limit)
                )?;
            }
            let color = if pass { "#007258" } else { "#b42318" };
            writeln!(out, r#"<circle cx="{x}" cy="{y}" r="5" fill="{color}"/>"#)?;
            if !pass {
                writeln!(
                    out,
                    r#"<text x="{}" y="{}" fill="{color}" font-weight="bold" stroke="white" stroke-width="3" paint-order="stroke">#{index}</text>"#,
                    x + 8.,
                    y - 5.
                )?;
            }
        }

        writeln!(out, "</g>")
    }
}
