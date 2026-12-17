//! Plot the aligned output, not the input levels, against input-frame numbers.

use super::{impulse::trace, plot::label};
use crate::step::{Capture, Status, Step};
use std::io::{self, Write};

const PANEL_HEIGHT: usize = 304;

pub(super) fn write(
    out: &mut impl Write,
    case: usize,
    name: &str,
    probe: Step,
    capture: &Capture,
    samples: &[&[f32]],
) -> io::Result<()> {
    let start = capture.pre_roll_frames;
    let frames = capture.capture_frames;
    let end = start + frames;
    let x = |offset: usize| 124. + 720. * offset as f64 / frames as f64;
    let transition = x(capture.from_frames);
    let height = 152 + PANEL_HEIGHT * capture.outputs.len();
    let plugin = label(name);
    writeln!(
        out,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 900 {height}" font-family="system-ui, sans-serif" font-size="14" fill="#19334b">
<title>Step response · case {case} · {plugin}</title>
<rect width="100%" height="100%" fill="white"/>
<text x="28" y="32" font-size="20" font-weight="bold">Step response · case {case}</text>
<text x="28" y="55">{plugin}</text>
<text x="28" y="78">Observation [{start}, {end}) · pre-roll: {start} frames · latency removed: {} frames</text>
<text x="28" y="101" fill="#876000">Transition at frame {} · input {:+?} → {:+?} linear · measured plateaus: {} + {} frames</text>
<text x="28" y="124" fill="#007258">Dashed: steady DC ±{:?} · hold: {} frames · circle: start of final in-band run</text>"##,
        capture.removed_frames,
        capture.transition_frame,
        probe.from,
        probe.to,
        capture.from_frames,
        capture.to_frames,
        probe.band,
        probe.hold_frames
    )?;

    for (i, row) in capture.outputs.iter().enumerate() {
        let top = 184 + i * PANEL_HEIGHT;
        let channel = label(row.channel).replace('"', "&quot;");
        writeln!(
            out,
            r#"<g transform="translate(0 {top})" data-channel="{channel}">
<text x="28" y="-30" font-weight="bold">{channel} · Output amplitude (linear) vs input frame</text>"#
        )?;
        if row.status == Status::InvalidAudio {
            writeln!(
                out,
                r##"<text x="484" y="80" text-anchor="middle" fill="#b42318">Invalid audio · no trace or measurements</text></g>"##
            )?;
            continue;
        }
        let signal = samples[i];
        let limit = signal
            .iter()
            .fold(row.steady.unwrap_or(0.).abs() + probe.band, |peak, &y| {
                peak.max(f64::from(y).abs())
            });
        let y = |value: f64| 80. - 80. * (value / limit);
        for (pos, value) in [
            (0, format!("+{limit:.4e}")),
            (80, "0".into()),
            (160, format!("-{limit:.4e}")),
        ] {
            writeln!(
                out,
                r##"<path stroke="#d3dee7" d="M124 {pos}H844"/><text x="112" y="{}" text-anchor="end">{value}</text>"##,
                pos + 5
            )?;
        }
        let ticks = frames.min(4);
        for tick in 0..=ticks {
            let offset = frames * tick / ticks;
            let pos = x(offset);
            writeln!(
                out,
                r##"<path stroke="#e6edf2" d="M{pos:.4} 0V160"/><text x="{pos:.4}" y="186" text-anchor="middle">{}</text>"##,
                start + offset
            )?;
        }
        writeln!(
            out,
            r##"<path class="transition" stroke="#876000" d="M{transition:.4} -9V168"/>"##
        )?;
        trace(out, signal, x, |v| y(f64::from(v)))?;
        if let Some(steady) = row.steady {
            let high = y(steady + probe.band);
            let low = y(steady - probe.band);
            writeln!(
                out,
                r##"<path class="band" stroke="#007258" stroke-dasharray="5 4" d="M{transition:.4} {high:.4}H844M{transition:.4} {low:.4}H844"/>"##
            )?;
            if low - high < 2.0 {
                writeln!(
                    out,
                    r##"<text x="844" y="-30" text-anchor="end" fill="#007258">Band edges overlap at this scale</text>"##
                )?;
            }
        }
        writeln!(out, r#"<text x="28" y="212">{}</text>"#, row.levels())?;
        if let (Some(delay), Some(response)) = (row.settling_frames, row.response()) {
            let offset = capture.from_frames + delay;
            writeln!(
                out,
                r##"<circle class="settling" cx="{:.4}" cy="{:.2}" r="5" fill="none" stroke="#007258" stroke-width="2"/>
<text x="28" y="236">{response}</text>"##,
                x(offset),
                y(f64::from(signal[offset]))
            )?;
        }
        writeln!(out, "</g>")?;
    }
    writeln!(out, "</svg>")
}

#[cfg(test)]
mod tests {
    use super::*;
    use roxmltree::Document;

    #[test]
    fn aligned_trace_marks_settling_and_omits_invalid_audio() {
        let probe = Step {
            from: 0.25,
            to: -0.25,
            offset_frames: 2,
            band: 0.0001,
            hold_frames: 3,
        };
        let left = [0.25, 0.25, -0.5, -0.25, -0.25, -0.25];
        let channels = [("left", Some(left.as_slice())), ("right", None)];
        let capture = probe.analyze(100..106, 48000, 37, channels.into_iter());
        let mut bytes = Vec::new();
        write(
            &mut bytes,
            2,
            "A & B <test>",
            probe,
            &capture,
            &[&left, &[f32::NAN; 6]],
        )
        .unwrap();
        let svg = String::from_utf8(bytes).unwrap();
        let xml = Document::parse(&svg).unwrap();
        assert!(xml.descendants().any(|n| n.text() == Some("A & B <test>")));
        assert!(svg.contains("Transition at frame 102 · input +0.25 → -0.25"));
        assert!(svg.contains("latency removed: 37 frames"));
        assert!(svg.contains("settling 1 frame (0.021 ms)"));
        assert!(svg.contains("Invalid audio"));
        assert_eq!(svg.matches("class=\"waveform\"").count(), 1);
        assert!(svg.contains("L364.0000 160.00L484.0000 120.00"));
        assert!(svg.contains("M364.0000 119.9840H844M364.0000 120.0160H844"));
        let marker = xml
            .descendants()
            .find(|n| n.has_tag_name("circle"))
            .unwrap();
        assert_eq!(marker.attribute("cx"), Some("484.0000"));
        assert_eq!(marker.attribute("cy"), Some("120.00"));
    }
}
