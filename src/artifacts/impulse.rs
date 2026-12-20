//! Signed output in input time. The supplied windows already exclude latency;
//! neither the stimulus nor the detected events move the samples.

use super::plot::label;
use crate::impulse::{Capture, Echoes, Impulse, Kind, Output, RepeatFit, Status, Tap};
use std::io::{self, Write};

const WIDTH: usize = 720;
const PANEL_HEIGHT: usize = 376;
const FIT_HEIGHT: usize = 164;

pub(super) fn write(
    out: &mut impl Write,
    case: usize,
    name: &str,
    probe: Impulse,
    capture: &Capture,
    samples: &[&[f32]],
) -> io::Result<()> {
    let stimulus = capture.stimulus_frame;
    let start = stimulus - probe.offset_frames;
    let frames = capture.capture_frames;
    let end = start + frames;
    let x = |offset: usize| 124. + WIDTH as f64 * offset as f64 / frames as f64;
    let stimulus_x = x(probe.offset_frames);
    let fits = capture
        .outputs
        .iter()
        .filter_map(Output::repeat_fit)
        .count();
    let height = 136 + PANEL_HEIGHT * capture.outputs.len() + FIT_HEIGHT * fits;
    let plugin = match name.char_indices().nth(50) {
        Some((i, _)) => format!("{}…", label(&name[..i])),
        None => label(name),
    };
    writeln!(
        out,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 900 {height}" font-family="system-ui, sans-serif" font-size="14" fill="#19334b">
<title>Impulse response · case {case} · {}</title>
<rect width="100%" height="100%" fill="white"/>
<text x="28" y="32" font-size="20" font-weight="bold">Impulse response · case {case}</text>
<text x="28" y="55">{plugin}</text>
<text x="28" y="78">Start frame {start} · observation limit: frame {end} (exclusive) · latency removed: {} frames</text>
<path fill="#876000" d="M28 92h12l-6 9Z"/>
<text x="48" y="101">Stimulus at frame {stimulus} · input amplitude {:+?} · dashed: threshold ±{:?} (linear)</text>"##,
        label(name),
        capture.removed_frames,
        probe.sample(),
        probe.threshold
    )?;

    let mut next = 160;
    for (i, output) in capture.outputs.iter().enumerate() {
        let top = next;
        next += PANEL_HEIGHT;
        let channel = label(output.channel).replace('"', "&quot;");
        writeln!(
            out,
            r#"<g transform="translate(0 {top})" data-channel="{channel}">
<text x="28" y="-30" font-weight="bold">{channel} · Output amplitude (linear) vs input frame</text>"#
        )?;
        if output.status == Status::InvalidAudio {
            writeln!(
                out,
                r##"<text x="484" y="80" text-anchor="middle" fill="#b42318">Invalid audio · no trace or timing measurements</text></g>"##
            )?;
            continue;
        }

        // The threshold bounds every sample when there was no detection.
        let limit = output.peak.map_or(probe.threshold, |p| p.amplitude.abs());
        let y = |value: f32| 80. - 80. * f64::from(value) / f64::from(limit);
        let magnitude = if (0.01..1000.).contains(&limit) {
            limit.to_string()
        } else {
            format!("{limit:.4e}")
        };
        for (pos, value) in [
            (0, format!("+{magnitude}")),
            (80, "0".into()),
            (160, format!("-{magnitude}")),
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
            r##"<path class="stimulus" fill="#876000" stroke="#876000" d="M{stimulus_x:.4} -9l-6 -9h12Z M{stimulus_x:.4} -9V168"/>"##
        )?;
        trace(out, samples[i], x, y)?;
        if let Some(echoes) = &output.echoes {
            taps(out, echoes, |frame| x(frame - start), y)?;
            if let Some(fit) = output.repeat_fit() {
                decay(out, echoes, fit)?;
                next += FIT_HEIGHT;
            }
        }

        // Overlay silence rather than displacing small thresholds from their true values.
        let positive = y(probe.threshold);
        let negative = y(-probe.threshold);
        writeln!(
            out,
            r##"<path stroke="#d58b00" stroke-width="2" stroke-dasharray="5 4" fill="none" d="M124 {positive:.4}H844M124 {negative:.4}H844"/>"##
        )?;
        if negative - positive < 2.0 {
            writeln!(
                out,
                r##"<text x="844" y="-30" text-anchor="end" fill="#876000">± thresholds overlap at this scale</text>"##
            )?;
        }

        if output.status == Status::BelowThreshold {
            writeln!(
                out,
                r#"<text x="28" y="210">No detection (below threshold)</text>"#
            )?;
        }
        // A dot inside an open ring keeps both events visible at the same
        // sample. Keep the corresponding keys and readings off the trace.
        for (event, title, row, style) in [
            (
                output.arrival,
                "First arrival",
                210,
                r##"r="3" fill="#007258""##,
            ),
            (
                output.peak,
                "Peak",
                232,
                r##"r="6" fill="none" stroke="#674297" stroke-width="2""##,
            ),
        ] {
            let Some(marker) = event else { continue };
            writeln!(
                out,
                r#"<circle class="event" cx="{:.4}" cy="{:.2}" {style}/>
<circle cx="34" cy="{}" {style}/>
<text x="48" y="{row}">{channel} · {title} · frame {} · amplitude {:+?} · delay {:+} frames ({:+.3} ms)</text>"#,
                x(marker.frame - start),
                y(marker.amplitude),
                row - 5,
                marker.frame,
                marker.amplitude,
                marker.delay_frames,
                marker.delay_ms
            )?;
        }
        if let Some(tail) = &output.tail {
            writeln!(out, r#"<text x="48" y="254">{tail}</text>"#)?;
            let ring = tail.post_peak.map_or_else(
                || "no post-peak signal observed".to_owned(),
                |m| format!("post-peak {:+?} at frame {}", m.amplitude, m.frame),
            );
            writeln!(
                out,
                r#"<text x="48" y="276">Hold: {} frames · {ring}</text>"#,
                probe.hold_frames
            )?;
        }
        writeln!(out, "</g>")?;
    }
    writeln!(out, "</svg>")
}

// Signed stems use the trace axes. Dense plots combine the ordered peaks
// in each pixel into a single stem that always includes zero.
fn taps(
    out: &mut impl Write,
    echoes: &Echoes,
    x: impl Fn(usize) -> f64,
    y: impl Fn(f32) -> f64,
) -> io::Result<()> {
    let key = if echoes.events.len() > WIDTH {
        write!(
            out,
            r##"<path class="tap" stroke="#674297" stroke-opacity="0.7" d=""##
        )?;
        let column = |tap: &Tap| x(tap.marker.frame) as usize;
        for bucket in echoes.events.chunk_by(|a, b| column(a) == column(b)) {
            let (mut low, mut high) = (0.0_f32, 0.0_f32);
            for tap in bucket {
                low = low.min(tap.marker.amplitude);
                high = high.max(tap.marker.amplitude);
            }
            let pos = column(&bucket[0]);
            write!(out, "M{pos}.5 {:.2}V{:.2}", y(high), y(low))?;
        }
        writeln!(out, "\"/>")?;
        "Purple: strongest tap of each polarity per pixel · all events in JSON"
    } else {
        for tap in &echoes.events {
            let color = if tap.ambiguous {
                "#b42318"
            } else if tap.kind == Kind::Return {
                "#007258"
            } else {
                "#674297"
            };
            let pos = x(tap.marker.frame);
            let end = y(tap.marker.amplitude);
            writeln!(
                out,
                r#"<path class="tap" stroke="{color}" stroke-width="2" d="M{pos:.4} 80V{end:.2}m-4 0h8"><title>{:?} · {:+} frames · gain {:+.6e}</title></path>"#,
                tap.kind, tap.marker.delay_frames, tap.gain
            )?;
        }
        "Signed taps: purple prompt/early · green return · red ambiguous"
    };
    let limit = if echoes.capture_limited {
        " · capture limited"
    } else {
        ""
    };
    writeln!(out, r#"<text x="48" y="298">{key}{limit}</text>"#)?;
    if let Some(reason) = echoes.unavailable {
        writeln!(
            out,
            r#"<text x="48" y="320">No repeat fit: {reason}</text>"#
        )?;
    }
    Ok(())
}

fn decay(out: &mut impl Write, echoes: &Echoes, fit: &RepeatFit) -> io::Result<()> {
    let taps = echoes.fitted_returns();
    let n = taps.len();
    let first = fit.first_gain_db;
    let last = first + fit.decay_db_per_repeat * (n - 1) as f64;
    let high = first.max(taps[0].gain_db()) + 0.1;
    let low = last.min(taps[n - 1].gain_db()) - 0.1;
    let y = |db: f64| 352. + 96. * (high - db) / (high - low);
    writeln!(
        out,
        r##"<text x="48" y="320">{n} returns · spacing {:.3} frames · gain {:+.6} · fitted decay {:+.4} dB/repeat</text>
<text x="112" y="357" text-anchor="end">{high:.2} dB</text>
<text x="112" y="453" text-anchor="end">{low:.2} dB</text>
<path stroke="#d3dee7" d="M124 352H844M124 448H844"/>
<path class="decay-fit" stroke="#674297" stroke-width="2" d="M124 {:.3}L844 {:.3}"/>
<text x="124" y="474">Return 1</text><text x="484" y="474" text-anchor="middle">Gain magnitude vs stimulus (dB) · dots observed, line fitted</text>
<text x="844" y="474" text-anchor="end">Return {n}</text>"##,
        fit.spacing_frames,
        fit.repeat_gain,
        fit.decay_db_per_repeat,
        y(first),
        y(last)
    )?;
    // Monotonically decreasing by construction. Always show both endpoints.
    for i in (0..n - 1).step_by(n.div_ceil(WIDTH)).chain([n - 1]) {
        let x = 124. + WIDTH as f64 * i as f64 / (n - 1) as f64;
        writeln!(
            out,
            r##"<circle class="return-db" fill="#007258" cx="{x:.3}" cy="{:.3}" r="3"/>"##,
            y(taps[i].gain_db())
        )?;
    }
    Ok(())
}

// Keep both edges and both extrema of each pixel bucket in sample order.
// A single-sample spike of either polarity survives even at the frame budget.
pub(super) fn trace<T: Copy + PartialOrd>(
    out: &mut impl Write,
    samples: &[T],
    x: impl Fn(usize) -> f64,
    y: impl Fn(T) -> f64,
) -> io::Result<()> {
    write!(
        out,
        r##"<path class="waveform" fill="none" stroke="#006994" stroke-width="1.5" stroke-linejoin="round" stroke-linecap="round" d=""##
    )?;
    let stride = samples.len().div_ceil(WIDTH);
    let mut command = 'M';
    for (bucket, chunk) in samples.chunks(stride).enumerate() {
        let (mut lo, mut hi) = (0, 0);
        for i in 1..chunk.len() {
            if chunk[i] < chunk[lo] {
                lo = i;
            }
            if chunk[i] > chunk[hi] {
                hi = i;
            }
        }
        let mut previous = None;
        for i in [0, lo.min(hi), lo.max(hi), chunk.len() - 1] {
            if previous != Some(i) {
                write!(
                    out,
                    "{command}{:.4} {:.2}",
                    x(bucket * stride + i),
                    y(chunk[i])
                )?;
                command = 'L';
                previous = Some(i);
            }
        }
    }
    if samples.len() == 1 {
        write!(out, "h0")?; // Round caps make a lone sample visible.
    }
    writeln!(out, "\"/>")
}

#[cfg(test)]
mod tests {
    use super::*;
    use roxmltree::Document;

    const PROBE: Impulse = Impulse {
        offset_frames: 2,
        amplitude: 0.50000001,
        threshold: 0.125,
        hold_frames: 3,
    };

    fn render(capture: &Capture, samples: &[&[f32]]) -> String {
        let mut bytes = Vec::new();
        write(
            &mut bytes,
            3,
            "A & B <script>\u{1}",
            PROBE,
            capture,
            samples,
        )
        .unwrap();
        String::from_utf8(bytes).unwrap()
    }

    fn path_data<'a>(xml: &'a Document<'_>, class: &str) -> &'a str {
        xml.descendants()
            .find(|n| n.attribute("class") == Some(class))
            .unwrap()
            .attribute("d")
            .unwrap()
    }

    #[test]
    fn default_thresholds_overlay_silence_at_their_true_scale() {
        let probe = Impulse {
            threshold: 0.00001,
            ..PROBE
        };
        let samples = [0., 0., 0.5, 0., 0.];
        let channels = [("mono", Some(samples.as_slice()))];
        let capture = probe.analyze(0..5, 48000, 0, channels.into_iter());
        let mut bytes = Vec::new();
        write(&mut bytes, 1, "Unity", probe, &capture, &[&samples]).unwrap();
        let svg = String::from_utf8(bytes).unwrap();
        let xml = Document::parse(&svg).unwrap();
        let mut paths = xml.descendants().filter(|node| node.has_tag_name("path"));
        paths
            .find(|p| p.attribute("class") == Some("waveform"))
            .unwrap();
        let guides = paths.find(|p| p.has_attribute("stroke-dasharray")).unwrap();
        assert_eq!(
            guides.attribute("d"),
            Some("M124 79.9984H844M124 80.0016H844")
        );
        assert!(svg.contains("thresholds overlap at this scale"));
    }

    #[test]
    fn signed_stereo_in_input_time_keeps_coincident_events_distinct() {
        // At 8 kHz each frame is 0.125 ms. The 17 latency frames have
        // already been removed. Only the left response is instantaneous.
        let left = [0., 0., -0.5, 0.25, 0., 0., 0., 0.];
        let right = [0., -0.25, 0., 0., 0., 0., 0.5, 0.];
        let channels = [
            ("left", Some(left.as_slice())),
            ("right", Some(right.as_slice())),
        ];
        let capture = PROBE.analyze(100..108, 8000, 17, channels.into_iter());
        let svg = render(&capture, &[&left, &right]);
        let xml = Document::parse(&svg).unwrap();
        assert!(
            xml.descendants()
                .any(|n| n.text() == Some("A & B <script>"))
        );
        assert!(!svg.contains("thresholds overlap"));
        assert!(svg.contains("Signed taps: purple prompt/early · green return · red ambiguous"));
        assert!(svg.contains("Start frame 100 · observation limit: frame 108 (exclusive) · latency removed: 17 frames"));
        assert!(
            svg.contains("Stimulus at frame 102 · input amplitude +0.5 · dashed: threshold ±0.125")
        );
        assert!(svg.contains(
            "left · First arrival · frame 102 · amplitude -0.5 · delay +0 frames (+0.000 ms)"
        ));
        assert!(
            svg.contains("left · Peak · frame 102 · amplitude -0.5 · delay +0 frames (+0.000 ms)")
        );
        assert!(svg.contains(
            "right · First arrival · frame 101 · amplitude -0.25 · delay -1 frames (-0.125 ms)"
        ));
        assert!(
            svg.contains("right · Peak · frame 106 · amplitude +0.5 · delay +4 frames (+0.500 ms)")
        );

        let paths: Vec<_> = xml
            .descendants()
            .filter(|n| n.attribute("class") == Some("waveform"))
            .map(|n| n.attribute("d").unwrap())
            .collect();
        assert_eq!(paths.len(), 2);
        assert!(paths[0].contains("L304.0000 160.00L394.0000 40.00"));
        assert!(paths[1].contains("L214.0000 120.00"));
        assert!(paths[1].contains("L664.0000 0.00"));
        assert_eq!(svg.matches("M304.0000 -9V168").count(), 2);
        let coincident: Vec<_> = xml
            .descendants()
            .filter(|n| {
                n.attribute("cx") == Some("304.0000") && n.attribute("cy") == Some("160.00")
            })
            .map(|n| n.attribute("r").unwrap())
            .collect();
        assert_eq!(coincident, ["3", "6"]);
    }

    #[test]
    fn quiet_audio_has_a_trace_but_invalid_audio_does_not() {
        let quiet = [0., -0.0625, 0., 0.0625];
        // An invalid sample elsewhere in the raw render can invalidate
        // even a finite measurement window.
        let channels = [("left", Some(quiet.as_slice())), ("right", None)];
        let capture = PROBE.analyze(0..4, 8000, 0, channels.into_iter());
        let svg = render(&capture, &[&quiet, &[1.; 4]]);
        let xml = Document::parse(&svg).unwrap();
        assert!(svg.contains("No detection (below threshold)"));
        assert!(svg.contains("Invalid audio"));
        assert!(!xml.descendants().any(|n| n.has_tag_name("circle")));
        let mut paths = xml
            .descendants()
            .filter(|n| n.attribute("class") == Some("waveform"));
        let path = paths.next().unwrap();
        assert_eq!(
            path.parent().unwrap().attribute("data-channel"),
            Some("left")
        );
        assert_eq!(
            path.attribute("d"),
            Some("M124.0000 80.00L304.0000 120.00L484.0000 80.00L664.0000 40.00")
        );
        assert!(paths.next().is_none());
    }

    #[test]
    fn dense_taps_keep_both_extrema_and_anchor_single_polarities_at_zero() {
        // At 8 kHz, ten frames between peaks leaves nine quiet frames.
        // Pack four distinct taps into each of the first 200 pixels.
        let mut samples = vec![0.; 40 * WIDTH];
        for pixel in samples.chunks_mut(40).take(200) {
            pixel[2] = 0.25;
            pixel[12] = -0.5;
            pixel[22] = 1.;
            pixel[32] = -0.25;
        }
        samples[718 * 40] = 0.5;
        samples[719 * 40] = -0.25;
        let channels = [("mono", Some(samples.as_slice()))];
        let capture = PROBE.analyze(100..100 + samples.len(), 8000, 0, channels.into_iter());
        let echoes = capture.outputs[0].echoes.as_ref().unwrap();
        assert_eq!(echoes.events.len(), 802);
        let svg = render(&capture, &[&samples]);
        let xml = Document::parse(&svg).unwrap();
        let stems = path_data(&xml, "tap");
        assert_eq!(stems.matches('M').count(), 202);
        assert_eq!(stems.matches(" 0.00V120.00").count(), 200);
        assert!(stems.ends_with("M842.5 40.00V80.00M843.5 80.00V100.00"));
        assert!(svg.contains("strongest tap of each polarity per pixel"));
        assert!(!svg.contains("green return"));
    }

    #[test]
    fn full_budget_bounds_the_path_without_losing_or_reordering_spikes() {
        let mut samples = vec![0.; 2_880_000];
        for (i, chunk) in samples.chunks_mut(4000).enumerate() {
            let sign = if i % 2 == 0 { 1. } else { -1. };
            chunk[1000] = sign;
            chunk[3000] = -sign;
        }
        let channels = [("mono", Some(samples.as_slice()))];
        let capture = PROBE.analyze(0..samples.len(), 48000, 0, channels.into_iter());
        let svg = render(&capture, &[&samples]);
        let xml = Document::parse(&svg).unwrap();
        let d = path_data(&xml, "waveform");
        let stems = path_data(&xml, "tap");
        assert_eq!(stems.matches('M').count(), WIDTH);
        assert!(stems.len() <= 20 * WIDTH);
        assert!(svg.len() - stems.len() < 50_000);
        assert_eq!(d.matches('L').count() + 1, 4 * WIDTH);
        assert!(d.contains("L124.2500 0.00L124.7500 160.00"));
        assert!(d.contains("L125.2500 160.00L125.7500 0.00"));
    }
}
