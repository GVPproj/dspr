//! Draw supported observations and competing peaks without connecting gaps.
use super::plot::label;
use crate::{probe::Report, trajectory::Capture};
use std::io::{self, Write};

pub(super) fn write(
    out: &mut impl Write,
    case: usize,
    report: &Report,
    c: &Capture,
) -> io::Result<()> {
    let plan = &report.plan;
    let frames = &plan.measurement;
    let gate = plan.trajectory_plan.unwrap();
    let min = f64::from(gate.min_lag_frames.min(0));
    let max = gate.max_lag_frames as f64;
    let x = |i: usize| 88. + 760. * (i - frames.start) as f64 / frames.len() as f64;
    let y = |d: f64| 390. - 258. * (d - min) / (max - min);
    let name = label(&report.plugin.name);
    writeln!(
        out,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 900 460" font-family="system-ui, sans-serif" font-size="14" fill="#19334b">
<title>Trajectory · case {case} · {name}</title>
<rect width="100%" height="100%" fill="white"/>
<text x="28" y="32" font-size="20" font-weight="bold">Trajectory · {} → {} · {name}</text>
<text x="28" y="58">{} Hz · latency removed: {} frames · window {} · hop {} · {}/{} supported</text>
<text x="28" y="82">Lag (frames) · blue: supported · gray: competing peaks · orange: inferred reset bounds</text>"##,
        c.input,
        c.output,
        plan.settings.sample_rate_hz,
        c.removed_frames,
        c.window_frames,
        c.hop_frames,
        c.supported,
        c.total
    )?;
    if min < 0. {
        writeln!(
            out,
            r##"<text x="28" y="106">Negative leads · positive trails · green: prompt at zero</text>
<path d="M88 {}h760" stroke="#709982"/>"##,
            y(0.)
        )?;
    }
    for i in 0..=4 {
        let delay = min + (max - min) * f64::from(i) / 4.;
        let py = y(delay);
        writeln!(
            out,
            r##"<path d="M88 {py}h760" stroke="#d9e1e9"/><text x="78" y="{py}" text-anchor="end">{delay}</text>"##
        )?;
    }
    for reset in &c.resets {
        let [a, b] = reset.bounds.map(x);
        writeln!(
            out,
            r##"<rect x="{a:.2}" y="132" width="{:.2}" height="258" fill="#f6a23a" opacity="0.4"/>"##,
            (b - a).max(1.)
        )?;
    }
    for row in &c.rows {
        let px = x(row.frame);
        if min < 0. && row.prompt.is_some() {
            writeln!(
                out,
                r##"<circle cx="{px:.2}" cy="{:.2}" r="2" fill="#19704a"><title>Frame {}: prompt</title></circle>"##,
                y(0.),
                row.frame
            )?;
        }
        for p in row.candidates.iter().filter(|p| p.correlation.abs() >= 0.3) {
            let color = if Some(p.lag_frames) == row.lag_frames {
                "#1767a9"
            } else {
                "#939ea7"
            };
            writeln!(
                out,
                r#"<circle cx="{px:.2}" cy="{:.2}" r="2" fill="{color}"><title>Frame {}: {:.2} frames</title></circle>"#,
                y(p.lag_frames),
                row.frame,
                p.lag_frames
            )?;
        }
    }
    writeln!(
        out,
        r#"<text x="88" y="420">{}</text><text x="848" y="420" text-anchor="end">{}</text>
<text x="468" y="440" text-anchor="middle">Input frame</text></svg>"#,
        frames.start, frames.end
    )
}
