//! The inverse is already in input time. Its indices are lags, not raw frames.

use super::impulse::trace;
use super::plot::{label, x_tick};
use super::spectrum::{PANEL_HEIGHT, Panels};
use crate::sweep::{Capture, Output, Sweep, Unavailable};
use std::io::{self, Write};

const IMPULSE_HEIGHT: usize = 264;

pub(super) fn write(
    out: &mut impl Write,
    case: usize,
    plugin: &str,
    probe: Sweep,
    capture: &Capture,
) -> io::Result<()> {
    let bands = capture.valid_bands_hz.chunks(3);
    let mut top = 127 + 23 * bands.len().max(1);
    let height = top + (IMPULSE_HEIGHT + 2 * PANEL_HEIGHT) * capture.outputs.len();
    let name = label(plugin);
    writeln!(
        out,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 900 {height}" font-family="system-ui, sans-serif" font-size="14" fill="#19334b">
<title>Sweep · case {case} · {name}</title>
<rect width="100%" height="100%" fill="white"/>
<text x="28" y="32" font-size="20" font-weight="bold">Sweep · case {case} · {name}</text>
<text x="28" y="58">Swept sine · {}–{} Hz · {:.4} Hz/bin · gaps: unavailable · dots: isolated bins</text>
<text x="28" y="81">Lag 0 at sweep start (frame {}) · declared latency removed: {} frames (once)</text>"##,
        probe.from_hz,
        probe.to_hz,
        capture.bin_spacing_hz,
        capture.origin_frame,
        capture.latency_removed_frames,
    )?;
    if capture.valid_bands_hz.is_empty() {
        writeln!(out, r#"<text x="28" y="104">Valid bands: none</text>"#)?;
    }
    for (i, row) in bands.enumerate() {
        let ranges = row
            .iter()
            .map(|[low, high]| format!("{low:.4}–{high:.4} Hz"))
            .collect::<Vec<_>>()
            .join(" · ");
        writeln!(
            out,
            r#"<text x="28" y="{}">Valid bands: {ranges}</text>"#,
            104 + 23 * i
        )?;
    }
    for output in &capture.outputs {
        let channel = label(output.channel).replace('"', "&quot;");
        writeln!(
            out,
            r#"<g transform="translate(0 {top})" data-channel="{channel}">
<text x="28" y="-16" font-weight="bold">Band-limited impulse · {channel} · signed amplitude (linear) vs lag (frames)</text>"#
        )?;
        if let Some(reason) = &output.unavailable {
            let reason = match reason {
                Unavailable::InvalidAudio => "Invalid audio",
                Unavailable::TruncatedTail => "Truncated tail",
                Unavailable::WeakExcitation => "Weak excitation",
            };
            writeln!(
                out,
                r##"<text x="468" y="86" text-anchor="middle" fill="#b42318">{reason} · no impulse or timing readings</text>"##
            )?;
        } else {
            impulse(out, output)?;
        }
        writeln!(out, "</g>")?;
        top += IMPULSE_HEIGHT;
    }
    let mut panels = Panels::new(out, top, [probe.from_hz, probe.to_hz]);
    panels.timing(
        capture
            .outputs
            .iter()
            .map(|o| (o.channel, o.response.as_slice())),
    )?;
    panels.finish(height)
}

fn impulse(out: &mut impl Write, output: &Output) -> io::Result<()> {
    let peak = output.peak_frame.map(|lag| (lag, output.impulse[lag]));
    let limit = peak.map_or(1., |(_, amplitude)| amplitude.abs());
    let last = output.impulse.len() - 1;
    let x = |lag: usize| 92. + 752. * lag as f64 / last as f64;
    let y = |value: f64| 86. - 86. * (value / limit);
    for level in [limit, 0., -limit] {
        let pos = y(level);
        let tick = if level == 0. {
            "0".into()
        } else {
            format!("{level:.3e}")
        };
        writeln!(
            out,
            r##"<path stroke="#d3dee7" d="M92 {pos}H844"/><text x="80" y="{}" text-anchor="end">{tick}</text>"##,
            pos + 5.
        )?;
    }
    for i in 0..=4 {
        let lag = i * last / 4;
        x_tick(out, x(lag), lag as f64)?;
    }
    trace(out, &output.impulse, x, y)?;
    if let Some((lag, amplitude)) = peak {
        writeln!(
            out,
            r##"<circle class="peak" cx="{:.2}" cy="{:.2}" r="5" fill="none" stroke="#674297" stroke-width="2"/>
<text x="28" y="220">Peak lag {lag} frames · amplitude {amplitude:+.6}</text>"##,
            x(lag),
            y(amplitude)
        )
    } else {
        writeln!(out, r#"<text x="28" y="220">Zero impulse · no peak</text>"#)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sweep::Law;
    use roxmltree::Document;

    #[test]
    fn signed_peak_uses_lag_not_raw_time_and_unavailable_outputs_stay_blank() {
        let probe = Sweep {
            law: Law::Linear,
            from_hz: 500.,
            to_hz: 3500.,
            level_dbfs_peak: -18.,
            fade_frames: 4,
            tail_frames: 64,
            regularization_db: -120.,
        };
        // A pair of impulses cancels at 2 kHz. The inverted output lags by
        // one quarter of the 64-frame window, independent of the origin.
        let mut input = [0.; 512];
        input[0] = 1.;
        input[2] = 1.;
        let mut left = [0.; 512];
        left[16] = -1.;
        left[18] = -1.;
        let truncated = [1.; 512];
        for (right, reason) in [
            (None, "Invalid audio"),
            (Some(truncated.as_slice()), "Truncated tail"),
        ] {
            let channels = [("left", Some(left.as_slice())), ("right", right)];
            let capture = probe.analyze(100, 8000, 37, &input, channels.into_iter());
            let mut bytes = Vec::new();
            write(&mut bytes, 1, "A & B", probe, &capture).unwrap();
            let svg = String::from_utf8(bytes).unwrap();
            let xml = Document::parse(&svg).unwrap();
            assert!(svg.contains(
                "Lag 0 at sweep start (frame 100) · declared latency removed: 37 frames (once)"
            ));
            assert!(svg.contains("Valid bands: 500.0000–1984.3750 Hz · 2015.6250–3500.0000 Hz"));
            assert!(svg.contains("Peak lag 16 frames · amplitude -"));
            assert!(svg.contains(reason));
            for class in ["waveform", "peak", "phase", "group-delay"] {
                let mut paths = xml
                    .descendants()
                    .filter(|n| n.attribute("class") == Some(class));
                let node = paths.next().unwrap();
                assert_eq!(
                    node.parent().unwrap().attribute("data-channel"),
                    Some("left")
                );
                assert!(paths.next().is_none());
                match class {
                    "peak" => {
                        assert_eq!(node.attribute("cx"), Some("280.00"));
                        assert_eq!(node.attribute("cy"), Some("172.00"));
                    }
                    "waveform" => {
                        assert!(node.attribute("d").unwrap().contains("L280.0000 172.00"))
                    }
                    _ => assert_eq!(node.attribute("d").unwrap().matches('M').count(), 2),
                }
            }
        }
    }
}
