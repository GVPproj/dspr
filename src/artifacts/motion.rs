//! Both maps and the measured tracks share pulse time. The supplied output
//! already starts at the first window, after removing declared latency.

use super::plot::{Scale, label, x_tick};
use super::spectrum::PANEL_HEIGHT;
use crate::motion::{Capture, Kind, Motion};
use crate::probe::Plan;
use std::fmt::Write as _;
use std::io::{self, Write};

const COLORS: [&str; 9] = [
    "#e6eff5", "#cce4f0", "#a8d4e8", "#7fbed9", "#4da2c6", "#21789f", "#00618b", "#0a476b",
    "#132f4b",
];
const RATIO: [f64; 9] = [0., 0.02, 0.05, 0.1, 0.2, 0.35, 0.5, 1., 2.];
const GAIN: [f64; 9] = [-24., -12., -6., -3., 0., 3., 6., 12., 24.];
const PATH: (&str, &str) = ("path", "#a94300");
const NOTCH: (&str, &str) = ("notch", "#674297");
const PEAK: (&str, &str) = ("peak", "#b42318");

pub(super) fn write(
    out: &mut impl Write,
    case: usize,
    plugin: &str,
    probe: Motion,
    capture: &Capture,
    plan: &Plan,
    samples: &[&[f32]],
) -> io::Result<()> {
    let mut top = 204;
    let height = top + 2 * PANEL_HEIGHT * capture.outputs.len();
    let name = label(plugin);
    let rate = plan.settings.sample_rate_hz;
    let input = capture.input.map_or("shared", crate::delay::Side::name);
    let pulse = f64::from(crate::signal::amplitude(probe.level_dbfs_peak) as f32);
    writeln!(
        out,
        r##"<svg xmlns="http://www.w3.org/2000/svg" data-input="{input}" viewBox="0 0 900 {height}" font-family="system-ui, sans-serif" font-size="14" fill="#19334b">
<title>Motion · case {case} · {name}</title>
<rect width="100%" height="100%" fill="white"/>
<text x="28" y="32" font-size="20" font-weight="bold">Motion · case {case} · {input} input</text>
<text x="28" y="55">{name}</text>
<text x="28" y="78">Pulses: {} dBFS peak · {rate} Hz sample rate · latency removed: {} frames</text>
<text x="28" y="101">Window: {} frames · hop: {} frames · {:.2} Hz/bin · colors: nearest level · gaps: unavailable</text>"##,
        probe.level_dbfs_peak,
        capture.removed_frames,
        capture.window_frames,
        capture.hop_frames,
        capture.bin_hz,
    )?;
    legend(out)?;

    let start = plan.measurement.start;
    let frames = plan.measurement.len() as f64;
    let hops = frames / capture.hop_frames as f64;
    let x = |offset: f64| 92. + 752. * offset / frames;
    for (output, samples) in capture.outputs.iter().zip(samples) {
        let channel = label(output.channel).replace('"', "&quot;");
        let mut lag = Heatmap::new(hops, capture.max_lag_frames + 1);
        let mut gain = Heatmap::new(hops, capture.window_frames / 2 + 1);
        let (mut paths, mut notches, mut peaks) = (Vec::new(), Vec::new(), Vec::new());
        for row in output.rows.iter().filter(|r| !r.gain_db.is_empty()) {
            let offset = row.frame - start;
            let time = (offset / capture.hop_frames) as f64 / hops;
            let window = &samples[offset..=offset + capture.max_lag_frames];
            lag.add(
                time,
                window.iter().map(|v| Some(f64::from(v.abs()) / pulse)),
            );
            gain.add(time, row.gain_db.iter().copied());
            for path in &row.paths {
                if let Some(id) = path.track {
                    paths.push((id, offset, path.lag_frames as f64 * capture.lag_step_ms));
                }
            }
            for feature in &row.features {
                if let Some(id) = feature.track {
                    let tracks = match feature.kind {
                        Kind::Notch => &mut notches,
                        Kind::Peak => &mut peaks,
                    };
                    tracks.push((id, offset, feature.frequency_hz));
                }
            }
        }
        for (class, title, high, map, levels, tracks) in [
            (
                "lag-heatmap",
                "Lag (ms)",
                capture.max_lag_frames as f64 * capture.lag_step_ms,
                lag,
                RATIO,
                vec![(PATH, paths)],
            ),
            (
                "gain-heatmap",
                "Frequency (Hz)",
                f64::from(rate) / 2.,
                gain,
                GAIN,
                vec![(NOTCH, notches), (PEAK, peaks)],
            ),
        ] {
            writeln!(
                out,
                r#"<g transform="translate(0 {top})" data-channel="{channel}">
<text x="28" y="-16" font-weight="bold">{channel} · {title}</text>
<text x="844" y="-16" text-anchor="end">Time (ms) from input frame {start}</text>"#
            )?;
            map.draw(out, class, levels)?;
            // Leave the heatmap visible under a dense comb.
            let dense = tracks.iter().map(|(_, points)| points.len()).sum::<usize>()
                > output.rows.len() * 24;
            let (outline, stroke) = if dense { (0.75, 0.4) } else { (3.5, 1.75) };
            let scale = Scale { low: 0., high };
            writeln!(out, r#"<g stroke-opacity="0.4">"#)?;
            scale.ticks(out)?;
            for tick in 0..=4 {
                let offset = frames * f64::from(tick) / 4.;
                x_tick(out, x(offset), offset * capture.lag_step_ms)?;
            }
            writeln!(out, "</g>")?;

            if class == "lag-heatmap" && output.coverage.is_some() {
                // Separate marks, never joined segments, even when a track exists.
                let clusters = output.rows.iter().flat_map(|r| {
                    r.paths.iter().filter_map(move |p| {
                        p.observation.as_ref().map(|obs| (r.frame, &obs.cluster))
                    })
                });
                if clusters.clone().count() <= 2048 {
                    for (frame, c) in clusters {
                        let px = x((frame - start) as f64);
                        let y = scale.y((c.centroid_frame - frame as f64) * capture.lag_step_ms);
                        writeln!(
                            out,
                            r##"<circle class="cluster" cx="{px:.3}" cy="{y:.3}" r="3" fill="none" stroke="#19334b"><title>Pulse {frame} · gate {}..{} · signed peak {:+.5} · centroid {:.2} frames · ambiguous: {}</title></circle>"##,
                            c.gate.start,
                            c.gate.end,
                            c.strength,
                            c.centroid_frame - frame as f64,
                            c.ambiguous
                        )?;
                    }
                }
            }
            // A white casing keeps tracks legible on both ends of the ramp.
            writeln!(
                out,
                r#"<g fill="none" stroke="white" stroke-width="{outline}" stroke-linecap="round" stroke-linejoin="round">"#
            )?;
            for ((class, color), mut points) in tracks {
                if points.is_empty() {
                    continue;
                }
                // One SVG path per category. Only an adjacent pulse with the
                // same identity continues a subpath, even when tracks cross.
                points.sort_unstable_by_key(|&(id, offset, _)| (id, offset));
                write!(out, r#"<path class="{class}" id="{class}-{top}" d=""#)?;
                let mut next = None;
                for (id, offset, value) in points {
                    let x = x(offset as f64);
                    let y = scale.y(value);
                    if next == Some((id, offset / capture.hop_frames)) {
                        write!(out, "L{x:.4} {y:.3}")?;
                    } else {
                        write!(out, "M{x:.4} {y:.3}h0")?;
                    }
                    next = Some((id, offset / capture.hop_frames + 1));
                }
                writeln!(
                    out,
                    r##""/><use href="#{class}-{top}" stroke="{color}" stroke-width="{stroke}"/>"##
                )?;
            }
            writeln!(out, "</g></g>")?;
            top += PANEL_HEIGHT;
        }
    }
    writeln!(out, "</svg>")
}

fn legend(out: &mut impl Write) -> io::Result<()> {
    for (y, title, levels) in [
        (130, "|Output| / |pulse|", RATIO),
        (156, "Local gain (dB)", GAIN),
    ] {
        writeln!(out, r#"<text x="28" y="{y}">{title}</text>"#)?;
        for (i, (color, level)) in COLORS.iter().zip(levels).enumerate() {
            let x = 166 + 49 * i;
            let ink = if i < 5 { "#19334b" } else { "white" };
            writeln!(
                out,
                r#"<rect x="{x}" y="{}" width="49" height="23" fill="{color}"/><text x="{}" y="{y}" text-anchor="middle" fill="{ink}">{level}</text>"#,
                y - 17,
                x + 24
            )?;
        }
    }
    for ((class, color), x, y) in [(PATH, 640, 130), (NOTCH, 640, 156), (PEAK, 748, 156)] {
        writeln!(
            out,
            r#"<path stroke="{color}" stroke-width="2" d="M{x} {}h24"/><text x="{}" y="{y}">{class}</text>"#,
            y - 5,
            x + 32
        )?;
    }

    Ok(())
}

// Shade the complete local window; the track marks the pulse within it.
// At most one column per pixel.
struct Heatmap {
    width: f64,
    height: usize,
    columns: Vec<Vec<Option<f64>>>,
}

impl Heatmap {
    fn new(hops: f64, bins: usize) -> Self {
        let width = hops.min(752.);
        let height = bins.min(172);
        Self {
            width,
            height,
            columns: vec![vec![None; height]; width.round() as usize + 1],
        }
    }

    fn add(&mut self, time: f64, values: impl ExactSizeIterator<Item = Option<f64>>) {
        let column = &mut self.columns[(time * self.width).round() as usize];
        let bins = values.len();
        let height = self.height;
        for (i, value) in values.enumerate() {
            let Some(value) = value.filter(|v| v.is_finite()) else {
                continue;
            };
            // Retain isolated impulses and the largest excursion from 0 dB,
            // rather than averaging narrow notches into their neighbours.
            let cell = &mut column[height - 1 - i * height / bins];
            if cell.is_none_or(|v| value.abs() > v.abs()) {
                *cell = Some(value);
            }
        }
    }

    fn draw(self, out: &mut impl Write, class: &str, levels: [f64; 9]) -> io::Result<()> {
        // One stroked path per color, one short vertical segment per run.
        let mut paths = [const { String::new() }; 9];
        let nearest = |v| {
            levels
                .windows(2)
                .position(|w| v < (w[0] + w[1]) / 2.)
                .unwrap_or(levels.len() - 1)
        };
        for (x, cells) in self.columns.into_iter().enumerate() {
            let shades: Vec<_> = cells.into_iter().map(|v| v.map(nearest)).collect();
            let mut y = 0;
            for run in shades.chunk_by(|a, b| a == b) {
                if let Some(shade) = run[0] {
                    write!(paths[shade], "M{x} {y}V{}", y + run.len()).unwrap();
                }
                y += run.len();
            }
        }
        if paths.iter().all(String::is_empty) {
            return writeln!(
                out,
                r#"<text x="468" y="86" text-anchor="middle">Unavailable</text>"#
            );
        }
        writeln!(
            out,
            r#"<svg class="{class}" x="92" width="752" height="172" viewBox="-0.5 0 {} {}" preserveAspectRatio="none" shape-rendering="crispEdges" overflow="hidden">"#,
            self.width, self.height
        )?;
        for (color, path) in COLORS.iter().zip(paths) {
            if !path.is_empty() {
                writeln!(out, r#"<path stroke="{color}" d="{path}"/>"#)?;
            }
        }
        writeln!(out, "</svg>")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::Feature;
    use crate::probe::{self, DEFAULT_SETTINGS, Probe, Settings};
    use roxmltree::Document;

    #[test]
    fn heatmaps_and_tracks_keep_pulse_time_and_gaps() {
        let probe = Motion {
            level_dbfs_peak: -12.,
            window_frames: 2048,
        };
        // Eight 64 ms windows. Invert and halve each pulse, delay it by
        // 12 ms, then add 37 frames of declared latency. Invalidate right.
        let settings = Settings {
            sample_rate_hz: 32000,
            settle_ms: 25.,
            measure_ms: 512.,
            ..DEFAULT_SETTINGS
        };
        let plan = Plan::new(settings, Probe::Motion(probe)).unwrap();
        let input = plan.stimulus(37).unwrap();
        let mut raw = [vec![0.; input.len() + 37], vec![0.; input.len() + 37]];
        for (v, &x) in raw[0][37 + 384..].iter_mut().zip(&input) {
            *v = -0.5 * x;
        }
        raw[1][0] = f32::NAN;
        let mut capture = probe::analyze(&plan, &input, &raw, 37, 0)
            .unwrap()
            .motion
            .unwrap();
        // Fix the associations independently of detector thresholds: one
        // missing window, an identity change, then an unresolved reading.
        for (i, row) in capture.outputs[0].rows.iter_mut().enumerate() {
            let track = match i {
                0..=3 => Some(1),
                6 => None,
                _ => Some(2),
            };
            row.paths[0].track = track;
            row.features = [Kind::Notch, Kind::Peak]
                .map(|kind| Feature {
                    track,
                    kind,
                    frequency_hz: if kind == Kind::Notch { 4000. } else { 8000. },
                    prominence_db: 8.,
                })
                .into();
            row.gain_db.fill(Some(-12.));
            row.gain_db[769..].fill(None);
            if i == 2 {
                row.gain_db.clear();
                row.paths.clear();
                row.features.clear();
            }
        }
        let samples = raw.each_ref().map(|s| &s[plan.output_window(37)]);
        let mut bytes = Vec::new();
        write(
            &mut bytes,
            3,
            "A & B <test>\u{1}",
            probe,
            &capture,
            &plan,
            &samples,
        )
        .unwrap();
        let svg = String::from_utf8(bytes).unwrap();
        let xml = Document::parse(&svg).unwrap();
        assert!(xml.descendants().any(|n| n.text() == Some("A & B <test>")));
        assert!(svg.contains("Time (ms) from input frame 800"));
        assert!(svg.contains("latency removed: 37 frames"));
        assert_eq!(svg.matches(">512.00</text>").count(), 4);
        assert!(svg.contains("left · Lag (ms)"));
        assert!(svg.contains("left · Frequency (Hz)"));
        assert_eq!(svg.matches(">Unavailable</text>").count(), 2);
        let heat = |class, color| {
            xml.descendants()
                .find(|n| n.attribute("class") == Some(class))
                .unwrap()
                .children()
                .find(|n| n.attribute("stroke") == Some(color))
                .unwrap()
                .attribute("d")
                .unwrap()
        };
        assert!(heat("lag-heatmap", COLORS[6]).starts_with("M0 128V129M1 128V129M3 128V129"));
        assert!(heat("gain-heatmap", COLORS[1]).starts_with("M0 43V172M1 43V172M3 43V172"));
        // 94 px/hop, first pulse 1/8 hop in; 12 ms lag and 4 and 8 kHz.
        for (class, y) in [
            ("path", "128.972"),
            ("notch", "129.000"),
            ("peak", "86.000"),
        ] {
            let trace = xml
                .descendants()
                .find(|n| n.attribute("class") == Some(class))
                .unwrap();
            assert_eq!(
                trace.attribute("d").unwrap(),
                format!(
                    "M103.7500 {y}h0L201.6973 {y}M390.3857 {y}h0M478.6943 {y}h0L570.5830 {y}M756.5176 {y}h0"
                )
            );
        }
    }
}
