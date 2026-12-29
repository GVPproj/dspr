use super::{diagnostics, inspection, resolve, with_render};
use crate::controls::{Mode, Origin, Request, Setting};
use crate::host::{Diagnostic, Parameter};
use crate::probe::{Audio, BoundaryReading, EffectiveParameter, Layout, Plan, Plugin, Rendered};
use crate::schedule::Event;
use objc2_foundation::{NSBundle, NSString};
use plughost::{AutomationEvent, BlockContext, Chain, Events, ParameterInfo, Process};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;

const HOST_VERSION: &str = "plughost 0.4.2";

fn fingerprint(bundle: &Path) -> Result<String, Diagnostic> {
    let executable = bundle
        .to_str()
        .and_then(|s| NSBundle::bundleWithPath(&NSString::from_str(s)))
        .and_then(|b| b.executablePath())
        .ok_or_else(|| Diagnostic::invalid("invalid_bundle", "cannot locate bundle executable"))?;
    let io_error = |e: std::io::Error| super::failure(plughost::FailureKind::Host, e.to_string());
    let mut file = std::fs::File::open(executable.to_string()).map_err(io_error)?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash).map_err(io_error)?;
    Ok(format!("{:x}", hash.finalize()))
}

#[path = "control_probe.rs"]
mod control_probe;
pub(in crate::host) use control_probe::probe_control;

fn prepare(chain: &mut Chain, plan: &Plan) -> Result<(), Diagnostic> {
    let settings = &plan.settings;
    let layout = match settings.layout {
        Layout::Mono => plughost::Layout::Mono,
        Layout::Stereo => plughost::Layout::Stereo,
    };
    let config = chain.main_bus_config(
        f64::from(settings.sample_rate_hz),
        settings.block_frames as usize,
        layout,
        &[layout],
    )?;
    chain.prepare_audio(&config)?;
    Ok(())
}

fn identity(chain: &Chain, bundle: &super::Bundle, binary_sha256: String) -> Plugin {
    let class = &chain.plugins()[0];
    Plugin {
        bundle: bundle.path.clone(),
        format: bundle.format,
        class_id: class.id.class_id().as_str().to_owned(),
        name: class.name.clone(),
        plugin_version: (!class.version.is_empty()).then(|| class.version.clone()),
        binary_sha256,
    }
}

fn with_prepared<T>(
    path: &Path,
    class_id: Option<&str>,
    plan: &Plan,
    startup: Option<crate::host::Startup>,
    run: impl FnOnce(&mut Chain, Plugin) -> Result<T, Diagnostic>,
) -> Result<T, Diagnostic> {
    let bundle = resolve(path, class_id)?;
    let selected = bundle.selected()?;
    let binary_sha256 = fingerprint(&bundle.path)?;
    with_render(&bundle.helper, selected, startup, |chain| {
        prepare(chain, plan)?;
        let plugin = identity(chain, &bundle, binary_sha256);
        run(chain, plugin)
    })
}

/// A fresh, unedited instance at the actual rate and layout. Include editable
/// defaults in the grid identity, not meters that can vary without an edit.
pub(in crate::host) fn grid_identity(
    path: &Path,
    class_id: Option<&str>,
    plan: &Plan,
) -> Result<crate::grid::Identity, Diagnostic> {
    with_prepared(path, class_id, plan, None, |chain, plugin| {
        let mut starting_parameters = read_parameters(chain, &mut Edits::default())?;
        starting_parameters.retain(|p| p.editable);
        crate::probe::editable_controls(&starting_parameters)?;
        starting_parameters.sort_by_key(|p| p.id);
        Ok(crate::grid::Identity {
            host_version: HOST_VERSION,
            plugin,
            starting_parameters,
        })
    })
}

pub(in crate::host) fn render(
    path: &Path,
    class_id: Option<&str>,
    plan: &Plan,
    controls: &[Request],
    expected: Option<&crate::grid::Identity>,
    preflight: Option<crate::host::Preflight<'_>>,
) -> Result<Rendered, Diagnostic> {
    // The helper can die during processing or shutdown. Keep the verified
    // pre-render state outside its lifetime, never a partial output buffer.
    let mut prepared = None;
    let mut edits = Edits::default();
    let mut schedule = Vec::new();
    let (startup, preflight) = preflight.unzip();
    let result = with_prepared(path, class_id, plan, startup, |chain, plugin| {
        if let Some(expected) = expected {
            if plugin != expected.plugin {
                return Err(Diagnostic::invalid(
                    "identity_mismatch",
                    "plugin changed during grid",
                ));
            }
            let defaults = crate::probe::editable_controls(&expected.starting_parameters)?;
            if let Some(error) = check_controls(chain, &defaults, 0, &BTreeMap::new(), &[])? {
                return Err(error);
            }
        }
        if let Err(error) = configure(chain, controls, &mut edits) {
            if error.exit != 2 {
                return Err(error);
            }
            edits.rejection = Some(error);
        }
        let latency_frames = chain.latency();
        if plan.strict_controls && edits.rejection.is_none() {
            let mut parameters = read_parameters(chain, &mut edits)?;
            for p in &mut parameters {
                p.setting = edits.by_id.get(&p.id).map(|edit| edit.setting.clone());
            }
            prepared = Some(Rendered {
                schedule: Vec::new(),
                audio: None,
                rejection: None,
                plugin: plugin.clone(),
                host_version: HOST_VERSION,
                latency_frames,
                parameters,
                diagnostics: Vec::new(),
            });
        }
        // Don't start a rejected experiment. If readback drifts during the
        // render, finish this one pass so no audio faults are hidden.
        let audio = if edits.rejection.is_none() {
            let initial = prepared
                .as_ref()
                .map(|state| crate::probe::editable_controls(&state.parameters))
                .transpose()?;
            let automation = resolve_schedule(chain, plan, &mut schedule)?;
            if let Some(check) = preflight {
                crate::probe::check_budget(plan.source.as_ref().unwrap().frames, latency_frames)?;
                check(&prepared.as_ref().unwrap().parameters, &schedule)?;
            }
            Some(process_blocks(
                chain,
                plan,
                latency_frames,
                &automation,
                &mut schedule,
                |chain, end, schedule, dispatched| {
                    for index in dispatched {
                        edits.active.insert(schedule[index].id, index);
                    }
                    for (&id, &index) in &edits.active {
                        let event = &mut schedule[index];
                        event.observe(read_boundary(chain, id, end)?, &mut edits.rejection);
                    }
                    edits.check_boundary(chain, end)?;
                    if let Some(initial) = &initial
                        && edits.rejection.is_none()
                    {
                        edits.rejection =
                            check_controls(chain, initial, end, &edits.active, schedule)?;
                    }
                    Ok(())
                },
            )?)
        } else {
            None
        };
        let mut messages = diagnostics(chain, None)?;
        // A schedule describes transitions from the initial controls. Never
        // relabel the final positions as the original mapped settings.
        let parameters = if schedule.is_empty() {
            snapshot(chain, &mut edits)?
        } else {
            prepared.as_ref().unwrap().parameters.clone()
        };
        messages.extend(diagnostics(chain, None)?);
        Ok(Rendered {
            schedule: Vec::new(),
            audio,
            rejection: edits.rejection.take(),
            plugin,
            host_version: HOST_VERSION,
            latency_frames,
            parameters,
            diagnostics: messages,
        })
    });
    match (result, prepared) {
        (Err(error), Some(mut initial)) => {
            initial.rejection = Some(error);
            Ok(initial)
        }
        (result, _) => result,
    }
    .map(|mut rendered| {
        if !schedule.is_empty() {
            for p in &mut rendered.parameters {
                if let Some(edit) = edits.by_id.remove(&p.id) {
                    p.first_mismatch = edit.first_mismatch;
                }
            }
        }
        rendered.schedule = schedule;
        rendered
    })
}

fn resolve_schedule(
    chain: &mut Chain,
    plan: &Plan,
    events: &mut Vec<Event>,
) -> Result<Vec<AutomationEvent>, Diagnostic> {
    if plan.changes.is_empty() {
        return Ok(Vec::new());
    }
    let parameters = chain.parameters(0)?;
    let mut automation = Vec::new();
    let mut ids = std::collections::BTreeSet::new();
    for change in &plan.changes {
        let (p, setting) = resolve_edit(chain, &change.request, &parameters)?;
        let frame = change.frame;
        if !p.automatable {
            return Err(Diagnostic::invalid(
                "unsupported_automation",
                format!("frame {frame}: #{} {} is not automatable", p.id, p.title),
            ));
        }
        if events.last().is_some_and(|e| e.requested_frame != frame) {
            ids.clear();
        }
        if !ids.insert(p.id) || ids.len() > plughost::MAX_BLOCK_EVENTS {
            return Err(Diagnostic::invalid(
                "invalid_schedule",
                format!(
                    "frame {frame}: duplicate or excess change for #{} {}",
                    p.id, p.title
                ),
            ));
        }
        automation.push(AutomationEvent::new(
            0,
            plughost::ParameterChange::new(p.id, 0, setting.resolved_normalized),
        ));
        events.push(Event {
            requested_frame: frame,
            dispatched_frame: None,
            id: p.id,
            title: p.title,
            resolved_display: inspection::display(chain, p.id, setting.resolved_normalized)?.0,
            setting,
            readback: None,
            first_mismatch: None,
        });
    }
    Process::<f32>::validate_automation(chain, &automation)?;
    Ok(automation)
}

// plughost::render stops at the first invalid frame and discards channel
// information. Drive its block API once instead, preserving even the latency
// prefix for validation. Only the analyzer shifts the measurement window.
fn process_blocks(
    chain: &mut Chain,
    plan: &Plan,
    latency: u32,
    automation: &[AutomationEvent],
    schedule: &mut [Event],
    mut check_boundary: impl FnMut(
        &mut Chain,
        usize,
        &mut [Event],
        std::ops::Range<usize>,
    ) -> Result<(), Diagnostic>,
) -> Result<Audio, Diagnostic> {
    Process::<f32>::begin_render(chain)?;
    let mut input = plan.input(latency)?;
    let body = input[0].len();
    let total = body + latency as usize;
    for channel in &mut input {
        channel.resize(total, 0.0);
    }
    let count = input.len();
    let block = plan.settings.block_frames as usize;
    let mut output = vec![vec![0.0; total]; count];
    let events = Events::new();
    let mut produced = Events::for_block();
    let mut next = 0;
    for start in (0..total).step_by(block) {
        let first = next;
        let end = (start + block).min(total);
        let range = start..end;
        let inputs: &[&[f32]] = match input.as_slice() {
            [mono] => &[&mono[range.clone()]],
            [left, right] => &[&left[range.clone()], &right[range.clone()]],
            _ => unreachable!("only mono or stereo"),
        };
        let channels: &mut [&mut [f32]] = match output.as_mut_slice() {
            [mono] => &mut [&mut mono[range]],
            [left, right] => &mut [&mut left[range.clone()], &mut right[range]],
            _ => unreachable!("only mono or stereo"),
        };
        // Record the host call, not an acknowledgement. A crash here leaves
        // the dispatched block without a readback and later events pending.
        while let Some(event) = schedule.get_mut(next)
            && event.requested_frame == start
        {
            event.dispatched_frame = Some(start);
            next += 1;
        }
        chain.process_audio_f32(
            &BlockContext::new(end - start),
            inputs,
            channels,
            &automation[first..next],
            &events,
            &mut produced,
        )?;
        check_boundary(chain, end, schedule, first..next)?;
        if chain.latency() != latency {
            return Err(Diagnostic::invalid(
                "unavailable_window",
                "latency changed during render",
            ));
        }
    }
    for channel in &mut input {
        channel.truncate(body);
    }
    Ok(Audio { input, output })
}

// Verify the editable set and any readbacks not covered by the requests
// against the post-configuration snapshot, not just the final block.
fn check_controls(
    chain: &mut Chain,
    initial: &BTreeMap<u64, &EffectiveParameter>,
    frames: usize,
    active: &BTreeMap<u64, usize>,
    schedule: &[Event],
) -> Result<Option<Diagnostic>, Diagnostic> {
    let mismatch = |reason: String| {
        Some(Diagnostic::invalid(
            "readback_mismatch",
            format!("{reason} after {frames} processed frames"),
        ))
    };
    let mut remaining = initial.clone();
    for (info, value) in chain.parameters(0)? {
        if info.flags.read_only && !initial.contains_key(&info.id) {
            continue;
        }
        let Some(p) = remaining.remove(&info.id) else {
            return Ok(mismatch(format!(
                "unexpected control #{} {}",
                info.id, info.title
            )));
        };
        let scheduled = active.get(&info.id).map(|&i| &schedule[i].setting);
        if let Some(setting) = scheduled.or(p.setting.as_ref())
            && let Some(error) = metadata_mismatch(setting, &p.title, &info, frames)
        {
            return Ok(Some(error));
        }
        if info.flags.read_only || p.title != info.title {
            return Ok(mismatch(format!(
                "changed editable control #{} {}",
                p.id, p.title
            )));
        }
        // The active event verifies its own position and display. Never
        // exempt it from the editable-set and metadata checks above.
        if scheduled.is_some() {
            continue;
        }
        if p.effective_normalized != value {
            let position = |v: Option<f64>| v.map_or_else(|| "unknown".into(), |x| x.to_string());
            return Ok(mismatch(format!(
                "#{} {} changed from {} to {}",
                p.id,
                p.title,
                position(p.effective_normalized),
                position(value)
            )));
        }
        // All edited controls already checked their display in check_boundary.
        if p.setting.is_some() {
            continue;
        }
        let display = match value {
            Some(v) => inspection::display(chain, p.id, v)?.0,
            None => None,
        };
        if !crate::controls::same_display(p.display.as_deref(), display.as_deref()) {
            let reason = format!(
                "#{} {} display changed from {:?} to {:?}",
                p.id,
                p.title,
                p.display.as_deref().unwrap_or("unavailable"),
                display.as_deref().unwrap_or("unavailable")
            );
            return Ok(mismatch(reason));
        }
    }
    if let Some(p) = remaining.values().next() {
        let request = p
            .setting
            .as_ref()
            .map_or(String::new(), |s| format!("{}: ", s.original.description()));
        return Ok(mismatch(format!(
            "{request}missing editable control #{} {}",
            p.id, p.title
        )));
    }
    Ok(None)
}

// Bare numeric displays only mean the same thing while the control and its
// declared unit remain stable. Check at setup, every block and final readback.
fn metadata_mismatch(
    setting: &Setting,
    title: &str,
    info: &ParameterInfo,
    frames: usize,
) -> Option<Diagnostic> {
    if setting.original.origin == Origin::Override {
        return None;
    }
    let units = setting.units.as_deref().unwrap_or("");
    let reason = if info.flags.read_only {
        "became read-only".into()
    } else if title != info.title {
        format!("title changed to {}", info.title)
    } else if units.trim() != info.units.trim() {
        format!("units changed from {units:?} to {:?}", info.units)
    } else {
        return None;
    };
    Some(Diagnostic::invalid(
        "readback_mismatch",
        format!(
            "{}: #{} {title} {reason} after {frames} processed frames",
            setting.original.description(),
            info.id
        ),
    ))
}

struct Edit {
    parameter: Parameter,
    setting: Setting,
    initial: Option<BoundaryReading>,
    first_mismatch: Option<BoundaryReading>,
}

impl Edit {
    fn observe(&mut self, reading: BoundaryReading, rejection: &mut Option<Diagnostic>) {
        if self.first_mismatch.is_some() {
            return;
        }
        let value = reading.effective_normalized;
        let label = reading.display.as_deref();
        let frames = reading.processed_frames;
        let result = self.setting.verify(&self.parameter, value, label);
        let mut error = match result {
            Err(error) => error,
            Ok(()) => {
                let Some(initial) = &self.initial else {
                    self.initial = Some(reading);
                    return;
                };
                if !reading.changed_from(initial, self.parameter.units.as_deref()) {
                    return;
                }
                Diagnostic::invalid(
                    "readback_mismatch",
                    format!(
                        "{}: #{} {} changed from {initial} to {reading}",
                        self.setting.original.description(),
                        self.parameter.id,
                        self.parameter.title,
                    ),
                )
            }
        };
        self.first_mismatch = Some(reading);
        error
            .message
            .push_str(&format!(" after {frames} processed frames"));
        rejection.get_or_insert(error);
    }
}

#[derive(Default)]
struct Edits {
    by_id: BTreeMap<u64, Edit>,
    /// Latest dispatched event per control, superseding the initial edit.
    active: BTreeMap<u64, usize>,
    processed_frames: usize,
    rejection: Option<Diagnostic>,
}

impl Edits {
    fn check_boundary(&mut self, chain: &mut Chain, frames: usize) -> Result<(), Diagnostic> {
        self.processed_frames = frames;
        for (&id, edit) in &mut self.by_id {
            if edit.first_mismatch.is_some() || self.active.contains_key(&id) {
                continue;
            }
            edit.observe(read_boundary(chain, id, frames)?, &mut self.rejection);
        }
        Ok(())
    }
}

fn read_boundary(
    chain: &mut Chain,
    id: u64,
    processed_frames: usize,
) -> Result<BoundaryReading, Diagnostic> {
    let effective_normalized = match chain.parameter_value(0, id).map_err(Diagnostic::from) {
        Ok(value) => value,
        // A disappeared parameter is an unverifiable setting, not a helper failure.
        Err(error) if error.exit == 2 => None,
        Err(error) => return Err(error),
    };
    let display = match effective_normalized {
        Some(value) => inspection::display(chain, id, value)?.0,
        None => None,
    };
    Ok(BoundaryReading {
        processed_frames,
        effective_normalized,
        display,
    })
}

fn apply(chain: &mut Chain, request: &Request, id: u64, resolved: f64) -> Result<(), Diagnostic> {
    chain.set_parameter(0, id, resolved).map_err(|e| {
        let mut error = Diagnostic::from(e);
        error.message = format!(
            "{}: #{id} resolved {resolved}: {}",
            request.description(),
            error.message
        );
        error
    })
}

fn resolve_edit(
    chain: &mut Chain,
    request: &Request,
    parameters: &[(ParameterInfo, Option<f64>)],
) -> Result<(Parameter, Setting), Diagnostic> {
    let id = request.select(parameters.iter().map(|(p, _)| (p.id, p.title.as_str())))?;
    let (info, _) = parameters.iter().find(|(p, _)| p.id == id).unwrap();
    let mut p = inspection::metadata(info.clone());
    if p.editable && request.mode == Mode::Display {
        inspection::enumerate_choices(chain, &mut p)?;
    }
    let setting = request.resolve(&p, |text| {
        let value = chain.parameter_from_text(0, id, text)?;
        let display = inspection::display(chain, id, value)?.0;
        Ok((value, display))
    })?;
    Ok((p, setting))
}

fn configure(chain: &mut Chain, controls: &[Request], edits: &mut Edits) -> Result<(), Diagnostic> {
    if controls.is_empty() {
        return Ok(());
    }
    let mut parameters = chain.parameters(0)?;
    for (index, request) in controls.iter().enumerate() {
        // A preceding edit (notably a program) can change selectors,
        // units and available choices before this request is resolved.
        if index > 0 && request.origin != Origin::Override {
            parameters = chain.parameters(0)?;
        }
        let (p, setting) = resolve_edit(chain, request, &parameters)?;
        let id = p.id;
        if edits.by_id.contains_key(&id) {
            return Err(Diagnostic::invalid(
                "invalid_parameter",
                format!("{}: multiple edits for #{id}", request.description()),
            ));
        }
        let resolved = setting.resolved_normalized;
        edits.by_id.insert(
            id,
            Edit {
                parameter: p,
                setting,
                initial: None,
                first_mismatch: None,
            },
        );
        apply(chain, request, id, resolved)?;
    }
    // A later edit (for instance, changing program) can undo an earlier one.
    edits.check_boundary(chain, 0)
}

fn read_parameters(
    chain: &mut Chain,
    edits: &mut Edits,
) -> Result<Vec<EffectiveParameter>, Diagnostic> {
    let mut parameters = Vec::new();
    for (info, effective_normalized) in chain.parameters(0)? {
        if let Some(edit) = edits.by_id.get_mut(&info.id)
            && edit.setting.original.origin != Origin::Override
        {
            if let Some(error) = metadata_mismatch(
                &edit.setting,
                &edit.parameter.title,
                &info,
                edits.processed_frames,
            ) {
                edits.rejection.get_or_insert(error);
            }
            // Even failed observations must report the observed unit.
            edit.setting.units = (!info.units.is_empty()).then_some(info.units);
        }
        let display = match effective_normalized {
            Some(value) => inspection::display(chain, info.id, value)?.0,
            None => None,
        };
        parameters.push(EffectiveParameter {
            setting: None,
            first_mismatch: None,
            id: info.id,
            title: info.title,
            editable: !info.flags.read_only,
            effective_normalized,
            display,
        });
    }
    Ok(parameters)
}

fn snapshot(chain: &mut Chain, edits: &mut Edits) -> Result<Vec<EffectiveParameter>, Diagnostic> {
    let mut parameters = read_parameters(chain, edits)?;
    for p in &mut parameters {
        if let Some(mut edit) = edits.by_id.remove(&p.id) {
            edit.observe(
                BoundaryReading {
                    processed_frames: edits.processed_frames,
                    effective_normalized: p.effective_normalized,
                    display: p.display.clone(),
                },
                &mut edits.rejection,
            );
            p.setting = Some(edit.setting);
            p.first_mismatch = edit.first_mismatch;
        }
    }
    // Keep the requested setting even if the control vanished from the class.
    for (id, mut edit) in std::mem::take(&mut edits.by_id) {
        edit.observe(
            BoundaryReading {
                processed_frames: edits.processed_frames,
                effective_normalized: None,
                display: None,
            },
            &mut edits.rejection,
        );
        parameters.push(EffectiveParameter {
            setting: Some(edit.setting),
            first_mismatch: edit.first_mismatch,
            id,
            title: edit.parameter.title,
            editable: edit.parameter.editable,
            effective_normalized: None,
            display: None,
        });
    }
    Ok(parameters)
}

#[test]
fn reported_host_version_matches_plughost_pin() {
    let version = HOST_VERSION.strip_prefix("plughost ").unwrap();
    let pin = format!("plughost = {{ version = \"={version}\"");
    assert!(
        include_str!("../../../Cargo.toml")
            .lines()
            .any(|line| line.starts_with(&pin)),
        "expected Cargo.toml to pin {HOST_VERSION}"
    );
}
