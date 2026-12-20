//! Window centers are already in input time. Plot the measured trajectories,
//! not the fitted cycles, so gaps and nonperiodic motion remain visible.

use super::plot::{Scale, label, x_tick};
use super::spectrum::PANEL_HEIGHT;
use crate::modulation::{Capture, Modulation, Point};
use std::io::{self, Write};
use std::ops::Range;

pub(super) fn write(
    out: &mut impl Write,
    case: usize,
    plugin: &str,
    probe: Modulation,
    capture: &Capture,
    measurement: Range<usize>,
    sample_rate_hz: u32,
) -> io::Result<()> {
    let mut top = 148;
    let height = top + 3 * PANEL_HEIGHT * capture.outputs.len();
    let name = label(plugin);
    writeln!(
        out,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 900 {height}" font-family="system-ui, sans-serif" font-size="14" fill="#19334b">
<title>Modulation · case {case} · {name}</title>
<rect width="100%" height="100%" fill="white"/>
<text x="28" y="32" font-size="20" font-weight="bold">Modulation · case {case}</text>
<text x="28" y="55">{name}</text>
<text x="28" y="78">Carrier: {} Hz sine at {} dBFS peak · {sample_rate_hz} Hz sample rate · latency removed: {} frames</text>
<text x="28" y="101">Window: {} frames · hop: {} frames · gaps: unavailable · dots: isolated readings</text>"##,
        probe.frequency_hz,
        probe.level_dbfs_peak,
        capture.removed_frames,
        capture.window_frames,
        capture.hop_frames,
    )?;

    let start = measurement.start;
    let frames = measurement.len() as f64;
    let x = |offset: f64| 92. + 752. * offset / frames;
    // Use one scale per quantity across channels. Keep tick labels distinct
    // to two decimals even for a silent or unmodulated carrier.
    const PEAK: Scale = Scale {
        low: 0.,
        high: 0.04,
    };
    const SIGNED: Scale = Scale {
        low: -0.02,
        high: 0.02,
    };
    let amplitude: fn(&Point) -> Option<f64> = |p| Some(p.amplitude_peak);
    for (class, title, color, read, mut scale) in [
        (
            "amplitude",
            "Amplitude (linear peak)",
            "#006994",
            amplitude,
            PEAK,
        ),
        (
            "frequency",
            "Frequency deviation (Hz)",
            "#007258",
            |p| p.deviation_hz,
            SIGNED,
        ),
        ("phase", "Phase (rad)", "#674297", |p| p.phase_rad, SIGNED),
    ] {
        let reading = |point: &Point| read(point).filter(|v| v.is_finite());
        for value in capture
            .outputs
            .iter()
            .flat_map(|o| &o.points)
            .filter_map(reading)
        {
            scale.low = scale.low.min(value);
            scale.high = scale.high.max(value);
        }
        for output in &capture.outputs {
            let channel = label(output.channel).replace('"', "&quot;");
            writeln!(
                out,
                r#"<g transform="translate(0 {top})" data-channel="{channel}">
<text x="28" y="-16" font-weight="bold" fill="{color}">{channel} · {title}</text>
<text x="844" y="-16" text-anchor="end">Time (ms) from input frame {start}</text>"#
            )?;
            scale.ticks(out)?;
            for tick in 0..=4 {
                let offset = frames * f64::from(tick) / 4.;
                x_tick(out, x(offset), offset * 1000. / f64::from(sample_rate_hz))?;
            }
            let mut next = None;
            for point in &output.points {
                let Some(value) = reading(point) else {
                    continue;
                };
                if next.is_none() {
                    write!(
                        out,
                        r#"<path class="{class}" fill="none" stroke="{color}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d=""#
                    )?;
                }
                let x = x((point.frame - start) as f64);
                let y = scale.y(value);
                if next == Some(point.frame) {
                    write!(out, "L{x:.4} {y:.3}")?;
                } else {
                    write!(out, "M{x:.4} {y:.3}h0")?;
                }
                next = Some(point.frame + capture.hop_frames);
            }
            if next.is_some() {
                writeln!(out, "\"/>")?;
            } else {
                writeln!(
                    out,
                    r#"<text x="468" y="86" text-anchor="middle">Unavailable</text>"#
                )?;
            }
            writeln!(out, "</g>")?;
            top += PANEL_HEIGHT;
        }
    }
    writeln!(out, "</svg>")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signal::sine;
    use roxmltree::Document;

    #[test]
    fn input_time_and_independent_gaps_survive_without_cycle_fits() {
        let probe = Modulation {
            frequency_hz: 1000.,
            level_dbfs_peak: -18.,
        };
        // 32 ms at 48 kHz. Silence one hop at 17 ms on the left and the
        // entire carrier on the right. Neither output has a periodic fit.
        let input = sine(32 * 48, 48000, probe.frequency_hz, probe.level_dbfs_peak);
        let mut left = input.clone();
        left[16 * 48..=18 * 48].fill(0.);
        let right = vec![0.; input.len()];
        let channels = [
            ("left", Some(left.as_slice())),
            ("right", Some(right.as_slice())),
        ];
        let capture = probe.analyze(1200, 48000, 37, &input, channels.into_iter());
        let mut bytes = Vec::new();
        write(
            &mut bytes,
            1,
            "A & B <test>\u{1}",
            probe,
            &capture,
            1200..1200 + input.len(),
            48000,
        )
        .unwrap();
        let svg = String::from_utf8(bytes).unwrap();
        let xml = Document::parse(&svg).unwrap();
        assert!(xml.descendants().any(|n| n.text() == Some("A & B <test>")));
        assert!(svg.contains("Time (ms) from input frame 1200"));
        assert!(svg.contains("latency removed: 37 frames"));
        assert_eq!(svg.matches(">32.00</text>").count(), 6);
        assert!(svg.contains("right · Amplitude (linear peak)"));
        assert!(svg.contains("left · Frequency deviation (Hz)"));
        assert!(svg.contains("left · Phase (rad)"));
        let path = |channel, class| {
            xml.descendants()
                .find(|n| {
                    n.attribute("class") == Some(class)
                        && n.parent().unwrap().attribute("data-channel") == Some(channel)
                })
                .and_then(|n| n.attribute("d"))
        };
        let amplitude = path("left", "amplitude").unwrap();
        assert!(amplitude.starts_with("M209.5000 ")); // 5 ms, not frame zero
        assert_eq!(amplitude.matches('M').count(), 1);
        assert!(amplitude.contains("L491.5000 ")); // 17 ms
        // Phase resumes at 19 ms; centered frequency needs one more hop.
        for (class, start, resume) in [
            ("phase", "M209.5000 ", "M538.5000 "),
            ("frequency", "M256.5000 ", "M585.5000 "),
        ] {
            let trace = path("left", class).unwrap();
            assert_eq!(trace.matches('M').count(), 2);
            assert!(trace.starts_with(start));
            assert!(trace.contains(resume));
            assert!(!trace.contains("491.5000 "));
        }
        assert!(
            path("right", "amplitude")
                .unwrap()
                .starts_with("M209.5000 172.000h0")
        );
        assert_eq!(path("right", "phase"), None);
        assert_eq!(path("right", "frequency"), None);
    }
}
