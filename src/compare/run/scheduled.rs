//! Resolve both sides on the instances that will process audio. Neither
//! helper may start processing until the two complete plans agree.
use super::{Builds, Role, Row, mapping, verify_initial};
use crate::controls::{Readback, Request, same_display};
use crate::host::{self, Diagnostic};
use crate::probe::{self, EffectiveParameter, Plan};
use crate::schedule::{Change, Event, Schedule};
use std::sync::mpsc;

#[derive(clap::Args)]
#[group(skip)]
pub(super) struct Options {
    #[command(flatten)]
    shared: Schedule,
    /// Step an existing --map pair at an input block start (repeatable).
    /// Use CONTROL=TEXT or normalized:CONTROL=VALUE on each side. Pins stay fixed.
    #[arg(long, num_args = 3, value_names = ["FRAME", "REFERENCE", "CANDIDATE"], conflicts_with = "at")]
    map_at: Vec<String>,
}

impl Options {
    pub(super) fn plan(self, plan: &Plan, mapped: bool) -> Result<[Vec<Change>; 2], Diagnostic> {
        let frames = plan.source.as_ref().unwrap().frames;
        let block = plan.settings.block_frames;
        if (mapped && !self.shared.at.is_empty()) || (!mapped && !self.map_at.is_empty()) {
            return Err(Diagnostic::invalid(
                "invalid_schedule",
                "use --at for shared controls or --map-at with --map",
            ));
        }
        if !mapped {
            let changes = self.shared.plan(frames, block)?;
            return Ok([changes.clone(), changes]);
        }
        let side = |index: usize| {
            let at = self
                .map_at
                .chunks_exact(3)
                .flat_map(|row| [row[0].clone(), row[index].clone()])
                .collect();
            Schedule { at }.plan(frames, block)
        };
        Ok([side(1)?, side(2)?])
    }
}

pub(super) type Observation = Result<(probe::Report, Option<probe::Audio>), Diagnostic>;

pub(super) fn render(
    builds: &Builds,
    [a, b]: [Plan; 2],
    requests: &[Vec<Request>; 2],
    mut rows: Vec<Row>,
) -> [Observation; 2] {
    // A failed load, resolution or verification drops its channel, waking
    // the peer. Only metadata crosses threads, never a native instance.
    let (loaded, ready) = mpsc::sync_channel(0);
    let (send, receive) = mpsc::sync_channel(0);
    let (allow, wait) = mpsc::sync_channel(0);
    let aborted =
        || Diagnostic::invalid("invalid_schedule", "other side failed schedule preflight");
    std::thread::scope(|scope| {
        let candidate = scope.spawn(move || {
            let check = Box::new(move |parameters: &[EffectiveParameter], events: &[Event]| {
                send.send((parameters.to_vec(), events.to_vec()))
                    .map_err(|_| aborted())?;
                wait.recv().map_err(|_| aborted())
            });
            let raw = host::render(
                &builds.candidate,
                builds.candidate_class_id.as_deref(),
                &b,
                &requests[1],
                None,
                Some((
                    Box::new(move || loaded.send(()).map_err(|_| aborted())),
                    check,
                )),
            )?;
            probe::observe(b, raw)
        });
        let check = Box::new(move |parameters: &[EffectiveParameter], events: &[Event]| {
            let (other, changes) = receive.recv().map_err(|_| aborted())?;
            mapping::record(&mut rows, Role::Reference, parameters);
            mapping::record(&mut rows, Role::Candidate, &other);
            verify_initial(&rows, parameters, &other)?;
            verify(&rows, events, &changes, Phase::Planned)?;
            allow.send(()).map_err(|_| aborted())
        });
        let reference = host::render(
            &builds.reference,
            builds.reference_class_id.as_deref(),
            &a,
            &requests[0],
            None,
            Some((Box::new(move || ready.recv().map_err(|_| aborted())), check)),
        )
        .and_then(|raw| probe::observe(a, raw));
        [reference, candidate.join().unwrap()]
    })
}

#[derive(Clone, Copy)]
pub(super) enum Phase {
    Planned,
    Observed,
}

pub(super) fn verify(
    rows: &[Row],
    a: &[Event],
    b: &[Event],
    phase: Phase,
) -> Result<(), Diagnostic> {
    fn value(e: &Event, phase: Phase) -> (Option<f64>, Option<&str>) {
        if matches!(phase, Phase::Planned) {
            (
                Some(e.setting.resolved_normalized),
                e.resolved_display.as_deref(),
            )
        } else {
            e.readback
                .as_ref()
                .map(|r| (r.effective_normalized, r.display.as_deref()))
                .unwrap_or_default()
        }
    }
    for (left, right) in a.iter().zip(b) {
        let (left_position, left_display) = value(left, phase);
        let (right_position, right_display) = value(right, phase);
        let equal = if rows.is_empty() {
            left.id == right.id
                && left_position == right_position
                && same_display(left_display, right_display)
        } else {
            rows.iter().any(|row| row.pairs(left.id, right.id))
                && Readback {
                    display: left_display,
                    units: left.setting.units.as_deref(),
                }
                .equivalent(Readback {
                    display: right_display,
                    units: right.setting.units.as_deref(),
                })
        };
        if !equal {
            return Err(Diagnostic::invalid(
                match phase {
                    Phase::Planned => "invalid_schedule",
                    Phase::Observed => "readback_mismatch",
                },
                format!(
                    "frame {}: incompatible controls #{} {} ({left_display:?}) and #{} {} ({right_display:?})",
                    left.requested_frame, left.id, left.title, right.id, right.title
                ),
            ));
        }
    }
    Ok(())
}
