use crate::host::{Choice, Diagnostic, Effect, Parameter, Support};
use plughost::{AudioBusRole, AudioDirection, Chain, FailureKind, Layout, ParameterInfo};

const MAX_CHOICES: u64 = 64;

pub(super) fn effect(chain: &mut Chain) -> Result<Effect, Diagnostic> {
    // Neither VST3 nor AU enumerates every negotiable layout. Report only what
    // the main buses expose now, without preparing audio or inferring from width.
    let buses = chain.audio_buses(0)?;
    let layout = |direction| {
        let bus = buses
            .iter()
            .find(|bus| bus.direction == direction && bus.role == AudioBusRole::Main)
            .ok_or_else(|| {
                Diagnostic::invalid("unsupported_effect", "expected main audio input and output")
            })?;
        Ok::<_, Diagnostic>(bus.layout.map(Layout::name))
    };
    let main_input_layout = layout(AudioDirection::Input)?;
    let main_output_layout = layout(AudioDirection::Output)?;
    let mut parameters = Vec::new();
    for (info, value) in chain.parameters(0)? {
        parameters.push(parameter(chain, info, value)?);
    }
    let class = &chain.plugins()[0];
    Ok(Effect {
        class_id: class.id.class_id().as_str().to_owned(),
        name: class.name.clone(),
        vendor: nonempty(class.vendor.clone()),
        plugin_version: nonempty(class.version.clone()),
        main_input_layout,
        main_output_layout,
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
        Err(e) if e.kind() == FailureKind::Unsupported => Ok((None, Support::Unsupported)),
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
