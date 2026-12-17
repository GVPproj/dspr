//! One spectrum per drive and channel. Only absolute peak levels share an
//! axis; dBc and the two ratios depend on that panel's output fundamental.

use super::plot::{self, Point};
use crate::distortion::Output;
use crate::probe::Report;
use crate::suite::{Check, Expected, Metric};
use std::io::{self, Write};
use std::iter::once;

const TOP: usize = 168;
const ROW: usize = 24;

fn output<'a>(point: &'a Point<'_>, channel: &str) -> Option<&'a Output> {
    let Point::Measured { tone, .. } = point else {
        return None;
    };
    if tone.rejection.is_some() {
        return None;
    }
    tone.analysis
        .as_ref()?
        .distortion
        .as_ref()?
        .iter()
        .find(|o| o.channel == channel && !o.harmonics.is_empty())
}

pub(super) fn write(
    out: &mut impl Write,
    case: usize,
    first: &Report,
    points: &[Point<'_>],
) -> io::Result<()> {
    let plan = first.plan.distortion.as_ref().expect("distortion plan");
    let channels = first.plan.settings.layout.channels();
    let (hz, _) = points[0].stimulus();
    let [lo, hi] = plan.grid.band_hz.map(number);
    let floor = plan.floor_dbfs_peak;
    let mut peak = 0_f64;
    let mut rows = 0;
    for point in points {
        rows += point.checks().iter().filter_map(Check::distortion).count();
        for &channel in channels {
            rows += 2; // Caption and space before the next drive.
            if let Some(o) = output(point, channel) {
                rows += 2 + o.harmonics.len(); // Axis and H1 precede the harmonics.
                peak = o
                    .harmonics
                    .iter()
                    .filter_map(|h| h.dbfs_peak)
                    .chain(o.fundamental_dbfs_peak)
                    .fold(peak, f64::max);
            }
        }
    }
    let step = ((peak - floor) / 4.).ceil();
    plot::header(
        out,
        case,
        first,
        "Distortion",
        &format!("{hz} Hz"),
        TOP + rows * ROW,
    )?;
    writeln!(
        out,
        r#"<text x="28" y="105">{:?} FFT · {} frames · band {lo}–{hi} Hz · H2–H{} (max H{}) · floor {floor} dBFS peak</text>
<text x="28" y="129">Bars: dBFS peak · reference for dBc, THD and THD+N: output fundamental (H1) · gaps: unavailable</text>"#,
        plan.grid.window, plan.grid.fft_length, plan.last_order, plan.max_order
    )?;

    let mut drives: Vec<_> = points.iter().enumerate().collect();
    drives.sort_by(|(_, a), (_, b)| a.stimulus().1.total_cmp(&b.stimulus().1));
    let mut top = TOP;
    for (i, point) in drives {
        let index = i + 1;
        let drive = point.stimulus().1;
        for &channel in channels {
            writeln!(
                out,
                r##"<g transform="translate(0 {top})" data-point-index="{index}" data-channel="{channel}" data-level-dbfs-peak="{drive}">
<path stroke="#d3dee7" d="M28 -21H872"/>
<text x="28" y="0" font-weight="bold">#{index} · {channel} · drive {} dBFS peak</text>"##,
                number(drive)
            )?;
            let mut y = ROW;
            if let Some(o) = output(point, channel) {
                spectrum(out, o, hz, floor, step)?;
                y += (2 + o.harmonics.len()) * ROW;
            } else {
                writeln!(
                    out,
                    r#"<text x="872" y="0" text-anchor="end">Unavailable</text>"#
                )?;
            }
            let end = checks(out, point.checks(), channel, y)?;
            writeln!(out, "</g>")?;
            top += end + ROW;
        }
    }
    writeln!(out, "</svg>")
}

// A single order may have both absolute and relative limits. Give every
// check its own labelled row rather than projecting it onto the peak axis.
fn checks(
    out: &mut impl Write,
    checks: &[Check],
    channel: &str,
    mut y: usize,
) -> io::Result<usize> {
    for check in checks
        .iter()
        .filter_map(Check::distortion)
        .filter(|c| c.channel == channel)
    {
        let metric = check.metric;
        let (status, color) = match check.actual {
            None => ("unavailable", "#876000"),
            Some(_) if check.passed => ("pass", "#007258"),
            Some(_) => ("fail", "#b42318"),
        };
        write!(
            out,
            r#"<text x="28" y="{y}" fill="{color}" data-status="{status}" data-metric="{metric}""#
        )?;
        if let Some(order) = check.order {
            write!(out, r#" data-order="{order}""#)?;
        }
        if let Some(value) = check.actual {
            write!(out, r#" data-actual="{value}""#)?;
        }
        plot::expected_attributes(out, check.expected)?;
        let subject = match (metric, check.order) {
            (Metric::HarmonicDbfsPeak, Some(n)) => format!("H{n} (dBFS peak)"),
            (Metric::HarmonicDbc, Some(n)) => format!("H{n} (dBc)"),
            (Metric::ThdPercent, None) => "THD (%)".into(),
            (Metric::ThdnPercent, None) => "THD+N (%)".into(),
            _ => unreachable!("distortion metric"),
        };
        let actual = check
            .actual
            .map_or_else(|| "unavailable".to_owned(), number);
        let detail = format!(
            "{subject} · actual {actual} · expected {}",
            limits(check.expected)
        );
        let size = if detail.len() > 90 { 12 } else { 14 };
        writeln!(
            out,
            r#" font-size="{size}"><tspan font-weight="bold">{}</tspan> · {detail}</text>"#,
            status.to_uppercase()
        )?;
        y += ROW;
    }
    Ok(y)
}

// Keep extreme limits and very small percentages legible without rounding a
// failing value onto its limit. The SVG attributes retain the report values.
fn number(v: f64) -> String {
    if v == 0. || (0.0001..1e6).contains(&v.abs()) {
        v.to_string()
    } else {
        format!("{v:e}")
    }
}

fn limits(expected: Expected) -> String {
    match expected {
        Expected::Target { target, tolerance } => {
            format!("{} ± {}", number(target), number(tolerance))
        }
        Expected::Bounds {
            min: Some(lo),
            max: Some(hi),
        } => format!("min {}, max {}", number(lo), number(hi)),
        Expected::Bounds { min: Some(lo), .. } => format!("min {}", number(lo)),
        Expected::Bounds { max: Some(hi), .. } => format!("max {}", number(hi)),
        _ => unreachable!("at least one bound"),
    }
}

fn spectrum(out: &mut impl Write, o: &Output, hz: f64, floor: f64, step: f64) -> io::Result<()> {
    let percent = |value: Option<f64>| match value {
        None => "unavailable".to_owned(),
        Some(v) if (0.001..1e6).contains(&v) => format!("{v:.4}%"),
        Some(v) => format!("{v:.4e}%"),
    };
    writeln!(
        out,
        r#"<text x="872" y="0" text-anchor="end">THD {} · THD+N {}</text>
<text x="28" y="24">Order</text><text x="146" y="24" text-anchor="end">Hz</text>
<text x="770" y="24" text-anchor="end">dBFS peak</text><text x="872" y="24" text-anchor="end">dBc</text>"#,
        percent(o.thd_percent),
        percent(o.thdn_percent)
    )?;
    let bottom = (2 + o.harmonics.len()) * ROW + 5;
    for tick in 0..=4 {
        let x = 190 + 120 * tick;
        let level = floor + step * f64::from(tick);
        writeln!(
            out,
            r##"<path stroke="#d3dee7" d="M{x} 32V{bottom}"/><text x="{x}" y="24" text-anchor="middle">{level}</text>"##
        )?;
    }
    let fundamental = (1, hz, o.fundamental_dbfs_peak, None);
    let harmonics = o
        .harmonics
        .iter()
        .map(|h| (h.order, h.frequency_hz, h.dbfs_peak, h.dbc));
    for (order, frequency, peak, dbc) in once(fundamental).chain(harmonics) {
        let y = (order + 1) * ROW;
        let db = |v: Option<f64>| v.map_or_else(|| "—".to_owned(), |v| format!("{v:.2}"));
        writeln!(
            out,
            r#"<g transform="translate(0 {y})" data-order="{order}" data-frequency-hz="{frequency}">
<text x="28">H{order}</text><text x="146" text-anchor="end">{frequency:.2}</text>
<text x="770" text-anchor="end">{}</text><text x="872" text-anchor="end">{}</text>"#,
            db(peak),
            if order == 1 && peak.is_some() {
                "ref".into()
            } else {
                db(dbc)
            }
        )?;
        if let Some(level) = peak {
            let x = 190. + 120. * (level - floor) / step;
            let color = if order == 1 { "#674297" } else { "#006994" };
            let relative = dbc.map_or(String::new(), |v| format!(" · {v} dBc"));
            writeln!(
                out,
                r#"<path stroke="{color}" stroke-width="3" d="M190 -5H{x}"/>
<circle cx="{x}" cy="-5" r="5" fill="{color}" data-dbfs-peak="{level}"><title>H{order} · {frequency} Hz · {level} dBFS peak{relative}</title></circle>"#
            )?;
        }
        writeln!(out, "</g>")?;
    }
    Ok(())
}
