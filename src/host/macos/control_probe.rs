use super::{
    Edits, HOST_VERSION, apply, diagnostics, inspection, process_blocks, read_boundary,
    read_parameters, with_prepared,
};
use crate::control_probe::Sample;
use crate::controls::{Mode, Request, Resolution};
use crate::host::Diagnostic;
use crate::probe::{BoundaryReading, Plan, analyze_channels};
use plughost::FailureKind;
use std::path::Path;

pub(in crate::host) fn probe_control(
    path: &Path,
    class_id: Option<&str>,
    plan: &Plan,
    request: &Request,
) -> Result<Sample, Diagnostic> {
    with_prepared(path, class_id, plan, None, |chain, plugin| {
        let starting_parameters = read_parameters(chain, &mut Edits::default())?;
        let parameters = chain.parameters(0)?;
        let id = request.select(parameters.iter().map(|(p, _)| (p.id, p.title.as_str())))?;
        let (info, value) = parameters.into_iter().find(|(p, _)| p.id == id).unwrap();
        let control = inspection::parameter(chain, info, value)?;
        let setting = request.resolve_position(
            &control,
            |text| {
                let position = chain.parameter_from_text(0, id, text)?;
                Ok((position, None))
            },
            Resolution::Probe,
        )?;
        let resolved = setting.resolved_normalized;
        let resolved_display = inspection::display(chain, id, resolved)?.0;
        let resolved_plain = match chain.parameter_to_plain(0, id, resolved) {
            Ok(v) => v.is_finite().then_some(v),
            Err(e) if e.kind() == FailureKind::Unsupported => {
                super::super::drain_diagnostics(chain, Some(e.kind()))?;
                None
            }
            Err(e) => return Err(e.into()),
        };
        apply(chain, request, id, resolved)?;
        let latency_frames = chain.latency();
        let initial = read_boundary(chain, id, 0)?;
        let mut first_mismatch = None;
        let mut first_change = None;
        let mut first_unavailable_frame = None;
        let mut observe = |reading: &BoundaryReading| {
            let value = reading.effective_normalized;
            let display = reading.display.as_deref();
            if value.is_none() || (request.mode == Mode::Display && display.is_none()) {
                first_unavailable_frame.get_or_insert(reading.processed_frames);
            }
            let changed = reading.changed_from(&initial, control.units.as_deref());
            if changed && first_change.is_none() {
                first_change = Some(reading.clone());
            }
            if first_mismatch.is_none()
                && (changed || setting.verify(&control, value, display).is_err())
            {
                first_mismatch = Some(reading.clone());
            }
        };
        observe(&initial);
        let mut final_readback = initial.clone();
        let audio = process_blocks(
            chain,
            plan,
            latency_frames,
            &[],
            &mut [],
            |chain, end, _, _| {
                final_readback = read_boundary(chain, id, end)?;
                observe(&final_readback);
                Ok(())
            },
        )?;
        let analysis = analyze_channels(
            plan,
            &audio.input,
            &audio.output,
            latency_frames as usize,
            0,
        )?;
        Ok(Sample {
            host_version: HOST_VERSION,
            plugin,
            latency_frames,
            starting_parameters,
            control,
            setting,
            resolved_display,
            resolved_plain,
            initial,
            first_mismatch,
            first_change,
            first_unavailable_frame,
            final_readback,
            channels: analysis.channels,
            first_non_finite: analysis.first_non_finite,
            diagnostics: diagnostics(chain, None)?,
            same_initial_as: None,
            same_display_as: None,
            linear_reference: None,
            retry: None,
        })
    })
}
