//! Plot reported pairs, not interpolated curves. Dots preserve isolated readings
//! and repeated stimuli; ticks flag missing deltas even when adjacent dots overlap.

use super::{Kind, Point, Reading, distortion::Channel};
use crate::artifacts::Artifacts;
use std::collections::BTreeMap;
use std::io::{self, Write};

pub(super) fn save(artifacts: &mut Artifacts, kind: Kind, points: &[Point]) {
    let name = match kind {
        Kind::Response => "compare-response",
        Kind::Noise => "compare-noise",
        Kind::Distortion => "compare-distortion",
    };
    artifacts.comparison_plot(name, |out| {
        let mut data = Data::default();
        if let Some(point) = points.first() {
            data.fixed = match kind {
                Kind::Response => point.level_dbfs_peak,
                Kind::Distortion => point.frequency_hz,
                Kind::Noise => None,
            };
        }
        for point in points {
            for bin in &point.response {
                data.gains
                    .entry(bin.channel)
                    .or_default()
                    .push((bin.frequency_hz, &bin.gain_db));
            }
            for output in &point.distortion {
                data.drives
                    .entry(output.channel)
                    .or_default()
                    .push((point.level_dbfs_peak.unwrap(), output));
            }
        }
        // Include failed attempts at the edges of the tone grid. Noise bins can include DC.
        let domain = match kind {
            Kind::Response => bounds(points.iter().filter_map(|p| p.frequency_hz)),
            Kind::Noise => bounds(data.gains.values().flatten().map(|&(hz, _)| hz)),
            Kind::Distortion => bounds(points.iter().filter_map(|p| p.level_dbfs_peak)),
        };
        write(out, kind, domain, data)
    });
}

struct Row<'a> {
    channel: &'static str,
    metric: String,
    unit: &'static str,
    trajectory: bool,
    samples: Vec<(f64, &'a Reading)>,
}

#[derive(Default)]
struct Data<'a> {
    // Fixed input level for stepped response, carrier frequency for distortion.
    fixed: Option<f64>,
    gains: BTreeMap<&'static str, Vec<(f64, &'a Reading)>>,
    drives: BTreeMap<&'static str, Vec<(f64, &'a Channel)>>,
}

fn rows(kind: Kind, data: Data<'_>) -> Vec<Row<'_>> {
    let mut rows = Vec::new();
    for (channel, samples) in data.gains {
        let metric = if matches!(kind, Kind::Noise) {
            "H1 gain"
        } else {
            "Fundamental gain"
        };
        rows.push(Row {
            channel,
            metric: metric.into(),
            unit: "dB",
            trajectory: false,
            samples,
        });
    }
    for (channel, outputs) in data.drives {
        let mut add = |metric, unit, samples| {
            rows.push(Row {
                channel,
                metric,
                unit,
                trajectory: false,
                samples,
            })
        };
        add(
            "Fundamental gain".into(),
            "dB",
            outputs
                .iter()
                .map(|&(x, c)| (x, &c.fundamental_gain_db))
                .collect(),
        );
        add(
            "THD".into(),
            "%",
            outputs.iter().map(|&(x, c)| (x, &c.thd_percent)).collect(),
        );
        add(
            "THD+N".into(),
            "%",
            outputs.iter().map(|&(x, c)| (x, &c.thdn_percent)).collect(),
        );
        let mut orders = BTreeMap::<_, Vec<_>>::new();
        for (x, output) in outputs {
            for h in &output.harmonics {
                orders.entry(h.order).or_default().push((x, h));
            }
        }
        for (order, harmonics) in orders {
            let name = format!("H{order} · {} Hz", tick(harmonics[0].1.frequency_hz));
            add(
                format!("{name} · absolute"),
                "dBFS peak",
                harmonics.iter().map(|&(x, h)| (x, &h.dbfs_peak)).collect(),
            );
            add(
                format!("{name} · relative to output fundamental"),
                "dBc",
                harmonics.iter().map(|&(x, h)| (x, &h.dbc)).collect(),
            );
        }
    }
    rows
}

const ROW_HEIGHT: usize = 240;

pub(super) fn time(
    artifacts: &mut Artifacts,
    traces: &[super::Trace],
    windows: Option<&super::Windows>,
) {
    if traces.is_empty() && windows.is_none() {
        return;
    }
    artifacts.comparison_plot("compare-time", |out| write_time(out, traces, windows));
}

fn write_time(
    out: &mut impl Write,
    traces: &[super::Trace],
    windows: Option<&super::Windows>,
) -> io::Result<()> {
    let count = traces.len() + windows.map_or(0, |w| if w.channels.len() == 2 { 4 } else { 1 });
    let height = 98 + count * ROW_HEIGHT;
    writeln!(
        out,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1160 {height}" font-family="system-ui, sans-serif" font-size="14" fill="#19334b">
<title>Comparison in input time</title><rect width="100%" height="100%" fill="white"/>
<text x="28" y="32" font-size="20" font-weight="bold">Comparison in input time</text>
<text x="28" y="59"><tspan fill="#006994">Reference</tspan> · <tspan fill="#b44312">Candidate</tspan> · <tspan fill="#674297">Candidate − reference</tspan> · dots: measured only · red ticks: unavailable pairs</text>"##
    )?;
    let mut top = 110;
    let mut draw = |row: Row<'_>, axis: &str, panels: [Panel; 2]| -> io::Result<()> {
        let domain = bounds(row.samples.iter().map(|p| p.0));
        for (x, view) in [94, 674].into_iter().zip(panels) {
            let (prefix, metric) = match view {
                Panel::Residual => ("Residual RMS", ""),
                Panel::Delta => ("Δ", row.metric.as_str()),
                _ => ("", row.metric.as_str()),
            };
            writeln!(
                out,
                r#"<g transform="translate({x} {top})" data-channel="{}"><text y="-16" font-weight="bold">{} · {prefix} {metric}</text><text x="220" y="194" text-anchor="middle">{axis}</text>"#,
                row.channel, row.channel
            )?;
            panel(out, &row, Axis::Linear(domain), view)?;
            writeln!(out, "</g>")?;
        }
        top += ROW_HEIGHT;
        Ok(())
    };
    for t in traces {
        draw(
            Row {
                channel: t.channel,
                metric: format!("{} input · {}", t.input, t.metric.label()),
                unit: "",
                trajectory: t.metric == super::TraceMetric::TrajectoryLagFrames,
                samples: t
                    .rows
                    .iter()
                    .map(|r| (r.frame as f64, &r.reading))
                    .collect(),
            },
            "Input frame",
            [Panel::Overlay, Panel::Delta],
        )?;
    }
    if let Some(w) = windows {
        for (i, channel) in w
            .channels
            .iter()
            .map(|c| c.channel)
            .chain(
                ["mid", "side"]
                    .into_iter()
                    .filter(|_| w.channels.len() == 2),
            )
            .enumerate()
        {
            let data: Vec<_> = w
                .rows
                .iter()
                .map(|r| {
                    let (a, b, d) = if let Some(c) = r.channels.get(i) {
                        (c.reference.rms, c.candidate.rms, c.residual.rms)
                    } else {
                        let s = r.stereo.as_ref().expect("stereo window");
                        let read = |m: &super::MidSide| {
                            if channel == "mid" {
                                m.mid.rms
                            } else {
                                m.side.rms
                            }
                        };
                        (read(&s.reference), read(&s.candidate), read(&s.residual))
                    };
                    // Plot the measured RMS of the difference, not a difference of RMS values.
                    (
                        r.frames.start as f64,
                        Reading {
                            reference: Some(a),
                            candidate: Some(b),
                            delta: Some(d),
                            reference_unavailable: None,
                            candidate_unavailable: None,
                        },
                    )
                })
                .collect();
            draw(
                Row {
                    channel,
                    metric: "Output RMS (linear)".into(),
                    unit: "",
                    trajectory: false,
                    samples: data.iter().map(|(x, r)| (*x, r)).collect(),
                },
                "Window start (input frame)",
                [Panel::Levels, Panel::Residual],
            )?;
        }
    }
    writeln!(out, "</svg>")
}

fn write(out: &mut impl Write, kind: Kind, domain: (f64, f64), data: Data<'_>) -> io::Result<()> {
    let (title, axis) = match kind {
        Kind::Response => (
            "Stepped-tone frequency response",
            "Frequency (Hz, logarithmic)",
        ),
        Kind::Noise => ("Noise frequency response", "Frequency (Hz, linear)"),
        Kind::Distortion => ("Distortion", "Input drive (dBFS peak)"),
    };
    let fixed = match (kind, data.fixed) {
        (Kind::Response, Some(db)) => format!(" · {db} dBFS peak input"),
        (Kind::Distortion, Some(hz)) => format!(" · {hz} Hz sine"),
        _ => String::new(),
    };
    let scale = if matches!(kind, Kind::Response) {
        Axis::LogHz(domain)
    } else {
        Axis::Linear(domain)
    };
    let rows = rows(kind, data);
    let height = 98 + ROW_HEIGHT * rows.len().max(1);
    writeln!(
        out,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1160 {height}" font-family="system-ui, sans-serif" font-size="14" fill="#19334b">
<title>{title} comparison{fixed}</title>
<rect width="100%" height="100%" fill="white"/>
<text x="28" y="32" font-size="20" font-weight="bold">{title} comparison{fixed}</text>
<text x="28" y="59"><tspan fill="#006994">Reference</tspan> · <tspan fill="#b44312">Candidate</tspan> · <tspan fill="#674297">Delta: candidate − reference</tspan> · dots: measured only · gaps: unavailable or failed · <tspan fill="#b42318">red ticks above plots: unavailable delta</tspan></text>"##
    )?;
    if rows.is_empty() {
        writeln!(out, r#"<text x="28" y="110">No available readings</text>"#)?;
    }
    for (i, row) in rows.iter().enumerate() {
        let top = 110 + i * ROW_HEIGHT;
        // Channel names come from the fixed mono/stereo layout.
        writeln!(
            out,
            r#"<g transform="translate(0 {top})" data-channel="{}">"#,
            row.channel
        )?;
        for (left, view) in [(94, Panel::Overlay), (674, Panel::Delta)] {
            let delta = matches!(view, Panel::Delta);
            let unit = match (delta, row.unit) {
                (false, unit) => unit,
                (true, "%") => "percentage points",
                (true, _) => "dB",
            };
            let prefix = if delta { "Δ " } else { "" };
            writeln!(
                out,
                r#"<g transform="translate({left} 0)">
<text y="-16" font-weight="bold">{} · {prefix}{} ({unit})</text>
<text x="220" y="194" text-anchor="middle">{axis}</text>"#,
                row.channel, row.metric
            )?;
            panel(out, row, scale, view)?;
            writeln!(out, "</g>")?;
        }
        writeln!(out, "</g>")?;
    }
    writeln!(out, "</svg>")
}

fn bounds(mut values: impl Iterator<Item = f64>) -> (f64, f64) {
    let first = values.next().unwrap_or(0.);
    values.fold((first, first), |(lo, hi), v| (lo.min(v), hi.max(v)))
}

fn fraction(value: f64, (lo, hi): (f64, f64)) -> f64 {
    if lo == hi {
        0.5
    } else {
        (value - lo) / (hi - lo)
    }
}

fn tick(v: f64) -> String {
    if v == 0. || (0.1..1e5).contains(&v.abs()) {
        format!("{v:.3}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .into()
    } else {
        format!("{v:.2e}")
    }
}

#[derive(Clone, Copy)]
enum Axis {
    Linear((f64, f64)),
    LogHz((f64, f64)),
}

#[derive(Clone, Copy)]
enum Panel {
    Overlay,
    Delta,
    Levels,
    Residual,
}

fn panel(out: &mut impl Write, row: &Row<'_>, axis: Axis, view: Panel) -> io::Result<()> {
    let delta = matches!(view, Panel::Delta | Panel::Residual);
    let log = matches!(axis, Axis::LogHz(_));
    let domain = match axis {
        Axis::Linear(bounds) => bounds,
        Axis::LogHz((start, end)) => (start.log10(), end.log10()),
    };
    let (start, end) = domain;
    for i in 0..=4 {
        if start == end && i != 2 {
            continue;
        }
        let t = f64::from(i) / 4.;
        let x = 440. * t;
        let value = start + (end - start) * t;
        let label = if row.trajectory {
            value.to_string()
        } else {
            tick(if log { 10_f64.powf(value) } else { value })
        };
        writeln!(
            out,
            r##"<path stroke="#e6edf2" d="M{x} 0V148"/><text x="{x}" y="169" text-anchor="middle">{label}</text>"##
        )?;
    }
    let mut values = row
        .samples
        .iter()
        .flat_map(|(_, r)| {
            if delta {
                [r.delta, None]
            } else {
                [r.reference, r.candidate]
            }
        })
        .flatten()
        .filter(|v| v.is_finite())
        .peekable();
    if values.peek().is_none() {
        return writeln!(
            out,
            r#"<text x="220" y="74" text-anchor="middle">Unavailable</text>"#
        );
    }
    let (mut lo, mut hi) = bounds(values);
    let limit = lo.abs().max(hi.abs());
    if matches!(view, Panel::Levels | Panel::Residual) {
        lo = 0.;
    } else if delta {
        (lo, hi) = (-limit, limit);
    } else if lo != hi {
        // Avoid magnifying rounding noise to a full panel of nearly identical ticks.
        let pad = (limit * 0.01).max(if row.unit == "%" { 0. } else { 0.01 });
        lo -= pad;
        hi += pad;
    }
    for i in 0..=2 {
        if lo == hi && i != 1 {
            continue;
        }
        let y = f64::from(i) * 74.;
        let label = tick(hi - (hi - lo) * f64::from(i) / 2.);
        writeln!(
            out,
            r##"<path stroke="#d3dee7" d="M0 {y}H440"/><text x="-12" y="{}" text-anchor="end">{label}</text>"##,
            y + 5.
        )?;
    }
    let position = |value: f64| 440. * fraction(if log { value.log10() } else { value }, domain);
    // Keep ticks clear of even the largest dots on densely sampled grids.
    let mut gaps = row
        .samples
        .iter()
        .filter(|(_, r)| !r.delta.is_some_and(f64::is_finite))
        .peekable();
    if gaps.peek().is_some() {
        write!(
            out,
            r##"<path class="unavailable" stroke="#b42318" stroke-width="3" d=""##
        )?;
        for &(value, _) in gaps {
            write!(out, "M{:.3} -11v6", position(value))?;
        }
        writeln!(out, "\"/>")?;
    }
    // A larger reference dot leaves a blue rim when both readings coincide.
    let mut dots = |class: &str, color: &str, width: usize, read: fn(&Reading) -> Option<f64>| {
        let mut samples = row
            .samples
            .iter()
            .filter_map(|&(x, r)| read(r).filter(|v| v.is_finite()).map(|level| (x, level)))
            .peekable();
        if samples.peek().is_none() {
            return Ok(());
        }
        if row.trajectory {
            let radius = width as f64 / 2.;
            for (frame, level) in samples {
                let x = position(frame);
                let y = 148. * (1. - fraction(level, (lo, hi)));
                writeln!(
                    out,
                    r#"<circle class="{class}" cx="{x:.3}" cy="{y:.3}" r="{radius}" fill="{color}"><title>Frame {frame}: {class} {level:+.2} frames</title></circle>"#
                )?;
            }
            return Ok(());
        }
        write!(
            out,
            r#"<path class="{class}" fill="none" stroke="{color}" stroke-width="{width}" stroke-linecap="round" d=""#
        )?;
        for (value, level) in samples {
            let x = position(value);
            let y = 148. * (1. - fraction(level, (lo, hi)));
            write!(out, "M{x:.3} {y:.3}h0")?;
        }
        writeln!(out, "\"/>")
    };
    if delta {
        dots("delta", "#674297", 5, |r| r.delta)
    } else {
        dots("reference", "#006994", 7, |r| r.reference)?;
        dots("candidate", "#b44312", 4, |r| r.candidate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compare::distortion::Harmonic;
    use roxmltree::Document;

    fn render(kind: Kind, domain: (f64, f64), data: Data<'_>) -> String {
        let mut bytes = Vec::new();
        write(&mut bytes, kind, domain, data).unwrap();
        String::from_utf8(bytes).unwrap()
    }

    fn paths<'a>(svg: &'a Document<'_>, class: &str) -> Vec<&'a str> {
        svg.descendants()
            .filter(|n| n.attribute("class") == Some(class))
            .map(|n| {
                assert_eq!(n.attribute("stroke-linecap"), Some("round"));
                let d = n.attribute("d").unwrap();
                assert!(!d.contains('L'), "no interpolation between readings");
                d
            })
            .collect()
    }

    #[test]
    fn no_pairs_still_yields_an_explicit_empty_plot_when_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let mut artifacts = Artifacts::new(dir.path().into());
        save(&mut artifacts, Kind::Response, &[]);
        let svg = std::fs::read_to_string(dir.path().join("case-1-compare-response.svg")).unwrap();
        let xml = Document::parse(&svg).unwrap();
        assert!(svg.contains("No available readings"));
        assert!(paths(&xml, "delta").is_empty());
    }

    #[test]
    fn stepped_gaps_keep_isolated_dots_and_signed_deltas_on_a_log_axis() {
        let up = Reading::new(Some(-1.), Some(1.), "", "");
        let down = Reading::new(Some(1.), Some(-1.), "", "");
        let one_side = Reading::new(Some(0.), None, "", "below floor");
        let mut data = Data::default();
        // No pair at 1 kHz. The 100 Hz reference still belongs on the overlay.
        data.gains
            .insert("left", vec![(10., &up), (100., &one_side), (10000., &down)]);
        let svg = render(Kind::Response, (10., 10000.), data);
        let xml = Document::parse(&svg).unwrap();
        assert!(svg.contains("left · Fundamental gain (dB)"));
        assert!(svg.contains("candidate − reference"));
        assert!(paths(&xml, "reference")[0].contains("M146.667 74.000h0"));
        assert_eq!(paths(&xml, "candidate")[0].matches('M').count(), 2);
        assert_eq!(paths(&xml, "delta"), ["M0.000 0.000h0M440.000 148.000h0"]);
    }

    #[test]
    fn noise_includes_dc_and_preserves_channel_and_bin_gaps() {
        let equal = Reading::new(Some(0.), Some(0.), "", "");
        let gap = Reading::new(None, None, "silent", "silent");
        let mut data = Data::default();
        data.gains
            .insert("left", vec![(0., &equal), (50., &gap), (100., &equal)]);
        data.gains
            .insert("right", vec![(0., &gap), (50., &equal), (100., &gap)]);
        let svg = render(Kind::Noise, (0., 100.), data);
        let xml = Document::parse(&svg).unwrap();
        assert!(svg.contains("right · H1 gain (dB)"));
        for class in ["reference", "candidate", "delta"] {
            assert_eq!(
                paths(&xml, class),
                ["M0.000 74.000h0M440.000 74.000h0", "M220.000 74.000h0"]
            );
        }
    }

    #[test]
    fn dense_noise_marks_edge_and_isolated_gaps_above_both_panels() {
        let equal = Reading::new(Some(0.), Some(0.), "", "");
        let excluded = Reading::new(None, None, "outside_source_band", "outside_source_band");
        let one_side = Reading::new(Some(0.), None, "", "low_coherence");
        let mut data = Data::default();
        // 2,001 bins in 440 SVG units: the 20 Hz dot extends past DC.
        let mut bins: Vec<_> = (0..=2000).map(|i| (f64::from(i) * 10., &equal)).collect();
        bins[0].1 = &excluded;
        bins[1].1 = &excluded;
        bins[1000].1 = &one_side;
        data.gains.insert("mono", bins);
        let svg = render(Kind::Noise, (0., 20000.), data);
        let xml = Document::parse(&svg).unwrap();
        let delta = paths(&xml, "delta")[0];
        assert!(delta.starts_with("M0.440 74.000h0"));
        assert_eq!(delta.matches('M').count(), 1998);
        assert!(paths(&xml, "reference")[0].contains("M220.000 74.000h0"));
        assert!(!paths(&xml, "candidate")[0].contains("M220.000 74.000h0"));
        let ticks: Vec<_> = xml
            .descendants()
            .filter(|n| n.attribute("class") == Some("unavailable"))
            .collect();
        assert_eq!(ticks.len(), 2);
        for path in ticks {
            assert_eq!(path.attribute("stroke-width"), Some("3"));
            assert_eq!(
                path.attribute("d"),
                Some("M0.000 -11v6M0.220 -11v6M220.000 -11v6")
            );
        }
        assert!(svg.contains("red ticks above plots: unavailable delta"));
    }

    #[test]
    fn distortion_keeps_absolute_harmonics_when_the_carrier_is_missing() {
        let missing = Reading::new(Some(1.), None, "", "unresolved");
        let channel = Channel {
            channel: "mono",
            fundamental_gain_db: missing,
            thd_percent: missing,
            thdn_percent: missing,
            harmonics: vec![Harmonic {
                order: 2,
                frequency_hz: 2000.,
                dbfs_peak: Reading::new(Some(-40.), Some(-39.), "", ""),
                dbc: missing,
            }],
        };
        let mut data = Data {
            fixed: Some(1000.),
            ..Data::default()
        };
        data.drives.insert("mono", vec![(-18., &channel)]);
        let svg = render(Kind::Distortion, (-18., -18.), data);
        let xml = Document::parse(&svg).unwrap();
        assert!(svg.contains("1000 Hz sine"));
        assert!(svg.contains("Input drive (dBFS peak)"));
        assert_eq!(paths(&xml, "candidate").len(), 1);
        for metric in ["THD", "THD+N"] {
            assert!(svg.contains(&format!("{metric} (%)")));
            assert!(svg.contains(&format!("Δ {metric} (percentage points)")));
        }
        assert!(svg.contains("H2 · 2000 Hz · absolute (dBFS peak)"));
        assert!(svg.contains("H2 · 2000 Hz · relative to output fundamental (dBc)"));
        assert_eq!(svg.matches("Unavailable").count(), 4);
        assert_eq!(paths(&xml, "delta"), ["M220.000 0.000h0"]);
    }
}
