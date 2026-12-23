//! Each mark belongs to a measured return, positioned at its onset in input time.
//! The repeat fit is a separate reading, never a source of points.

use super::plot::{Scale, label};
use crate::delay::{Capture, Return};
use crate::probe::{Probe, Report};
use std::io::{self, Write};

const LEFT: usize = 92;
const WIDTH: usize = 752;
const MAX_MARKS: usize = WIDTH / 12; // One open ring per return.

// Widest to narrowest in the dense view, so coincident dots remain visible.
fn levels(r: &Return) -> [Option<f64>; 3] {
    [Some(r.peak_gain_db), r.high_db, r.low_db].map(|v| v.filter(|db| db.is_finite()))
}

pub(super) fn write(
    out: &mut impl Write,
    case: usize,
    report: &Report,
    capture: &Capture,
) -> io::Result<()> {
    let Probe::Delay { input, pulse } = report.plan.probe else {
        unreachable!("delay plot requires a delay probe")
    };
    let name = &report.plugin.name;
    let plugin = match name.char_indices().nth(50) {
        Some((i, _)) => format!("{}…", label(&name[..i])),
        None => label(name),
    };
    let rate = report.plan.settings.sample_rate_hz;
    let window = &report.plan.measurement;
    let x = |frame: usize| {
        LEFT as f64 + WIDTH as f64 * (frame - window.start) as f64 / window.len().max(1) as f64
    };
    let stimulus = capture.stimulus_frame;
    let [low_start, low_end] = capture.low_hz;
    let [high_start, high_end] = capture.high_hz;
    let note = if capture.outputs.iter().any(|p| p.returns > MAX_MARKS) {
        "Dense paths: extrema per pixel · see JSON"
    } else if capture.returns.is_empty() {
        ""
    } else {
        "Hover for return timing and levels"
    };
    writeln!(
        out,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 900 728" font-family="system-ui, sans-serif" font-size="14" fill="#19334b" data-input="{input}">
<title>Stereo delay · {input} input · case {case} · {}</title>
<rect width="100%" height="100%" fill="white"/>
<text x="28" y="30" font-size="20" font-weight="bold">Stereo delay · {input} input · case {case}</text>
<text x="28" y="52">{plugin}</text>
<text x="28" y="76">Stimulus at input frame {stimulus} · amplitude {:+?} · threshold ±{:?} (linear)</text>
<text x="28" y="98">{rate} Hz sample rate · latency removed: {} frames · tap separation: {} frames</text>
<path stroke="#006994" stroke-width="2" d="M28 120h16m-8 0v10"/><text x="52" y="126">Peak</text>
<circle cx="124" cy="121" r="3" fill="#007258"/><text x="136" y="126">Low: {low_start:.1}–{low_end:.1} Hz</text>
<circle cx="332" cy="121" r="6" fill="none" stroke="#674297" stroke-width="2"/><text x="346" y="126">High: {high_start:.1}–{high_end:.1} Hz</text>
<text x="872" y="126" text-anchor="end">{note}</text>"##,
        label(name),
        pulse.amplitude as f32,
        pulse.threshold,
        capture.removed_frames,
        capture.tap_separation_frames
    )?;

    let mut scale = Scale { low: -1., high: 1. };
    for db in capture.returns.iter().flat_map(levels).flatten() {
        scale.low = scale.low.min(db.floor() - 1.);
        scale.high = scale.high.max(db.ceil() + 1.);
    }
    for (i, path) in capture.outputs.iter().enumerate() {
        let top = 176 + 242 * i;
        let channel = path.channel;
        writeln!(
            out,
            r#"<g transform="translate(0 {top})" data-channel="{channel}" data-status="{}">
<text x="28" y="-18" font-weight="bold">{input} input → {channel} output · gain (dB vs stimulus)</text>
<text x="844" y="-18" text-anchor="end">{} · returns: {}</text>"#,
            path.status,
            path.status.to_string().replace('_', " "),
            path.returns
        )?;
        if let Some(gain) = path.prompt_gain {
            writeln!(
                out,
                r#"<text x="568" y="-18" text-anchor="end" data-prompt-gain="{gain}">Prompt {gain:+.4}</text>"#
            )?;
        }
        if path.returns > 0 {
            scale.ticks(out)?;
        }
        let ticks = window.len().min(4);
        for tick in 0..=ticks {
            let frame = window.start + window.len() * tick / ticks.max(1);
            let pos = x(frame);
            writeln!(
                out,
                r##"<path stroke="#e6edf2" d="M{pos:.4} 0V172"/><text x="{pos:.4}" y="195" text-anchor="middle">{frame}</text>"##
            )?;
        }
        writeln!(
            out,
            r##"<path class="stimulus" stroke="#876000" stroke-dasharray="5 4" d="M{:.4} 0V172"/>"##,
            x(stimulus)
        )?;
        let returns = capture.returns.iter().filter(|r| r.channel == path.channel);
        if path.returns == 0 {
            writeln!(
                out,
                r#"<text x="468" y="90" text-anchor="middle" stroke="white" stroke-width="4" paint-order="stroke">No measured returns</text>"#
            )?;
        } else if path.returns > MAX_MARKS {
            dense(out, returns.map(|r| (x(r.onset_frame), levels(r))), &scale)?;
        } else {
            for r in returns {
                mark(out, r, x(r.onset_frame), &scale, rate)?;
            }
        }
        writeln!(out, "</g>")?;
    }
    writeln!(
        out,
        r##"<text x="468" y="640" text-anchor="middle">Return onset (input frame) · dashed: stimulus · gaps: unavailable bands</text>
<path stroke="#d3dee7" d="M28 656H872"/>"##
    )?;
    inference(out, capture)?;
    writeln!(out, "</svg>")
}

fn reading(db: Option<f64>) -> String {
    db.map_or_else(|| "unavailable".into(), |v| format!("{v:+.2}"))
}

// A cap, dot and open ring keep coincident readings visible.
fn mark(out: &mut impl Write, r: &Return, x: f64, scale: &Scale, rate: u32) -> io::Result<()> {
    let [peak, high, low] = levels(r);
    let onset = r.onset_frame;
    let delay = r.delay_frames;
    write!(
        out,
        r#"<g class="return" data-onset-frame="{onset}" data-delay-frames="{delay}"><title>Onset frame {onset} · delay {delay} frames ({:.3} ms) · peak frame {} · dB vs stimulus: peak {}, low {}, high {}"#,
        delay as f64 * 1000. / f64::from(rate),
        r.peak.frame,
        reading(peak),
        reading(low),
        reading(high)
    )?;
    if let Some(c) = &r.cluster {
        write!(
            out,
            " · signed peak {:+.5} · gain {:+.5} linear · gate {}..{} · centroid frame {:.2} · ambiguous: {}",
            r.peak.amplitude, c.strength, c.gate.start, c.gate.end, c.centroid_frame, c.ambiguous
        )?;
    }
    if let Some(reason) = r.unavailable {
        write!(out, " · {reason}")?;
    }
    writeln!(out, "</title>")?;
    if let Some(db) = peak {
        writeln!(
            out,
            r##"<path class="peak" stroke="#006994" stroke-width="2" d="M{x:.4} 172V{:.3}m-8 0h16"/>"##,
            scale.y(db)
        )?;
    }
    if let Some(db) = low {
        writeln!(
            out,
            r##"<circle class="low" cx="{x:.4}" cy="{:.3}" r="3" fill="#007258"/>"##,
            scale.y(db)
        )?;
    }
    if let Some(db) = high {
        writeln!(
            out,
            r##"<circle class="high" cx="{x:.4}" cy="{:.3}" r="6" fill="none" stroke="#674297" stroke-width="2"/>"##,
            scale.y(db)
        )?;
    }
    writeln!(out, "</g>")
}

// Bound SVG size by plot width. Keep each series' measured extrema as
// separate dots, without interpolating across missing gates or empty pixels.
fn dense(
    out: &mut impl Write,
    points: impl Iterator<Item = (f64, [Option<f64>; 3])>,
    scale: &Scale,
) -> io::Result<()> {
    let mut columns = vec![[(f64::INFINITY, f64::NEG_INFINITY); 3]; WIDTH];
    for (x, values) in points {
        let column = &mut columns[x as usize - LEFT];
        for ((min, max), value) in column.iter_mut().zip(values) {
            if let Some(db) = value {
                *min = min.min(db);
                *max = max.max(db);
            }
        }
    }
    let series = [
        ("peak", "#006994", 5.),
        ("high", "#674297", 3.),
        ("low", "#007258", 1.5),
    ];
    for (i, (class, color, width)) in series.into_iter().enumerate() {
        if columns.iter().all(|c| c[i].0 > c[i].1) {
            continue;
        }
        write!(
            out,
            r#"<path class="{class}" stroke="{color}" stroke-width="{width}" stroke-linecap="round" d=""#
        )?;
        for (pixel, column) in columns.iter().enumerate() {
            let (min, max) = column[i];
            let pos = LEFT + pixel;
            if min <= max {
                write!(out, "M{pos}.5 {:.2}h0", scale.y(min))?;
            }
            if min < max {
                write!(out, "M{pos}.5 {:.2}h0", scale.y(max))?;
            }
        }
        writeln!(out, "\"/>")?;
    }
    Ok(())
}

fn inference(out: &mut impl Write, capture: &Capture) -> io::Result<()> {
    let Some(fit) = &capture.fit else {
        let reason = capture
            .unavailable
            .map_or(String::new(), |r| format!(": {r}"));
        return writeln!(
            out,
            r#"<text x="28" y="684">Repeat fit unavailable{reason}</text>"#
        );
    };
    writeln!(
        out,
        r##"<g class="fit" fill="#674297">
<text x="28" y="682" font-weight="bold">Repeat fit · spacing {:.3} frames ({:.3} ms) · max error {:.3} frames</text>
<text x="28" y="706">Alternating: {} · first return crossed: {} · slopes (dB/repeat): low {}, high {}</text></g>"##,
        fit.spacing_frames,
        fit.spacing_ms,
        fit.max_error_frames,
        fit.alternating,
        fit.first_crossed,
        reading(fit.low_db_per_repeat),
        reading(fit.high_db_per_repeat)
    )
}
