//! One time axis for stimulus steps, matched RMS gain and timing evidence.

use super::plot::{Scale, label, x_tick};
use crate::envelope::{Capture, Envelope, Unavailable};
use std::io::{self, Write};

pub(super) fn write(
    out: &mut impl Write,
    case: usize,
    name: &str,
    probe: Envelope,
    capture: &Capture,
) -> io::Result<()> {
    let start = capture.settle_frames;
    let frames = capture.segments.last().unwrap().frames.end - start;
    let rate = f64::from(capture.sample_rate_hz);
    let x = |frame: f64| 92. + 752. * (frame - start as f64) / frames as f64;
    let mut scale = Scale { low: -1., high: 1. };
    for gain in capture
        .outputs
        .iter()
        .flat_map(|o| &o.trace)
        .filter_map(|p| p.gain_db)
    {
        scale.low = scale.low.min(gain);
        scale.high = scale.high.max(gain);
    }
    let height = 210 + 260 * capture.outputs.len();
    let low = if probe.burst {
        "gap".to_string()
    } else {
        format!("{:.2}", probe.low_dbfs_peak)
    };
    let d = &capture.detector;
    writeln!(
        out,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 900 {height}" font-family="system-ui, sans-serif" font-size="14" fill="#19334b">
<title>Gain envelope · case {case} · {}</title>
<rect width="100%" height="100%" fill="white"/>
<text x="28" y="30" font-size="20" font-weight="bold">Gain envelope · case {case}</text>
<text x="28" y="52">{}</text>
<text x="28" y="76">Matched RMS · window / hop {} frames · resolution {:.4} ms · input floor {} dBFS RMS · latency removed {} frames</text>
<text x="28" y="101">Input (dBFS peak) · {} Hz sine · level steps</text>
<text x="80" y="125" text-anchor="end">{:.2}</text>
<text x="80" y="157" text-anchor="end">{low}</text>
<path class="levels" fill="none" stroke="#876000" stroke-width="2" d="M92 152"##,
        label(name),
        label(name),
        d.window_frames,
        d.resolution_ms,
        d.floor_dbfs_rms,
        capture.removed_frames,
        probe.frequency_hz,
        probe.high_dbfs_peak
    )?;
    for (i, s) in capture.segments.iter().enumerate() {
        write!(
            out,
            "V{}H{:.4}",
            if i % 2 == 1 { 120 } else { 152 },
            x(s.frames.end as f64)
        )?;
    }
    writeln!(
        out,
        r##""/>
<rect x="28" y="172" width="16" height="14" fill="#d1e8f5"/>
<text x="52" y="184">Plateau window</text>
<circle cx="192" cy="179" r="4" fill="#007258"/><text x="204" y="184">10%</text>
<circle cx="264" cy="179" r="6" stroke="#674297" stroke-width="2" fill="none"/><text x="278" y="184">90% of gain change</text>
<text x="844" y="184" text-anchor="end">Time (ms) from input frame {start}</text>"##
    )?;
    for (i, row) in capture.outputs.iter().enumerate() {
        let top = 230 + 260 * i;
        let channel = label(row.channel).replace('"', "&quot;");
        writeln!(
            out,
            r#"<g transform="translate(0 {top})" data-channel="{channel}">
<text x="28" y="-15" font-weight="bold">{channel} · Gain (dB)</text>"#
        )?;
        for s in &capture.segments {
            let a = x(s.plateau_frames.start as f64);
            let b = x(s.plateau_frames.end as f64);
            writeln!(
                out,
                r##"<rect class="plateau" x="{a:.4}" width="{:.4}" height="172" fill="#d1e8f5"><title>Plateau frames {:?}</title></rect>
<path stroke="#876000" stroke-dasharray="4 4" d="M{:.4} 0V172"/>"##,
                b - a,
                s.plateau_frames,
                x(s.frames.start as f64)
            )?;
        }
        scale.ticks(out)?;
        for tick in 0..=4 {
            let offset = frames as f64 * f64::from(tick) / 4.;
            x_tick(out, x(start as f64 + offset), offset * 1000. / rate)?;
        }
        write!(
            out,
            r##"<path class="gain" fill="none" stroke="#006994" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d=""##
        )?;
        let mut command = 'M';
        for p in &row.trace {
            if let Some(gain) = p.gain_db {
                write!(
                    out,
                    "{command}{:.4} {:.3}",
                    x(p.center_frame),
                    scale.y(gain)
                )?;
                if command == 'M' {
                    write!(out, "h0")?;
                }
                command = 'L';
            } else {
                command = 'M';
            }
        }
        writeln!(out, "\"/>")?;
        for t in &row.transitions {
            let (Some(g0), Some(g1)) = (t.before_db, t.after_db) else {
                continue;
            };
            let kind = if t.attack { "attack" } else { "release" };
            for (percent, crossing, style) in [
                (10, t.crossing_10_ms, r##"r="4" fill="#007258""##),
                (
                    90,
                    t.crossing_90_ms,
                    r##"r="6" stroke="#674297" stroke-width="2" fill="none""##,
                ),
            ] {
                let Some(ms) = crossing else { continue };
                let gain = g0 + f64::from(percent) / 100. * (g1 - g0);
                writeln!(
                    out,
                    r#"<circle class="crossing" cx="{:.4}" cy="{:.3}" {style}><title>#{}, {kind} {percent}%: {ms:.4} ms from step, {gain:.3} dB</title></circle>"#,
                    x(t.step_frame as f64 + ms * rate / 1000.),
                    scale.y(gain),
                    t.repetition
                )?;
            }
        }
        let note = if row
            .trace
            .iter()
            .any(|p| p.unavailable == Some(Unavailable::InvalidAudio))
        {
            "Invalid audio · no gain or timing measurements"
        } else if row.trace.iter().any(|p| p.gain_db.is_none()) {
            "Gaps: input below floor or silent output · no gain reference across gaps"
        } else if row.transitions.iter().all(|t| t.duration_ms.is_none()) {
            "No resolved 10–90% intervals"
        } else {
            ""
        };
        writeln!(out, r#"<text x="92" y="220">{note}</text></g>"#)?;
    }
    writeln!(out, "</svg>")
}

#[cfg(test)]
mod tests {
    use super::*;
    use roxmltree::Document;

    fn render(burst: bool) -> String {
        let probe = Envelope {
            frequency_hz: 1000.,
            low_dbfs_peak: -36.,
            high_dbfs_peak: -12.,
            repetitions: 2,
            burst,
            window_frames: 48,
        };
        let window = 37..37 + 5 * 4800;
        let samples = probe.generate(window.clone(), 48000);
        let input = &samples[window.clone()];
        let mut y = input.to_vec();
        for (i, s) in y[4800..9600].iter_mut().enumerate() {
            *s *= 10_f32.powf(-0.5 * (i as f32 / 2400.).min(1.));
        }
        let channels = [("left", Some(y.as_slice())), ("right", None)];
        let c = probe.analyze(window, 48000, 91, input, channels.into_iter());
        let mut bytes = Vec::new();
        write(&mut bytes, 3, "A & B <script>\u{1}", probe, &c).unwrap();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn step_and_crossing_coordinates_share_the_measurement_origin() {
        let svg = render(false);
        let xml = Document::parse(&svg).unwrap();
        assert!(
            xml.descendants()
                .any(|n| n.text() == Some("A & B <script>"))
        );
        assert!(svg.contains("Input (dBFS peak)"));
        assert!(svg.contains("Time (ms) from input frame 37"));
        assert!(svg.contains("Invalid audio"));
        assert!(svg.contains("H242.4000V120")); // 100 ms
        let nodes = |class| {
            xml.descendants()
                .filter(move |n| n.attribute("class") == Some(class))
        };
        let first = nodes("plateau").next().unwrap();
        assert_eq!(first.attribute("x"), Some("234.8800")); // 95 ms
        assert_eq!(first.attribute("width"), Some("7.5200"));
        assert_eq!(nodes("crossing").count(), 2);
        for (marker, ms) in nodes("crossing").zip([105., 145.]) {
            let x = marker.attribute("cx").unwrap().parse::<f64>().unwrap();
            assert!((x - (92. + 752. * ms / 500.)).abs() < 0.1);
        }
    }

    #[test]
    fn bursts_have_disconnected_gain_paths_and_no_crossings() {
        let svg = render(true);
        let xml = Document::parse(&svg).unwrap();
        let gain = xml
            .descendants()
            .find(|n| n.attribute("class") == Some("gain"))
            .unwrap();
        assert_eq!(gain.attribute("d").unwrap().matches('M').count(), 2);
        assert!(!svg.contains("class=\"crossing\""));
        assert!(svg.contains("Gaps:"));
    }
}
