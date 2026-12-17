//! A map is an ordered list of edits, not a relaxation of the strict ID check.
//! Bind rows to settings from the actual renders, never a separate inspection.

use crate::controls::{Mode, Overrides, Request, mapped_displays};
use crate::host::Diagnostic;
use crate::probe::{EffectiveParameter, editable_controls};
use clap::Args;
use serde::Serialize;

#[derive(Args)]
pub(super) struct Mapping {
    /// Pair CONTROL=TEXT edits (repeatable). Use - opposite a side-only pin.
    ///
    /// Prefix an edit with normalized: for a position in [0,1]. Paired
    /// readbacks must have equivalent displays, not necessarily equal
    /// positions. Cover every editable control exactly once, in edit order.
    /// Replaces --set and --set-normalized.
    #[arg(long = "map", num_args = 2, value_names = ["REFERENCE", "CANDIDATE"])]
    entries: Vec<String>,
}

#[derive(Serialize)]
pub(super) struct Row {
    reference: Option<Endpoint>,
    candidate: Option<Endpoint>,
}

#[derive(Serialize)]
struct Endpoint {
    #[serde(flatten)]
    request: Request,
    // Unresolved entries remain in the report even if setup failed.
    id: Option<u64>,
    units: Option<String>,
}

impl Mapping {
    pub fn prepare(
        mut self,
        probe: Self,
        shared: Overrides,
    ) -> Result<([Vec<Request>; 2], Vec<Row>), Diagnostic> {
        // clap would discard earlier occurrences of a global repeatable flag.
        self.entries.extend(probe.entries);
        if self.entries.is_empty() {
            let edits = shared.requests()?;
            return Ok(([edits.clone(), edits], vec![]));
        }
        if !shared.0.is_empty() {
            return Err(Diagnostic::invalid(
                "invalid_map",
                "cannot combine --map with --set or --set-normalized",
            ));
        }
        let mut rows = Vec::new();
        let mut edits = [Vec::new(), Vec::new()];
        for (i, pair) in self.entries.chunks_exact(2).enumerate() {
            let row = i + 1;
            let mut parse = |side: usize, name: &str| -> Result<Option<Endpoint>, Diagnostic> {
                let text = pair[side].as_str();
                if text == "-" {
                    return Ok(None);
                }
                let (mode, edit) = match text.strip_prefix("normalized:") {
                    Some(edit) => (Mode::Normalized, edit),
                    None => (Mode::Display, text),
                };
                let mut request = Request::parse(mode, edit.into()).map_err(|mut error| {
                    error.message = format!("map row {row} {name}: {}", error.message);
                    error
                })?;
                request.map_row = Some(row);
                edits[side].push(request.clone());
                Ok(Some(Endpoint {
                    request,
                    id: None,
                    units: None,
                }))
            };
            let reference = parse(0, "reference")?;
            let candidate = parse(1, "candidate")?;
            if reference.is_none() && candidate.is_none() {
                return Err(Diagnostic::invalid(
                    "invalid_map",
                    format!("map row {row}: expected at least one CONTROL=VALUE"),
                ));
            }
            rows.push(Row {
                reference,
                candidate,
            });
        }
        Ok((edits, rows))
    }
}

pub(super) fn record(rows: &mut [Row], reference: bool, parameters: &[EffectiveParameter]) {
    for p in parameters {
        let Some(setting) = &p.setting else { continue };
        let Some(index) = setting.original.map_row else {
            continue;
        };
        let row = &mut rows[index - 1];
        let endpoint = if reference {
            &mut row.reference
        } else {
            &mut row.candidate
        };
        if let Some(endpoint) = endpoint {
            endpoint.id = Some(p.id);
            endpoint.units.clone_from(&setting.units);
        }
    }
}

impl Row {
    pub fn describe(&self) -> String {
        let label = |entry: &Endpoint| {
            let id = entry
                .id
                .map_or_else(|| "unresolved".into(), |id| format!("#{id}"));
            let units = entry
                .units
                .as_ref()
                .map_or(String::new(), |u| format!(" [{u}]"));
            let prefix = if entry.request.mode == Mode::Normalized {
                "normalized:"
            } else {
                ""
            };
            format!("{id} {prefix}{}{units}", entry.request.request)
        };
        match (&self.reference, &self.candidate) {
            (Some(a), Some(b)) => format!("reference {} ↔ candidate {}", label(a), label(b)),
            (Some(a), None) => format!("pin reference {}", label(a)),
            (None, Some(b)) => format!("pin candidate {}", label(b)),
            _ => unreachable!(),
        }
    }
}

pub(super) fn verify(
    rows: &[Row],
    reference: &[EffectiveParameter],
    candidate: &[EffectiveParameter],
) -> Result<(), Diagnostic> {
    let mut controls = [editable_controls(reference)?, editable_controls(candidate)?];
    for (i, row) in rows.iter().enumerate() {
        let mismatch = |reason: &str| {
            Diagnostic::invalid(
                "readback_mismatch",
                format!("map row {}: {}: {reason}", i + 1, row.describe()),
            )
        };
        let mut displays = [None, None];
        for (side, entry) in [&row.reference, &row.candidate].into_iter().enumerate() {
            if let Some(entry) = entry {
                let p = entry
                    .id
                    .and_then(|id| controls[side].remove(&id))
                    .ok_or_else(|| mismatch("missing or duplicate editable control"))?;
                displays[side] = p.display.as_deref();
            }
        }
        if let (Some(a), Some(b)) = (&row.reference, &row.candidate)
            && !mapped_displays(
                displays[0],
                a.units.as_deref(),
                displays[1],
                b.units.as_deref(),
            )
        {
            return Err(mismatch(&format!(
                "incompatible displays: {} vs {}",
                displays[0].unwrap_or("unknown"),
                displays[1].unwrap_or("unknown")
            )));
        }
    }
    for (side, remaining) in ["reference", "candidate"].into_iter().zip(controls) {
        if let Some(p) = remaining.values().next() {
            return Err(Diagnostic::invalid(
                "invalid_map",
                format!(
                    "{side}: unaccounted editable control #{} {}; pair or pin it with --map",
                    p.id, p.title
                ),
            ));
        }
    }
    Ok(())
}

#[test]
fn map_selectors_resolve_on_their_own_side_and_keep_row_context() {
    let args = |entries: &[&str]| Mapping {
        entries: entries.iter().map(|&s| s.into()).collect(),
    };
    let ([a, b], _) = args(&["-", "normalized:Trim=1"])
        .prepare(args(&["7=1 kHz", "title:7=1000 Hz"]), Overrides::default())
        .unwrap();
    let controls = [(7, "Frequency"), (20, "7")];
    let err = a[0].select(controls.into_iter()).unwrap_err();
    assert!(err.message.contains("map row 2"));
    assert!(err.message.contains("ambiguous"));
    assert_eq!(b[1].select(controls.into_iter()).unwrap(), 20);
}

#[test]
fn mapped_readbacks_need_equivalent_values_and_units() {
    assert!(mapped_displays(
        Some("1.001"),
        Some("kHz"),
        Some("1001 Hz"),
        None
    ));
    assert!(mapped_displays(
        Some("1000.0 Hz"),
        None,
        Some("1"),
        Some("kHz")
    ));
    assert!(mapped_displays(Some("Fast"), None, Some("Fast"), None));
    assert!(!mapped_displays(
        Some("1"),
        Some("Hz"),
        Some("1"),
        Some("dB")
    ));
    assert!(!mapped_displays(Some("1"), Some("Hz"), Some("1"), None));
    assert!(!mapped_displays(Some("Off"), None, Some("On"), None));
    assert!(!mapped_displays(None, None, None, None));
}
