//! A map is an ordered list of edits, not a relaxation of the strict ID check.
//! Bind rows to settings from the actual renders, never a separate inspection.

use crate::controls::{Mode, Origin, Overrides, Readback, Request};
use crate::host::Diagnostic;
use crate::probe::{EffectiveParameter, editable_controls};
use clap::Args;
use serde::Serialize;

#[derive(Clone, Copy)]
pub(super) enum Role {
    Reference,
    Candidate,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Self::Reference => "reference",
            Self::Candidate => "candidate",
        }
    }

    /// Artifact indices are one-based, unlike the per-side request lists.
    pub fn point(self) -> usize {
        self as usize + 1
    }
}

#[derive(Args, Clone, Default)]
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

#[derive(Clone, Serialize)]
pub(super) struct Row {
    reference: Option<Endpoint>,
    candidate: Option<Endpoint>,
}

#[derive(Clone, Serialize)]
struct Endpoint {
    #[serde(flatten)]
    request: Request,
    // Unresolved entries remain in the report even if setup failed.
    id: Option<u64>,
    units: Option<String>,
}

impl Mapping {
    /// Append a grid edit before the probe's fixed rows. Return its one-based row number.
    pub fn push_pair(&mut self, pair: [String; 2]) -> usize {
        self.entries.extend(pair);
        self.entries.len() / 2
    }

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
            let mut parse = |role: Role| -> Result<Option<Endpoint>, Diagnostic> {
                let name = role.name();
                let text = pair[role as usize].as_str();
                if text == "-" {
                    return Ok(None);
                }
                let (mode, edit) = Mode::inline(text);
                let request = Request::parse(mode, edit.into(), Origin::MapRow(row)).map_err(
                    |mut error| {
                        error.message = format!("map row {row} {name}: {}", error.message);
                        error
                    },
                )?;
                edits[role as usize].push(request.clone());
                Ok(Some(Endpoint {
                    request,
                    id: None,
                    units: None,
                }))
            };
            let reference = parse(Role::Reference)?;
            let candidate = parse(Role::Candidate)?;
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

pub(super) fn record(rows: &mut [Row], role: Role, parameters: &[EffectiveParameter]) {
    for p in parameters {
        let Some(setting) = &p.setting else { continue };
        let Origin::MapRow(index) = setting.original.origin else {
            continue;
        };
        let row = &mut rows[index - 1];
        let endpoint = match role {
            Role::Reference => &mut row.reference,
            Role::Candidate => &mut row.candidate,
        };
        if let Some(endpoint) = endpoint {
            endpoint.id = Some(p.id);
            endpoint.units.clone_from(&setting.units);
        }
    }
}

impl Endpoint {
    fn label(&self) -> String {
        let id = self
            .id
            .map_or_else(|| "unresolved".into(), |id| format!("#{id}"));
        let units = self
            .units
            .as_ref()
            .map_or(String::new(), |u| format!(" [{u}]"));
        let prefix = if self.request.mode == Mode::Normalized {
            "normalized:"
        } else {
            ""
        };
        format!("{id} {prefix}{}{units}", self.request.request)
    }
}

impl Row {
    pub fn pairs(&self, reference: u64, candidate: u64) -> bool {
        self.reference.as_ref().and_then(|e| e.id) == Some(reference)
            && self.candidate.as_ref().and_then(|e| e.id) == Some(candidate)
    }

    pub fn describe(&self) -> String {
        match (&self.reference, &self.candidate) {
            (Some(a), Some(b)) => format!("reference {} ↔ candidate {}", a.label(), b.label()),
            (Some(a), None) => format!("pin reference {}", a.label()),
            (None, Some(b)) => format!("pin candidate {}", b.label()),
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
        let mut readings = [Readback::default(); 2];
        for (side, entry) in [&row.reference, &row.candidate].into_iter().enumerate() {
            if let Some(entry) = entry {
                let p = entry
                    .id
                    .and_then(|id| controls[side].remove(&id))
                    .ok_or_else(|| mismatch("missing or duplicate editable control"))?;
                readings[side] = Readback {
                    display: p.display.as_deref(),
                    units: entry.units.as_deref(),
                };
            }
        }
        let [a, b] = readings;
        if row.reference.is_some() && row.candidate.is_some() && !a.equivalent(b) {
            return Err(mismatch(&format!(
                "incompatible displays: {} vs {}",
                a.display.unwrap_or("unknown"),
                b.display.unwrap_or("unknown")
            )));
        }
    }
    for (role, remaining) in [Role::Reference, Role::Candidate].into_iter().zip(controls) {
        let side = role.name();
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
    let label = |text, units| Readback {
        display: Some(text),
        units,
    };
    assert!(label("1.001", Some("kHz")).equivalent(label("1001 Hz", None)));
    assert!(label("1000.0 Hz", None).equivalent(label("1", Some("kHz"))));
    assert!(label("Fast", None).equivalent(label("Fast", None)));
    assert!(label("1E+3", Some("Hz")).equivalent(label("1 kHz", None)));
    assert!(label("1e-3s", None).equivalent(label("0.001", Some("s"))));
    for bare in ["1", "1e3", "1E+3", "1e-3"] {
        assert!(!label(bare, Some("Hz")).equivalent(label(bare, Some("dB"))));
        assert!(!label(bare, Some("Hz")).equivalent(label(bare, None)));
    }
    assert!(!label("Off", None).equivalent(label("On", None)));
    assert!(!Readback::default().equivalent(Readback::default()));
}
