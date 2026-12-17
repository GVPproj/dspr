//! Coherent spectra share a peak scale. Locations above the grid are not levels.

use super::plot::{Scale, label, x_tick};
use crate::curve::FLOOR_DBFS_PEAK;
use crate::foldback::{self, Class};
use crate::imd;
use crate::probe::Analysis;
use crate::spectrum::{Grid, Spectrum};
use std::io::{self, Write};
use std::iter::once;

const PANEL: usize = 252;
const ROW: usize = 22;
const WIDTH: usize = 752;

pub(super) fn write(
    out: &mut impl Write,
    case: usize,
    plugin: &str,
    grid: &Grid,
    spectrum: &Spectrum,
    analysis: &Analysis,
) -> io::Result<()> {
    let traces = once(("input", Some(&spectrum.input))).chain(
        spectrum
            .outputs
            .iter()
            .map(|o| (o.channel, o.spectrum.as_ref())),
    );
    let peak = traces
        .clone()
        .filter_map(|(_, t)| t)
        .flat_map(|t| &t.bins)
        .filter_map(|b| b.peak_dbfs)
        .filter(|v| v.is_finite())
        .fold(0., f64::max);
    let axes = Axes {
        nyquist: grid.band_hz[1],
        db: Scale {
            low: FLOOR_DBFS_PEAK,
            high: peak.ceil(),
        },
    };
    let imd = analysis.imd.as_ref();
    let rows: usize = imd
        .into_iter()
        .flat_map(|c| &c.outputs)
        .map(|o| o.products.len())
        .sum();
    let mut top = 146;
    let height = top + PANEL * (1 + spectrum.outputs.len()) + ROW * rows;
    let title = if imd.is_some() { "IMD" } else { "Foldback" };
    let name = label(plugin);
    writeln!(
        out,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 900 {height}" font-family="system-ui, sans-serif" font-size="14" fill="#19334b">
<title>{title} spectrum · case {case} · {name}</title>
<rect width="100%" height="100%" fill="white"/>
<text x="28" y="32" font-size="20" font-weight="bold">{title} spectrum · case {case} · {name}</text>
<text x="28" y="58">FFT length {} · {:?} window · {:.4} Hz/bin · Magnitude (dBFS peak) · strongest bin per column</text>"##,
        grid.fft_length, grid.window, grid.bin_spacing_hz
    )?;
    if let Some(capture) = imd {
        let source = match capture.reference {
            "output_b" => "SMPTE · A = 60 Hz · B = 7000 Hz · dBc reference: output B",
            "rss_output_a_b" => {
                "CCIF · A = 19000 Hz · B = 20000 Hz · dBc reference: RSS of output A and B"
            }
            _ => unreachable!("IMD reference"),
        };
        let (_, color, shape) = symbol(Class::Source);
        writeln!(
            out,
            r#"<path fill="{color}" d="M34 77{shape}"/><text x="46" y="82">{source} · Guides: product locations</text>"#
        )?;
    } else {
        legend(out)?;
    }

    for (i, (channel, trace)) in traces.enumerate() {
        let reading = imd.and_then(|c| c.outputs.iter().find(|o| o.channel == channel));
        let extra = reading.map_or(0, |o| ROW * o.products.len());
        top += extra;
        let name = label(channel).replace('"', "&quot;");
        let (caption, color) = if i == 0 {
            ("Input".to_owned(), "#006994")
        } else {
            (format!("Output · {name}"), "#007258")
        };
        writeln!(
            out,
            r#"<g transform="translate(0 {top})" data-channel="{name}">
<text x="28" y="-{}" font-weight="bold" fill="{color}">{caption}</text>"#,
            32 + extra
        )?;
        axes.db.ticks(out)?;
        for tick in 0..=4 {
            let hz = axes.nyquist * f64::from(tick) / 4.;
            x_tick(out, axes.x(hz), hz)?;
        }
        if let Some(trace) = trace {
            let bins = trace.bins.iter().filter_map(|b| {
                let db = b
                    .peak_dbfs
                    .filter(|&v| v.is_finite() && v >= FLOOR_DBFS_PEAK)?;
                Some((b.frequency_hz, Some(db)))
            });
            if bins.clone().next().is_some() {
                write!(
                    out,
                    r#"<path class="magnitude" stroke="{color}" stroke-width="1.5" stroke-linecap="round" d=""#
                )?;
                axes.columns(out, bins.clone(), "V172")?;
                writeln!(out, "\"/>")?;
            } else {
                writeln!(
                    out,
                    r#"<text x="468" y="86" text-anchor="middle">No bins at or above {FLOOR_DBFS_PEAK} dBFS peak</text>"#
                )?;
            }
            if i == 0 {
                axes.markers(out, Class::Source, bins)?;
            } else if let Some(output) = reading {
                axes.products(out, output)?;
            } else if let Some(output) = analysis
                .foldback
                .as_ref()
                .and_then(|c| c.outputs.iter().find(|o| o.channel == channel))
            {
                axes.foldback(out, output)?;
            }
        } else {
            writeln!(
                out,
                r#"<text x="468" y="86" text-anchor="middle">Spectrum unavailable (invalid output)</text>"#
            )?;
        }
        writeln!(out, "</g>")?;
        top += PANEL;
    }
    writeln!(
        out,
        r#"<text x="468" y="{}" text-anchor="middle">Frequency (Hz)</text></svg>"#,
        height - 20
    )
}

struct Axes {
    nyquist: f64,
    db: Scale,
}

impl Axes {
    fn x(&self, hz: f64) -> f64 {
        92. + WIDTH as f64 * hz / self.nyquist
    }

    // A sawtooth can have as many source lines as bins. Keep the strongest
    // in each column, retaining its exact position. None is a location only.
    fn columns(
        &self,
        out: &mut impl Write,
        points: impl Iterator<Item = (f64, Option<f64>)>,
        shape: &str,
    ) -> io::Result<()> {
        let mut columns = [None; WIDTH + 1];
        for (hz, level) in points {
            let x = self.x(hz);
            let column = &mut columns[(x - 92.).round() as usize];
            if column.is_none_or(|(_, peak)| level > peak) {
                *column = Some((x, level));
            }
        }
        for (x, level) in columns.into_iter().flatten() {
            let y = level.map_or(-13., |v| self.db.y(v));
            write!(out, "M{x:.2} {y:.2}{shape}")?;
        }
        Ok(())
    }

    // Give every product its own row: SMPTE sidebands may be only a pixel apart.
    fn products(&self, out: &mut impl Write, output: &imd::Output) -> io::Result<()> {
        let aggregate = match output.aggregate_percent {
            Some(v) if (0.001..1e6).contains(&v) => format!("{v:.4}%"),
            Some(v) => format!("{v:.4e}%"),
            None => "unavailable".into(),
        };
        let mut offset = ROW * output.products.len();
        writeln!(
            out,
            r#"<text x="872" y="-{}" text-anchor="end">Reference: {} dBFS peak · {} · Aggregate: {aggregate}</text>"#,
            offset + 32,
            db(output.reference_dbfs_peak),
            output.reference_status
        )?;
        for p in &output.products {
            offset -= ROW;
            let y = offset + 17;
            let x = self.x(p.frequency_hz);
            let (anchor, dx) = if x < 468. {
                ("start", 10.)
            } else {
                ("end", -10.)
            };
            let color = if p.status == imd::Status::Collision {
                "#b42318"
            } else {
                "#674297"
            };
            writeln!(
                out,
                r#"<g class="product" data-frequency-hz="{}" fill="{color}">
<path stroke="{color}" d="M{x:.2} 0V-{y}"/><circle cx="{x:.2}" cy="-{y}" r="3"/>
<text x="{:.2}" y="-{}" text-anchor="{anchor}" font-size="13" stroke="white" stroke-width="4" paint-order="stroke">{} · {} Hz · {} dBFS peak · {} dBc · {}</text></g>"#,
                p.frequency_hz,
                x + dx,
                y - 5,
                label(p.label),
                p.frequency_hz,
                db(p.dbfs_peak),
                db(p.dbc),
                p.status
            )?;
        }
        Ok(())
    }

    fn markers(
        &self,
        out: &mut impl Write,
        class: Class,
        points: impl Iterator<Item = (f64, Option<f64>)>,
    ) -> io::Result<()> {
        let mut points = points.peekable();
        if points.peek().is_none() {
            return Ok(());
        }
        let (name, color, shape) = symbol(class);
        write!(out, r#"<path data-class="{class:?}" fill="{color}" d=""#)?;
        self.columns(out, points, shape)?;
        writeln!(out, r#""><title>{name}</title></path>"#)
    }

    fn foldback(&self, out: &mut impl Write, output: &foldback::Output) -> io::Result<()> {
        for class in [Class::Unclassified, Class::Source] {
            let points = output
                .lines
                .iter()
                .filter(|l| l.class == class && l.orders.is_empty())
                .map(|l| (l.frequency_hz, l.dbfs_peak));
            self.markers(out, class, points)?;
        }
        // Never thin predicted orders, including those already in the source.
        for line in output.lines.iter().filter(|l| !l.orders.is_empty()) {
            let (name, color, shape) = symbol(line.class);
            let x = self.x(line.frequency_hz);
            let y = line.dbfs_peak.map_or(-13., |v| self.db.y(v));
            write!(
                out,
                r#"<path data-class="{:?}" data-frequency-hz="{}" fill="{color}" stroke="white" d="M{x:.2} {y:.2}{shape}"><title>{name} · {} Hz"#,
                line.class, line.frequency_hz, line.frequency_hz
            )?;
            if let Some(order) = line.source_order {
                write!(out, " · source H{order}")?;
            }
            for &order in &line.orders {
                if Some(order) != line.source_order {
                    write!(out, " · H{order}")?;
                }
            }
            writeln!(
                out,
                " · input {} → output {} dBFS peak</title></path>",
                db(line.input_dbfs_peak),
                db(line.dbfs_peak)
            )?;
        }
        Ok(())
    }
}

fn db(value: Option<f64>) -> String {
    value.map_or_else(|| "—".into(), |v| format!("{v:.2}"))
}

fn symbol(class: Class) -> (&'static str, &'static str, &'static str) {
    match class {
        Class::Source => ("Existing source", "#006994", "m-3 -3h6v6h-6Z"),
        Class::Harmonic => ("Harmonic", "#007258", "m0 -5l5 9h-10Z"),
        Class::PossibleAlias => ("Possible alias", "#674297", "m0 -6l5 6-5 6-5-6Z"),
        Class::Collision => ("Collision", "#b42318", "m-2 -5h4v3h3v4h-3v3h-4v-3h-3v-4h3Z"),
        Class::Unclassified => (
            "Unclassified",
            "#526575",
            "m-2 0a2 2 0 1 0 4 0a2 2 0 1 0-4 0",
        ),
    }
}

fn legend(out: &mut impl Write) -> io::Result<()> {
    for (x, class) in [
        (34, Class::Source),
        (175, Class::Harmonic),
        (289, Class::PossibleAlias),
        (430, Class::Collision),
        (535, Class::Unclassified),
    ] {
        let (name, color, shape) = symbol(class);
        writeln!(
            out,
            r#"<path fill="{color}" d="M{x} 77{shape}"/><text x="{}" y="82">{name}</text>"#,
            x + 12
        )?;
    }
    writeln!(
        out,
        r#"<text x="872" y="82" text-anchor="end">Above grid: location only</text>"#
    )
}
