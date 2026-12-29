//! Each tile covers whole pulse windows and FFT bins. Keep both signed extrema
//! (split tile), and a separate missing flag even in partially supported tiles.
use super::{Score, Summary};
use crate::artifacts::Artifacts;
use crate::{motion::Capture, probe::Plan};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{self, Write};

const COLORS: [&str; 9] = [
    "#16466a", "#2273a5", "#6faed1", "#bbdaed", "#f6f5ef", "#ffd1ac", "#f69a64", "#d55425",
    "#912b16",
];

#[derive(Default, Clone, Copy)]
struct Tile {
    negative: f64,
    positive: f64,
    matched: bool,
    gap: bool,
}

impl Tile {
    fn add(&mut self, delta: Option<f64>) {
        if let Some(db) = delta {
            self.matched = true;
            self.negative = self.negative.min(db);
            self.positive = self.positive.max(db);
        } else {
            self.gap = true;
        }
    }
}

impl Summary {
    pub(crate) fn save(&self, artifacts: &mut Artifacts, plan: &Plan, captures: [&Capture; 2]) {
        for score in &self.outputs {
            artifacts.comparison_plot(&format!("compare-motion-{}", score.channel), |out| {
                self.write(out, score, plan, captures)
            });
        }
    }

    fn write(
        &self,
        out: &mut impl Write,
        score: &Score,
        plan: &Plan,
        captures: [&Capture; 2],
    ) -> io::Result<()> {
        let pulses = score.windows.len();
        let bins = self.last_bin + 1 - self.first_bin;
        // Bound memory and SVG path length independently of the scored grid.
        let (width, height) = (pulses.min(512), bins.min(256));
        let mut tiles = vec![Tile::default(); width * height];
        let mut sides = captures.map(|capture| {
            capture
                .output(score.channel)
                .unwrap()
                .rows
                .iter()
                .map(|row| (row.frame, row.gain_db.as_slice()))
                .collect::<BTreeMap<_, _>>()
        });
        let start = plan.measurement.start;
        let span = pulses * self.window_frames;
        // Use the marker's exact coordinate system for both axes. The bin's
        // lower edge and its center may fall in different downsampled tiles.
        let time = |frame: usize| (frame - start) as f64 / span as f64;
        let frequency = |bin: usize| ((bin - self.first_bin) as f64 + 0.5) / bins as f64;
        for window in &score.windows {
            let x = (time(window.frame) * width as f64) as usize;
            let [left, right] = sides
                .each_mut()
                .map(|s| s.remove(&window.frame).unwrap_or_default());
            for bin in self.first_bin..=self.last_bin {
                let y = height - 1 - (frequency(bin) * height as f64) as usize;
                // Non-ok rows have no gains. Validated side arrays include DC.
                let gain =
                    |row: &[Option<f64>]| row.get(bin).copied().flatten().filter(|v| v.is_finite());
                tiles[y * width + x].add(gain(right).zip(gain(left)).map(|(b, a)| b - a));
            }
        }
        let scale = score.errors.as_ref().map_or(1., |e| e.worst_abs_db.max(1.));
        let color = |v: f64| (4. + (v.abs() * 4. / scale).ceil() * v.signum()) as usize;
        let mut paths = [const { String::new() }; 9];
        let mut gaps = String::new();
        for (i, t) in tiles.iter().enumerate() {
            let (x, y) = (2 * (i % width), 2 * (i / width));
            if t.negative < 0. && t.positive > 0. {
                write!(paths[color(t.negative)], "M{x} {y}h2l-2 2z").unwrap();
                write!(paths[color(t.positive)], "M{} {y}v2h-2z", x + 2).unwrap();
            } else if t.matched {
                write!(paths[color(t.negative + t.positive)], "M{x} {y}h2v2h-2z").unwrap();
            }
            if t.gap {
                let size = if t.matched { 1 } else { 2 };
                write!(gaps, "M{x} {y}h{size}v{size}h-{size}z").unwrap();
            }
        }
        let rate = f64::from(plan.settings.sample_rate_hz);
        writeln!(
            out,
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 900 490" font-family="system-ui, sans-serif" font-size="14" fill="#19334b">
<title>Motion spectrum · {} → {} · candidate minus reference</title>
<rect width="900" height="490" fill="white"/>
<text x="24" y="30" font-size="20" font-weight="bold">{} → {} · candidate − reference (dB)</text>
<text x="24" y="64">Hz</text>
<text x="82" y="88" text-anchor="end">{:.1}</text>
<text x="82" y="382" text-anchor="end">{:.1}</text>
<text x="92" y="405">{:.4}</text><text x="468" y="405" text-anchor="middle">Input time (s)</text><text x="844" y="405" text-anchor="end">{:.4}</text>
<g transform="translate(92 82) scale({} {})" shape-rendering="crispEdges">"##,
            self.input,
            score.channel,
            self.input,
            score.channel,
            self.last_bin as f64 * self.bin_hz,
            self.first_bin as f64 * self.bin_hz,
            start as f64 / rate,
            (start + span) as f64 / rate,
            376. / width as f64,
            150. / height as f64
        )?;
        for (fill, path) in COLORS.iter().zip(paths) {
            if !path.is_empty() {
                writeln!(out, r#"<path fill="{fill}" d="{path}"/>"#)?;
            }
        }
        if !gaps.is_empty() {
            writeln!(out, r##"<path class="gap" fill="#444651" d="{gaps}"/>"##)?;
        }
        writeln!(out, "</g>")?;
        for (i, fill) in COLORS.iter().enumerate() {
            writeln!(
                out,
                r#"<rect x="{}" y="50" width="30" height="14" fill="{fill}"/>"#,
                140 + i * 30
            )?;
        }
        writeln!(
            out,
            r##"<text x="132" y="62" text-anchor="end">−{scale:.2}</text><text x="275" y="62" text-anchor="middle">0</text><text x="418" y="62">+{scale:.2} dB</text>
<rect x="536" y="50" width="14" height="14" fill="#444651"/><text x="558" y="62">Gap · split colors show both extrema</text>"##
        )?;
        if let Some(e) = &score.errors {
            let w = &e.worst;
            let x = 92. + 752. * time(w.frame);
            let y = 382. - 300. * frequency(w.bin);
            writeln!(
                out,
                r##"<g class="worst" data-frame="{}" data-bin="{}" transform="translate({x} {y})" fill="none">
<circle r="6" stroke="white" stroke-width="5"/><circle r="6" stroke="#151c29" stroke-width="2"/></g>
<text x="92" y="444">Worst: {:+.6} dB · frame {} · bin {} ({:.3} Hz)</text>"##,
                w.frame, w.bin, w.delta_db, w.frame, w.bin, w.frequency_hz
            )?;
        }
        writeln!(
            out,
            "<text x=\"92\" y=\"468\">{} / {} matched cells</text></svg>",
            score.matched, score.planned
        )
    }
}
