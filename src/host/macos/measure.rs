use super::{diagnostics, inspection, resolve, with_deadline, with_instance};
use crate::controls::{Mode, Request, Setting};
use crate::host::{Diagnostic, Parameter};
use crate::probe::{Audio, EffectiveParameter, Layout, Plan, Plugin, ReadbackMismatch, Rendered};
use objc2_foundation::{NSBundle, NSString};
use plughost::{BlockContext, Chain, Events, Process};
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

pub(in crate::host) fn render(
    path: &Path,
    class_id: Option<&str>,
    plan: &Plan,
    controls: &[Request],
) -> Result<Rendered, Diagnostic> {
    let bundle = resolve(path, class_id)?;
    let selected = bundle.selected()?;
    let binary_sha256 = fingerprint(&bundle.path)?;
    // The helper can die during processing or shutdown. Keep the verified
    // pre-render state outside its lifetime, never a partial output buffer.
    let mut prepared = None;
    let result = with_deadline(|options| {
        with_instance(&bundle.helper, options, selected, |chain| {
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
            let mut edits = Edits::default();
            if let Err(error) = configure(chain, controls, &mut edits) {
                if error.exit != 2 {
                    return Err(error);
                }
                edits.rejection = Some(error);
            }
            let latency_frames = chain.latency();
            let class = &chain.plugins()[0];
            let plugin = Plugin {
                bundle: bundle.path.clone(),
                format: bundle.format,
                class_id: class.id.class_id().as_str().to_owned(),
                name: class.name.clone(),
                plugin_version: (!class.version.is_empty()).then(|| class.version.clone()),
                binary_sha256,
            };
            if plan.comparison && edits.rejection.is_none() {
                let mut parameters = read_parameters(chain)?;
                for p in &mut parameters {
                    p.setting = edits.by_id.get(&p.id).map(|edit| edit.setting.clone());
                }
                prepared = Some(Rendered {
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
                Some(process_blocks(
                    chain,
                    plan,
                    latency_frames,
                    &mut edits,
                    prepared.as_ref(),
                )?)
            } else {
                None
            };
            let mut messages = diagnostics(chain, None)?;
            let parameters = snapshot(chain, &mut edits)?;
            messages.extend(diagnostics(chain, None)?);
            Ok(Rendered {
                audio,
                rejection: edits.rejection,
                plugin,
                host_version: HOST_VERSION,
                latency_frames,
                parameters,
                diagnostics: messages,
            })
        })
    });
    match (result, prepared) {
        (Err(error), Some(mut initial)) => {
            initial.rejection = Some(error);
            Ok(initial)
        }
        (result, _) => result,
    }
}

// plughost::render stops at the first invalid frame and discards channel
// information. Drive its block API once instead, preserving even the latency
// prefix for validation. Only the analyzer shifts the measurement window.
fn process_blocks(
    chain: &mut Chain,
    plan: &Plan,
    latency: u32,
    edits: &mut Edits,
    prepared: Option<&Rendered>,
) -> Result<Audio, Diagnostic> {
    let initial = prepared
        .map(|state| crate::probe::editable_controls(&state.parameters))
        .transpose()?;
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
    for start in (0..total).step_by(block) {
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
        chain.process_audio_f32(
            &BlockContext::new(end - start),
            inputs,
            channels,
            &[],
            &events,
            &mut produced,
        )?;
        edits.check_boundary(chain, end)?;
        if let Some(initial) = &initial
            && edits.rejection.is_none()
        {
            edits.rejection = check_controls(chain, initial, end)?;
        }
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

// Compare the editable set and untouched positions with the post-configuration
// snapshot. Use one bulk read per block. Explicit edits are verified separately
// against the request, including display and quantization rules.
fn check_controls(
    chain: &mut Chain,
    initial: &BTreeMap<u64, &EffectiveParameter>,
    frames: usize,
) -> Result<Option<Diagnostic>, Diagnostic> {
    let mismatch = |reason: String| {
        Some(Diagnostic::invalid(
            "readback_mismatch",
            format!("{reason} after {frames} processed frames"),
        ))
    };
    let mut count = 0;
    for (info, value) in chain.parameters(0)? {
        if info.flags.read_only {
            continue;
        }
        count += 1;
        let Some(p) = initial.get(&info.id).filter(|p| p.title == info.title) else {
            return Ok(mismatch(format!(
                "unexpected control #{} {}",
                info.id, info.title
            )));
        };
        if p.setting.is_none() && p.effective_normalized != value {
            let position = |v: Option<f64>| v.map_or_else(|| "unknown".into(), |x| x.to_string());
            return Ok(mismatch(format!(
                "#{} {} changed from {} to {}",
                p.id,
                p.title,
                position(p.effective_normalized),
                position(value)
            )));
        }
    }
    Ok(if count == initial.len() {
        None
    } else {
        mismatch("editable control count changed".into())
    })
}

struct Edit {
    parameter: Parameter,
    setting: Setting,
    first_mismatch: Option<ReadbackMismatch>,
}

impl Edit {
    fn observe(
        &mut self,
        value: Option<f64>,
        label: Option<&str>,
        frames: usize,
        rejection: &mut Option<Diagnostic>,
    ) {
        if self.first_mismatch.is_some() {
            return;
        }
        // Mapped normalized edits also rely on stable display readback.
        if frames == 0 && self.setting.original.map_row.is_some() {
            self.parameter.display = label.map(str::to_owned);
        }
        if let Err(mut error) = self.setting.verify(&self.parameter, value, label) {
            self.first_mismatch = Some(ReadbackMismatch {
                processed_frames: frames,
                effective_normalized: value,
                display: label.map(str::to_owned),
            });
            error
                .message
                .push_str(&format!(" after {frames} processed frames"));
            rejection.get_or_insert(error);
        }
    }
}

#[derive(Default)]
struct Edits {
    by_id: BTreeMap<u64, Edit>,
    processed_frames: usize,
    rejection: Option<Diagnostic>,
}

impl Edits {
    fn check_boundary(&mut self, chain: &mut Chain, frames: usize) -> Result<(), Diagnostic> {
        self.processed_frames = frames;
        for (&id, edit) in &mut self.by_id {
            if edit.first_mismatch.is_some() {
                continue;
            }
            let value = match chain.parameter_value(0, id).map_err(Diagnostic::from) {
                Ok(value) => value,
                // A disappeared parameter is an unverifiable setting, not a helper failure.
                Err(error) if error.exit == 2 => None,
                Err(error) => return Err(error),
            };
            // Unmapped normalized requests only need formatting on mismatch.
            let label = match value {
                Some(v)
                    if edit.setting.original.mode == Mode::Display
                        || edit.setting.original.map_row.is_some()
                        || !edit.setting.matches_position(&edit.parameter, v) =>
                {
                    inspection::display(chain, id, v)?.0
                }
                _ => None,
            };
            edit.observe(value, label.as_deref(), frames, &mut self.rejection);
        }
        Ok(())
    }
}

fn configure(chain: &mut Chain, controls: &[Request], edits: &mut Edits) -> Result<(), Diagnostic> {
    if controls.is_empty() {
        return Ok(());
    }
    let parameters = chain.parameters(0)?;
    for request in controls {
        let id = request.select(parameters.iter().map(|(p, _)| (p.id, p.title.as_str())))?;
        if edits.by_id.contains_key(&id) {
            return Err(Diagnostic::invalid(
                "invalid_parameter",
                format!("{}: multiple edits for #{id}", request.description()),
            ));
        }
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
        let resolved = setting.resolved_normalized;
        edits.by_id.insert(
            id,
            Edit {
                parameter: p,
                setting,
                first_mismatch: None,
            },
        );
        chain.set_parameter(0, id, resolved).map_err(|e| {
            let mut error = Diagnostic::from(e);
            error.message = format!(
                "{}: #{id} resolved {resolved}: {}",
                request.description(),
                error.message
            );
            error
        })?;
    }
    // A later edit (for instance, changing program) can undo an earlier one.
    edits.check_boundary(chain, 0)
}

fn read_parameters(chain: &mut Chain) -> Result<Vec<EffectiveParameter>, Diagnostic> {
    let mut parameters = Vec::new();
    for (info, effective_normalized) in chain.parameters(0)? {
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
    let mut parameters = read_parameters(chain)?;
    for p in &mut parameters {
        if let Some(mut edit) = edits.by_id.remove(&p.id) {
            edit.observe(
                p.effective_normalized,
                p.display.as_deref(),
                edits.processed_frames,
                &mut edits.rejection,
            );
            p.setting = Some(edit.setting);
            p.first_mismatch = edit.first_mismatch;
        }
    }
    // Keep the requested setting even if the control vanished from the class.
    for (id, mut edit) in std::mem::take(&mut edits.by_id) {
        edit.observe(None, None, edits.processed_frames, &mut edits.rejection);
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
