use super::{drain_diagnostics, with_instance};
use crate::host::{
    BLOCK_FRAMES, Choice, Diagnostic, Effect, LayoutProbes, Parameter, SAMPLE_RATE_HZ, Support,
};
use plughost::{
    AudioBusRole, AudioDirection, Chain, FailureKind, Layout, ParameterInfo, PluginRef,
    SpawnOptions,
};
use std::path::Path;

const MAX_CHOICES: u64 = 64;

pub(super) fn effect(
    helper: &Path,
    options: &SpawnOptions,
    plugin: &PluginRef,
) -> Result<Effect, Diagnostic> {
    let (class, main_input_layout, main_output_layout, parameters) =
        with_instance(helper, options, plugin, |chain| {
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
            let mut parameters = Vec::new();
            for (info, value) in chain.parameters(0)? {
                parameters.push(parameter(chain, info, value)?);
            }
            Ok((
                chain.plugins()[0].clone(),
                main_input_layout,
                main_output_layout,
                parameters,
            ))
        })?;

    // A rejected preparation can partially configure an instance. Neither the
    // snapshot nor the next probe should observe those changes.
    let probe = |layout| {
        with_instance(helper, options, plugin, |chain| {
            let config = chain.main_bus_config(
                f64::from(SAMPLE_RATE_HZ),
                BLOCK_FRAMES,
                layout,
                &[layout],
            )?;
            match chain.prepare_audio(&config) {
                Ok(_) => Ok(Support::Supported),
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
            mono: probe(Layout::Mono)?,
            stereo: probe(Layout::Stereo)?,
        },
        parameters,
    })
}

fn nonempty(value: String) -> Option<String> {
    (!value.is_empty()).then_some(value)
}

fn display(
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

fn parameter(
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
    let flags = info.flags;
    let total = if flags.discrete {
        u64::from(info.step_count) + 1
    } else {
        0
    };
    let mut choices = Vec::new();
    for index in 0..total.min(MAX_CHOICES) {
        // A discrete constant has zero intervals and one position. A missing
        // label must not erase the position or other labels in the same list.
        let position = index as f64 / f64::from(info.step_count.max(1));
        let (label, _) = display(chain, info.id, position)?;
        choices.push(Choice {
            normalized: position,
            label,
        });
    }
    Ok(Parameter {
        id: info.id,
        title: info.title,
        units: nonempty(info.units),
        normalized,
        display: text,
        default_normalized: info.default_value,
        discrete: flags.discrete,
        intervals: info.step_count,
        editable: !flags.read_only,
        automatable: flags.automatable,
        bypass: flags.bypass,
        hidden: flags.hidden,
        list: flags.list,
        program_change: flags.program_change,
        format_value,
        parse_display,
        choices,
        choices_complete: total <= MAX_CHOICES,
    })
}
