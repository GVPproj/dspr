use super::{
    Edits, HOST_VERSION, apply, diagnostics, fingerprint, identity, inspection, prepare,
    process_blocks, read_parameters, read_value, resolve, with_deadline, with_instance,
};
use crate::control_probe::Sample;
use crate::controls::{Mode, Request, same_display};
use crate::host::Diagnostic;
use crate::probe::{Plan, ReadbackMismatch as Reading, analyze_channels};
use plughost::{Chain, FailureKind};
use std::path::Path;

pub(in crate::host) fn probe_control(
    path: &Path,
    class_id: Option<&str>,
    plan: &Plan,
    request: &Request,
) -> Result<Sample, Diagnostic> {
    let bundle = resolve(path, class_id)?;
    let selected = bundle.selected()?;
    let binary_sha256 = fingerprint(&bundle.path)?;
    with_deadline(|options| {
        with_instance(&bundle.helper, options, selected, |chain| {
            prepare(chain, plan)?;
            let plugin = identity(chain, &bundle, binary_sha256);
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
                false,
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
            let initial = read(chain, id, 0)?;
            let mut first_mismatch = None;
            let mut first_change = None;
            let mut first_unavailable_frame = None;
            let mut observe = |reading: &Reading| {
                let value = reading.effective_normalized;
                let display = reading.display.as_deref();
                if value.is_none() || (request.mode == Mode::Display && display.is_none()) {
                    first_unavailable_frame.get_or_insert(reading.processed_frames);
                }
                let changed = initial.effective_normalized != value
                    || !same_display(initial.display.as_deref(), display);
                if changed && first_change.is_none() {
                    first_change = Some(reading.clone());
                }
                if first_mismatch.is_none()
                    && (setting.verify(&control, value, display).is_err()
                        || !same_display(initial.display.as_deref(), display))
                {
                    first_mismatch = Some(reading.clone());
                }
            };
            observe(&initial);
            let mut final_readback = initial.clone();
            let audio = process_blocks(chain, plan, latency_frames, |chain, end| {
                final_readback = read(chain, id, end)?;
                observe(&final_readback);
                Ok(())
            })?;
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
                first_non_finite: analysis.first_non_finite,
                diagnostics: diagnostics(chain, None)?,
                same_initial_as: None,
                same_display_as: None,
                linear_reference: None,
            })
        })
    })
}

fn read(chain: &mut Chain, id: u64, processed_frames: usize) -> Result<Reading, Diagnostic> {
    let effective_normalized = read_value(chain, id)?;
    let display = match effective_normalized {
        Some(value) => inspection::display(chain, id, value)?.0,
        None => None,
    };
    Ok(Reading {
        processed_frames,
        effective_normalized,
        display,
    })
}
