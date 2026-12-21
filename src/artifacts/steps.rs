//! Visit order, not sorted Hz: the same sine can follow different histories.
use super::plot::{Scale, header};
use crate::probe::Report;
use crate::steps::Capture;
use std::io::{self, Write};

pub(super) fn write(
    out: &mut impl Write,
    case: usize,
    report: &Report,
    capture: &Capture,
) -> io::Result<()> {
    let plan = report.plan.steps_plan().expect("steps plot");
    let channels = report.plan.settings.layout.channels();
    let rows = &capture.rows;
    header(
        out,
        case,
        report,
        "Continuous stepped tones",
        &format!("{} dBFS peak", plan.level_dbfs_peak),
        142 + channels.len() * 250,
    )?;
    writeln!(
        out,
        r##"<text x="28" y="106">Step · frequency (Hz) · discard {} frames per step · <tspan fill="#145d94">● total RMS</tspan> · <tspan fill="#ac4126">○ fundamental</tspan> · gaps: unavailable</text>"##,
        plan.discard_frames
    )?;
    let mut scale = Scale { low: -1., high: 1. };
    for reading in rows.iter().flat_map(|r| &r.outputs) {
        for db in [reading.rms_gain_db, reading.fundamental_gain_db]
            .into_iter()
            .flatten()
        {
            scale.low = scale.low.min(db);
            scale.high = scale.high.max(db);
        }
    }
    let stride = rows.len().div_ceil(7);
    let radius = (300. / rows.len() as f64).min(6.);
    for (ch, name) in channels.iter().enumerate() {
        writeln!(
            out,
            r#"<g data-channel="{name}" transform="translate(0 {})"><text x="28" y="-20">{name} · gain (dB)</text>"#,
            156 + ch * 250
        )?;
        scale.ticks(out)?;
        for row in rows {
            let x = 92. + 752. * (row.step as f64 - 0.5) / rows.len() as f64;
            let hz = row.frequency_hz;
            let step = row.step;
            if (step - 1) % stride == 0 {
                writeln!(
                    out,
                    r#"<text text-anchor="middle" x="{x}" y="198">{step} · {hz:.1}</text>"#
                )?;
            }
            let reading = &row.outputs[ch];
            for (kind, db, r, style) in [
                (
                    "RMS",
                    reading.rms_gain_db,
                    radius * 0.58,
                    r##"fill="#145d94""##,
                ),
                (
                    "fundamental",
                    reading.fundamental_gain_db,
                    radius,
                    r##"fill="none" stroke="#ac4126""##,
                ),
            ] {
                if let Some(db) = db {
                    writeln!(
                        out,
                        r#"<circle data-step="{step}" data-start="{}" data-gain-db="{db}" cx="{x}" cy="{}" r="{r}" {style}><title>{name} · {step} · {hz} Hz · {kind} {db:+.4} dB</title></circle>"#,
                        row.measurement.start,
                        scale.y(db)
                    )?;
                }
            }
        }
        writeln!(out, "</g>")?;
    }
    writeln!(out, "</svg>")
}
