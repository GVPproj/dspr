use super::{drain_diagnostics, stage_failure, with_instance};
use crate::host::{
    BLOCK_FRAMES, Choice, Diagnostic, Effect, LayoutProbes, Parameter, SAMPLE_RATE_HZ, Support,
};
use plughost::{
    AudioBusRole, AudioDirection, Chain, FailureKind, Layout, ParameterInfo, PluginFormat,
    PluginRef, SpawnOptions,
};
use std::path::Path;
use std::time::Instant;

const MAX_CHOICES: u64 = 64;

pub(super) fn effect(
    helper: &Path,
    options: &SpawnOptions,
    plugin: &PluginRef,
) -> Result<Effect, Diagnostic> {
    let (class, main_input_layout, main_output_layout, mut parameters) =
        with_instance(helper, options, plugin, "inspection", |chain| {
            let buses = chain.audio_buses(0)?;
            let layout = |direction| {
                let bus = buses
                    .iter()
                    .find(|bus| bus.direction == direction && bus.role == AudioBusRole::Main)
                    .ok_or_else(|| {
                        Diagnostic::invalid(
                            "unsupported_effect",
                            "expected main audio input and output",
                        )
                    })?;
                Ok::<_, Diagnostic>(bus.layout.map(Layout::name))
            };
            let main_input_layout = layout(AudioDirection::Input)?;
            let main_output_layout = layout(AudioDirection::Output)?;
            // Some Audio Units publish their parameter tree only on allocation.
            let parameters = if plugin.id().format() == PluginFormat::AudioUnit {
                None
            } else {
                Some(snapshot(chain)?)
            };
            Ok((
                chain.plugins()[0].clone(),
                main_input_layout,
                main_output_layout,
                parameters,
            ))
        })?;

    // Never reuse a partially configured instance after a rejected preparation.
    // Prefer the default render layout. Some(empty) is a successful snapshot.
    let mut probe = |layout| {
        with_instance(helper, options, plugin, "inspection", |chain| {
            let config = chain.main_bus_config(
                f64::from(SAMPLE_RATE_HZ),
                BLOCK_FRAMES,
                layout,
                &[layout],
            )?;
            match chain.prepare_audio(&config) {
                Ok(_) => {
                    if parameters.is_none() {
                        parameters = Some(snapshot(chain)?);
                    }
                    Ok(Support::Supported)
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        FailureKind::Unsupported | FailureKind::Configuration
                    ) =>
                {
                    drain_diagnostics(chain, Some(e.kind()))?;
                    Ok(Support::Unsupported)
                }
                Err(e) => Err(e.into()),
            }
        })
    };
    let probes_started = Instant::now();
    let stereo = probe(Layout::Stereo)?;
    let mono = probe(Layout::Mono)?;
    Ok(Effect {
        class_id: class.id.class_id().as_str().to_owned(),
        name: class.name,
        vendor: nonempty(class.vendor),
        plugin_version: nonempty(class.version),
        main_input_layout,
        main_output_layout,
        layout_probes: LayoutProbes {
            sample_rate_hz: SAMPLE_RATE_HZ,
            block_frames: BLOCK_FRAMES,
            mono,
            stereo,
        },
        parameters: parameters.ok_or_else(|| {
            let error = Diagnostic::invalid(
                "unsupported_effect",
                "cannot inspect Audio Unit parameters: neither stereo nor mono preparation succeeded",
            );
            stage_failure("inspection", probes_started, error)
        })?,
    })
}

fn snapshot(chain: &mut Chain) -> Result<Vec<Parameter>, Diagnostic> {
    chain
        .parameters(0)?
        .into_iter()
        .map(|(info, value)| parameter(chain, info, value))
        .collect()
}

fn nonempty(value: String) -> Option<String> {
    (!value.is_empty()).then_some(value)
}

pub(super) fn display(
    chain: &mut Chain,
    id: u64,
    value: f64,
) -> Result<(Option<String>, Support), Diagnostic> {
    match chain.parameter_text(0, id, value) {
        Ok(text) if !text.is_empty() => Ok((Some(text), Support::Supported)),
        Ok(_) => Ok((None, Support::Unknown)),
        Err(e) if e.kind() == FailureKind::Unsupported => {
            drain_diagnostics(chain, Some(e.kind()))?;
            Ok((None, Support::Unsupported))
        }
        Err(e) => Err(e.into()),
    }
}

pub(super) fn parameter(
    chain: &mut Chain,
    info: ParameterInfo,
    normalized: Option<f64>,
) -> Result<Parameter, Diagnostic> {
    let (text, format_value) = match normalized {
        Some(value) => display(chain, info.id, value)?,
        None => (None, Support::Unknown),
    };
    // Probe only the current display string. Never queue an edit to check a parser.
    let parse_display = match &text {
        None => Support::Unknown,
        Some(text) => match chain.parameter_from_text(0, info.id, text) {
            Ok(_) => Support::Supported,
            Err(e)
                if matches!(
                    e.kind(),
                    FailureKind::Unsupported | FailureKind::InvalidInput
                ) =>
            {
                drain_diagnostics(chain, Some(e.kind()))?;
                Support::Unsupported
            }
            Err(e) => return Err(e.into()),
        },
    };
    let mut p = metadata(info);
    p.normalized = normalized;
    p.display = text;
    p.format_value = format_value;
    p.parse_display = parse_display;
    enumerate_choices(chain, &mut p)?;
    Ok(p)
}

// Normalized edits need the grid and flags, not the plugin's text parser.
pub(super) fn metadata(info: ParameterInfo) -> Parameter {
    let flags = info.flags;
    Parameter {
        id: info.id,
        title: info.title,
        units: nonempty(info.units),
        normalized: None,
        display: None,
        default_normalized: info.default_value,
        discrete: flags.discrete,
        intervals: info.step_count,
        editable: !flags.read_only,
        automatable: flags.automatable,
        bypass: flags.bypass,
        hidden: flags.hidden,
        list: flags.list,
        program_change: flags.program_change,
        format_value: Support::Unknown,
        parse_display: Support::Unknown,
        choices: Vec::new(),
        choices_complete: !flags.discrete,
    }
}

pub(super) fn enumerate_choices(chain: &mut Chain, p: &mut Parameter) -> Result<(), Diagnostic> {
    if !p.discrete {
        return Ok(());
    }
    let total = u64::from(p.intervals) + 1;
    for index in 0..total.min(MAX_CHOICES) {
        // A discrete constant has zero intervals and one position. A missing
        // label must not erase the position or other labels in the same list.
        let position = index as f64 / f64::from(p.intervals.max(1));
        let (label, _) = display(chain, p.id, position)?;
        p.choices.push(Choice {
            normalized: position,
            label,
        });
    }
    p.choices_complete = total <= MAX_CHOICES;
    Ok(())
}
