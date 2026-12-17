//! One panel per trace, with a common frequency axis and one scale per unit.
//! Draw each reading independently: a phase bin need not have a derivative.

use super::plot::{Scale, label, x_tick};
use crate::spectrum::{Grid, ResponseBin, Spectrum};
use std::io::{self, Write};
use std::iter::once;

pub(super) const PANEL_HEIGHT: usize = 242;
const RESPONSE_LEGEND: usize = 69;

// Share a scale across channels, not across units. Leave room on both sides
// even for a single level, without anchoring quiet traces to 0 dB.
fn db_scale(levels: impl Iterator<Item = f64>) -> Option<Scale> {
    let mut levels = levels.filter(|v| v.is_finite());
    let first = levels.next()?;
    let (low, high) = levels.fold((first, first), |(lo, hi), v| (lo.min(v), hi.max(v)));
    Some(Scale {
        low: low.floor() - 2.,
        high: high.ceil() + 2.,
    })
}

// Center signed readings on zero. Keep the four tick intervals distinct
// at two decimal places, even for a unity response.
fn timing_scale(levels: impl Iterator<Item = f64>) -> Scale {
    let limit = levels
        .filter(|v| v.is_finite())
        .map(f64::abs)
        .fold(0.02, f64::max);
    Scale {
        low: -limit,
        high: limit,
    }
}

pub(super) fn write(
    out: &mut impl Write,
    case: usize,
    plugin: &str,
    grid: &Grid,
    spectrum: &Spectrum,
) -> io::Result<()> {
    let channels = spectrum.outputs.len();
    let mut height = 128 + PANEL_HEIGHT * (1 + channels);
    if spectrum.estimator.is_some() {
        height += RESPONSE_LEGEND + PANEL_HEIGHT * 4 * channels;
    }
    let name = label(plugin);
    writeln!(
        out,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 900 {height}" font-family="system-ui, sans-serif" font-size="14" fill="#19334b">
<title>Spectrum · case {case} · {name}</title>
<rect width="100%" height="100%" fill="white"/>
<text x="28" y="32" font-size="20" font-weight="bold">Spectrum · case {case} · {name}</text>
<text x="28" y="58">FFT length {} · {:?} window · {:.4} Hz/bin · {} segments · frames [{}, {})</text>
<text x="28" y="81">Power density (dBFS/Hz) · gaps: no finite level · dots: isolated bins</text>"##,
        grid.fft_length,
        grid.window,
        grid.bin_spacing_hz,
        grid.segments,
        grid.frames.start,
        grid.frames.end
    )?;

    let mut panels = Panels::new(out, 126, grid.band_hz);
    if let [bin] = spectrum.input.bins.as_slice() {
        panels.ticks = vec![bin.frequency_hz];
    }
    let densities = once(("input", Some(&spectrum.input))).chain(
        spectrum
            .outputs
            .iter()
            .map(|output| (output.channel, output.spectrum.as_ref())),
    );
    let density_scale = db_scale(
        densities
            .clone()
            .filter_map(|(_, t)| t)
            .flat_map(|t| &t.bins)
            .filter_map(|b| b.density_dbfs_per_hz),
    );
    for (i, (channel, trace)) in densities.enumerate() {
        let rms = trace.and_then(|t| t.band_rms_dbfs);
        panels.draw(
            channel,
            if i == 0 {
                Series::Input(rms)
            } else {
                Series::Output(rms)
            },
            density_scale.as_ref(),
            trace
                .into_iter()
                .flat_map(|t| &t.bins)
                .map(|b| (b.bin, b.frequency_hz, b.density_dbfs_per_hz)),
            if trace.is_some() {
                "Zero band power"
            } else {
                "Spectrum unavailable (invalid output)"
            },
        )?;
    }

    if let Some(estimator) = &spectrum.estimator {
        writeln!(
            panels.out,
            r#"<text x="28" y="{}">H1 · minimum {} segments · input floor {} dBFS/Hz · gaps: unavailable</text>
<text x="28" y="{}">Dashed line: coherence threshold {} · delay needs ≥ {:.8} across three bins</text>
<text x="28" y="{}">Phase and group delay · declared latency removed: {} frames (once)</text>"#,
            panels.top - 16,
            estimator.min_segments,
            estimator.floor_dbfs_per_hz,
            panels.top + 7,
            estimator.min_coherence,
            estimator.min_delay_coherence,
            panels.top + 30,
            estimator.phase.latency_removed_frames,
        )?;
        panels.top += RESPONSE_LEGEND;
        let responses = spectrum
            .outputs
            .iter()
            .map(|o| (o.channel, o.response.as_deref().unwrap_or_default()));
        let gain_scale = db_scale(
            responses
                .clone()
                .flat_map(|(_, bins)| bins)
                .filter_map(|b| b.gain_db),
        );
        let coherence_scale = Scale { low: 0., high: 1. };
        for (channel, bins) in responses.clone() {
            panels.draw(
                channel,
                Series::Gain,
                gain_scale.as_ref(),
                bins.iter().map(|b| (b.bin, b.frequency_hz, b.gain_db)),
                "H1 gain unavailable",
            )?;
            panels.draw(
                channel,
                Series::Coherence(estimator.min_coherence),
                Some(&coherence_scale),
                bins.iter().map(|b| (b.bin, b.frequency_hz, b.coherence)),
                "Coherence unavailable",
            )?;
        }
        panels.timing(responses)?;
    }
    panels.finish(height)
}

enum Series {
    Input(Option<f64>),
    Output(Option<f64>),
    Gain,
    Coherence(f64),
    Phase,
    GroupDelay,
}

pub(super) struct Panels<'a, W> {
    out: &'a mut W,
    top: usize,
    band: [f64; 2],
    ticks: Vec<f64>,
}

impl<'a, W: Write> Panels<'a, W> {
    pub(super) fn new(out: &'a mut W, top: usize, band: [f64; 2]) -> Self {
        let [start, end] = band;
        let ticks = (0..=4)
            .map(|i| start + (end - start) * f64::from(i) / 4.)
            .collect();
        Self {
            out,
            top,
            band,
            ticks,
        }
    }

    pub(super) fn timing<'b>(
        &mut self,
        outputs: impl Iterator<Item = (&'b str, &'b [ResponseBin])> + Clone,
    ) -> io::Result<()> {
        let bins = outputs.clone().flat_map(|(_, bins)| bins);
        let phase = |b: &ResponseBin| b.timing.phase_rad;
        let delay_ms = |b: &ResponseBin| b.timing.group_delay_seconds.map(|s| s * 1000.);
        let phase_scale = timing_scale(bins.clone().filter_map(phase));
        let delay_scale = timing_scale(bins.filter_map(delay_ms));
        for (channel, bins) in outputs {
            self.draw(
                channel,
                Series::Phase,
                Some(&phase_scale),
                bins.iter().map(|b| (b.bin, b.frequency_hz, phase(b))),
                "Phase unavailable",
            )?;
            self.draw(
                channel,
                Series::GroupDelay,
                Some(&delay_scale),
                bins.iter().map(|b| (b.bin, b.frequency_hz, delay_ms(b))),
                "Group delay unavailable",
            )?;
        }
        Ok(())
    }

    pub(super) fn finish(self, height: usize) -> io::Result<()> {
        writeln!(
            self.out,
            r#"<text x="468" y="{}" text-anchor="middle">Frequency (Hz)</text></svg>"#,
            height - 16
        )
    }

    fn draw(
        &mut self,
        channel: &str,
        series: Series,
        scale: Option<&Scale>,
        bins: impl Iterator<Item = (usize, f64, Option<f64>)>,
        empty: &str,
    ) -> io::Result<()> {
        let out = &mut self.out;
        let top = self.top;
        self.top += PANEL_HEIGHT;
        let channel = label(channel).replace('"', "&quot;");
        let (title, class, color) = match series {
            Series::Input(_) => ("Input".to_owned(), "density", "#006994"),
            Series::Output(_) => (format!("Output · {channel}"), "density", "#007258"),
            Series::Gain => (format!("H1 gain (dB) · {channel}"), "gain", "#674297"),
            Series::Coherence(_) => (
                format!("Magnitude-squared coherence (unitless) · [0, 1] · {channel}"),
                "coherence",
                "#006994",
            ),
            Series::Phase => (format!("Phase (rad) · {channel}"), "phase", "#674297"),
            Series::GroupDelay => (
                format!("Group delay (ms) · {channel}"),
                "group-delay",
                "#007258",
            ),
        };
        let rms = match series {
            Series::Input(Some(v)) | Series::Output(Some(v)) => format!(" · band RMS {v:.2} dBFS"),
            _ => String::new(),
        };
        writeln!(
            out,
            r#"<g transform="translate(0 {top})" data-channel="{channel}">
<text x="28" y="-16" font-weight="bold" fill="{color}">{title}{rms}</text>"#
        )?;
        let [start, end] = self.band;
        let x = |hz: f64| 92. + 752. * ((hz - start) / (end - start));
        if let Some(scale) = scale {
            scale.ticks(out)?;
        }
        for &hz in &self.ticks {
            x_tick(out, x(hz), hz)?;
        }
        if let (Series::Coherence(threshold), Some(scale)) = (series, scale) {
            writeln!(
                out,
                r##"<path stroke="#876000" stroke-dasharray="6 4" d="M92 {}H844"/>"##,
                scale.y(threshold)
            )?;
        }

        let mut next = None;
        for (bin, hz, level) in bins {
            let (Some(scale), Some(level)) = (scale, level.filter(|v| v.is_finite())) else {
                continue;
            };
            if next.is_none() {
                write!(
                    out,
                    r#"<path class="{class}" fill="none" stroke="{color}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d=""#
                )?;
            }
            let x = x(hz);
            let y = scale.y(level);
            if next == Some(bin) {
                write!(out, "L{x:.2} {y:.2}")?;
            } else {
                // Round caps on a zero-length segment also show a lone peak.
                write!(out, "M{x:.2} {y:.2}h0")?;
            }
            next = Some(bin + 1);
        }
        if next.is_some() {
            writeln!(out, "\"/>")?;
        } else {
            writeln!(
                out,
                r#"<text x="468" y="86" text-anchor="middle">{empty}</text>"#
            )?;
        }
        writeln!(out, "</g>")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spectrum::{Options, Window};
    use roxmltree::Document;

    fn grid(fft_length: usize, frames: usize) -> Grid {
        Options {
            fft_length,
            window: Window::Rectangular,
            overlap_frames: 0,
            band_from_hz: 0.,
            band_to_hz: None,
        }
        .grid(8000, 0..frames)
        .unwrap()
    }

    fn render(grid: &Grid, spectrum: &Spectrum) -> String {
        let mut bytes = Vec::new();
        write(&mut bytes, 3, "A & B <script>\u{1}", grid, spectrum).unwrap();
        String::from_utf8(bytes).unwrap()
    }

    fn svg(input: &[f32]) -> String {
        let grid = grid(input.len(), input.len());
        let spectrum = grid.analyze(
            input,
            [("left", Some(input)), ("right", None)].into_iter(),
            None,
            0,
        );
        render(&grid, &spectrum)
    }

    #[test]
    fn identical_quiet_traces_keep_both_isolated_peaks() {
        // DC and Nyquist each have power (1e-12 / 2)² in a 2000 Hz bin:
        // −279.03 dBFS/Hz, with zero power in the intervening bin.
        let svg = svg(&[1e-12, 0., 1e-12, 0.]);
        let xml = Document::parse(&svg).unwrap();
        assert!(!svg.contains("Phase") && !svg.contains("Group delay"));
        assert!(
            xml.descendants()
                .any(|n| n.text() == Some("Spectrum · case 3 · A & B <script>"))
        );
        let paths: Vec<_> = xml
            .descendants()
            .filter(|n| n.attribute("class") == Some("density"))
            .collect();
        assert_eq!(paths.len(), 2);
        assert_eq!(xml.descendants().filter(|n| n.has_tag_name("g")).count(), 3);
        assert_eq!(paths[0].attribute("d"), paths[1].attribute("d"));
        for (path, channel) in paths.iter().zip(["input", "left"]) {
            let panel = path.parent().unwrap();
            assert_eq!(panel.attribute("data-channel"), Some(channel));
            let d = path.attribute("d").unwrap();
            assert_eq!(d.matches("h0").count(), 2);
            assert!(!d.contains('L'));
            let mut ticks = panel
                .children()
                .filter(|n| n.attribute("text-anchor") == Some("end"))
                .map(|n| n.text().unwrap().parse::<f64>().unwrap());
            let high = ticks.next().unwrap();
            let low = ticks.next_back().unwrap();
            assert!(low < -279.03 && -279.03 < high && high - low < 10.);
        }
    }

    #[test]
    fn gain_and_coherence_have_independent_gaps() {
        // Two impulses two samples apart cancel at 2 kHz. Shifting every
        // other output segment by four samples cancels the cross-spectrum
        // at 1 and 3 kHz, leaving unity gain at DC and Nyquist.
        let input = [1., 0., 1., 0., 0., 0., 0., 0.].repeat(4);
        let mut output = input.clone();
        for segment in output.chunks_exact_mut(8).skip(1).step_by(2) {
            segment.rotate_right(4);
        }
        let grid = grid(8, input.len());
        let muted = vec![0.; input.len()];
        let spectrum = grid.analyze(
            &input,
            [
                ("left", Some(output.as_slice())),
                ("right", Some(muted.as_slice())),
            ]
            .into_iter(),
            Some(grid.band_hz),
            0,
        );
        let svg = render(&grid, &spectrum);
        let xml = Document::parse(&svg).unwrap();
        assert!(svg.contains("H1 gain unavailable"));
        assert!(svg.contains("Coherence unavailable"));
        let path = |class| {
            let mut paths = xml
                .descendants()
                .filter(|n| n.attribute("class") == Some(class));
            let node = paths.next().unwrap();
            assert!(paths.next().is_none(), "muted channel must have no {class}");
            assert_eq!(
                node.parent().unwrap().attribute("data-channel"),
                Some("left")
            );
            node.attribute("d").unwrap()
        };
        assert_eq!(path("gain"), "M92.00 86.00h0M844.00 86.00h0");
        assert_eq!(
            path("coherence"),
            "M92.00 0.00h0L280.00 172.00M656.00 172.00h0L844.00 0.00"
        );
    }

    #[test]
    fn phase_and_group_delay_break_at_their_own_gaps() {
        // At 8 kHz these impulses cancel at 2 kHz. Delaying both by two
        // frames gives −π/4 per 500 Hz bin and 0.25 ms group delay, except
        // at the edges of each run where the derivative is unavailable.
        let mut segment = [0.; 16];
        segment[0] = 1.;
        segment[2] = 1.;
        let input = segment.repeat(4);
        segment.rotate_right(2);
        let output = segment.repeat(4);
        let grid = grid(16, input.len());
        let spectrum = grid.analyze(
            &input,
            [("mono", Some(output.as_slice()))].into_iter(),
            Some(grid.band_hz),
            37,
        );
        let svg = render(&grid, &spectrum);
        assert!(svg.contains("declared latency removed: 37 frames (once)"));
        let xml = Document::parse(&svg).unwrap();
        let path = |class| {
            xml.descendants()
                .find(|n| n.attribute("class") == Some(class))
                .unwrap()
        };
        assert_eq!(
            path("phase").attribute("d"),
            Some(concat!(
                "M92.00 86.00h0L186.00 114.67L280.00 143.33L374.00 172.00",
                "M562.00 0.00h0L656.00 28.67L750.00 57.33L844.00 86.00"
            ))
        );
        let delay = path("group-delay");
        assert_eq!(
            delay.attribute("d"),
            Some("M186.00 0.00h0L280.00 0.00M656.00 0.00h0L750.00 0.00")
        );
        assert!(
            delay
                .parent()
                .unwrap()
                .children()
                .any(|n| n.text() == Some("0.25"))
        );
    }

    #[test]
    fn silence_is_distinct_from_an_invalid_output() {
        let svg = svg(&[0.; 4]);
        let xml = Document::parse(&svg).unwrap();
        assert!(
            !xml.descendants()
                .any(|n| n.attribute("class") == Some("density"))
        );
        assert_eq!(svg.matches("Zero band power").count(), 2);
        assert!(svg.contains("Spectrum unavailable (invalid output)"));
    }
}
