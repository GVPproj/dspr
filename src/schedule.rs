//! Discrete control changes in absolute input time.
use crate::controls::{Mode, Origin, Request, Setting};
use crate::host::Diagnostic;
use crate::probe::BoundaryReading;
use serde::Serialize;

#[derive(clap::Args, Default)]
#[group(skip)]
pub(crate) struct Schedule {
    /// Step a control at an absolute input block start, including pre-roll (repeatable).
    /// Use CONTROL=TEXT or normalized:CONTROL=VALUE. Initial edits come first.
    /// Distinct controls at one frame dispatch together in command order.
    #[arg(long, num_args = 2, value_names = ["FRAME", "EDIT"])]
    pub at: Vec<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct Change {
    pub frame: usize,
    pub request: Request,
}

impl Schedule {
    pub fn plan(self, frames: usize, block: u32) -> Result<Vec<Change>, Diagnostic> {
        let mut changes = Vec::new();
        for pair in self.at.chunks_exact(2) {
            let frame = pair[0]
                .parse::<usize>()
                .ok()
                .filter(|&f| f < frames && f.is_multiple_of(block as usize))
                .ok_or_else(|| {
                    Diagnostic::invalid(
                        "invalid_schedule",
                        format!(
                            "{}: expected a multiple of {block} in input frames [0, {frames})",
                            pair[0]
                        ),
                    )
                })?;
            let (mode, edit) = Mode::inline(&pair[1]);
            let request = Request::parse(mode, edit.into(), Origin::Scheduled(frame))?;
            changes.push(Change { frame, request });
        }
        changes.sort_by_key(|c| c.frame);
        // Catch repeated selectors before loading. Distinct selectors can
        // still alias one host ID; the adapter checks IDs after resolution.
        for block in changes.chunk_by(|a, b| a.frame == b.frame) {
            for (i, change) in block.iter().enumerate() {
                if block[..i]
                    .iter()
                    .any(|c| c.request.same_selector(&change.request))
                {
                    return Err(Diagnostic::invalid(
                        "invalid_schedule",
                        format!("{}: duplicate target", change.request.description()),
                    ));
                }
            }
        }
        Ok(changes)
    }
}

/// Dispatch records describe the host, not when the plugin's DSP responded.
#[derive(Clone, Debug, Serialize)]
pub struct Event {
    pub requested_frame: usize,
    pub dispatched_frame: Option<usize>,
    pub id: u64,
    pub title: String,
    pub setting: Setting,
    #[serde(skip)]
    pub resolved_display: Option<String>,
    pub readback: Option<BoundaryReading>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_mismatch: Option<BoundaryReading>,
}

impl Event {
    pub fn observe(&mut self, reading: BoundaryReading, rejection: &mut Option<Diagnostic>) {
        let first = self.readback.get_or_insert_with(|| reading.clone());
        if self.first_mismatch.is_none()
            && (!reading
                .effective_normalized
                .is_some_and(|v| self.setting.matches_readback(v, reading.display.as_deref()))
                || reading.changed_from(first, self.setting.units.as_deref()))
        {
            rejection.get_or_insert_with(|| Diagnostic::invalid("readback_mismatch",
                format!("{}: #{} {} resolved {}, first readback {first}, observed {reading} after {} frames",
                    self.setting.original.description(), self.id, self.title, self.setting.resolved_normalized, reading.processed_frames)));
            self.first_mismatch = Some(reading);
        }
    }
}

pub(crate) fn print(events: &[Event]) {
    for e in events {
        let dispatch = e
            .dispatched_frame
            .map_or_else(|| "not dispatched".into(), |f| format!("dispatched {f}"));
        let reading = e.readback.as_ref().map_or_else(
            || "unavailable".into(),
            |r| format!("{r} after {} frames", r.processed_frames),
        );
        println!(
            "frame {}: #{} {}: {} → {} · {dispatch} · readback {reading}",
            e.requested_frame,
            e.id,
            e.title,
            e.setting.original.request,
            e.setting.resolved_normalized
        );
        if let Some(r) = &e.first_mismatch {
            println!("  mismatch after {} frames: {r}", r.processed_frames);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_order_and_exact_input_boundaries() {
        let plan = |args: &[&str]| {
            Schedule {
                at: args.iter().map(|s| s.to_string()).collect(),
            }
            .plan(129, 64)
        };
        let edits = plan(&[
            "128",
            "Mix=Wet",
            "0",
            "normalized:id:7=0",
            "0",
            "Gain=Unity",
        ])
        .unwrap();
        assert_eq!(
            edits
                .iter()
                .map(|e| (e.frame, e.request.request.as_str()))
                .collect::<Vec<_>>(),
            [(0, "id:7=0"), (0, "Gain=Unity"), (128, "Mix=Wet")]
        );
        let duplicate = plan(&[
            "64",
            "Mix=Wet",
            "64",
            "Gain=Unity",
            "64",
            "normalized:title:Mix=0",
        ]);
        assert_eq!(duplicate.unwrap_err().kind, "invalid_schedule");
        for invalid in ["-1", "0.5", "63", "129", "192"] {
            assert_eq!(
                plan(&[invalid, "Mix=Wet"]).err().unwrap().kind,
                "invalid_schedule"
            );
        }
    }
}
