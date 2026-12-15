use dspr::cli::{self, Cli, Command};
use dspr::host::{
    self, Candidate, CandidateStatus, Diagnostic, Format, Inspection, Parameter, Support,
};
use serde::Serialize;
use std::process::ExitCode;

#[derive(Serialize)]
#[serde(untagged)]
enum Report {
    Scan { candidates: Vec<Candidate> },
    Inspect(Inspection),
}

#[derive(Serialize)]
struct Document {
    version: u8,
    #[serde(flatten)]
    report: Report,
}

fn main() -> ExitCode {
    if let Some(exit) = host::run_as_helper() {
        return exit;
    }
    let args: Cli = match cli::parse() {
        Ok(args) => args,
        Err(exit) => return exit,
    };
    match run(args.command, args.json) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => cli::report_error(error, args.json),
    }
}

fn run(command: Command, json: bool) -> Result<(), Diagnostic> {
    let report = match command {
        Command::Scan { dir } => Report::Scan {
            candidates: host::scan(dir.as_deref())?,
        },
        Command::Inspect { plugin, class_id } => {
            Report::Inspect(host::inspect(&plugin, class_id.as_deref())?)
        }
    };
    if json {
        let text = serde_json::to_string(&Document { version: 1, report })
            .map_err(|e| Diagnostic::invalid("invalid_report", e.to_string()))?;
        println!("{text}");
    } else {
        match report {
            Report::Scan { candidates } => print_candidates(&candidates),
            Report::Inspect(inspection) => print_effects(&inspection),
        }
    }
    Ok(())
}

fn format_name(format: Format) -> &'static str {
    match format {
        Format::Vst3 => "vst3",
        Format::AudioUnit => "audio-unit",
    }
}

fn print_candidates(candidates: &[Candidate]) {
    if candidates.is_empty() {
        println!("No candidate bundles found.");
    }
    for item in candidates {
        print!(
            "{}  {}  {}",
            item.bundle.display(),
            format_name(item.format),
            match item.status {
                CandidateStatus::Discovered => "discovered",
                CandidateStatus::MissingMetadata => "missing_metadata",
            }
        );
        for (key, field) in [
            ("name", &item.name),
            ("vendor", &item.vendor),
            ("version", &item.version),
        ] {
            if let Some(value) = field {
                print!("  {key}: {value}");
            }
        }
        println!();
    }
}

fn print_effects(inspection: &Inspection) {
    println!(
        "{}  {}",
        inspection.bundle.display(),
        format_name(inspection.format)
    );
    for effect in &inspection.effects {
        println!(
            "{}  {}  vendor: {}  version: {}",
            effect.class_id,
            effect.name,
            effect.vendor.as_deref().unwrap_or("unknown"),
            effect.plugin_version.as_deref().unwrap_or("unknown")
        );
        println!(
            "  Main buses: {} → {}",
            effect.main_input_layout.unwrap_or("unknown"),
            effect.main_output_layout.unwrap_or("unknown")
        );
        let probes = &effect.layout_probes;
        println!(
            "  Offline preparation ({} Hz, {} frames): mono={} stereo={}",
            probes.sample_rate_hz,
            probes.block_frames,
            support(&probes.mono),
            support(&probes.stereo)
        );
        for parameter in &effect.parameters {
            print_parameter(parameter);
        }
    }
    for class in &inspection.unsupported_classes {
        println!("{}  unsupported: {}", class.class_id, class.reason);
    }
    if inspection.effects.len() > 1 || !inspection.unsupported_classes.is_empty() {
        println!("Select an effect with --class-id <ID>.");
    }
}

fn support(value: &Support) -> &'static str {
    match value {
        Support::Supported => "supported",
        Support::Unsupported => "unsupported",
        Support::Unknown => "unknown",
    }
}

fn print_parameter(p: &Parameter) {
    let number = |value: Option<f64>| value.map_or_else(|| "unknown".to_owned(), |v| v.to_string());
    println!(
        "  #{} {}: {} (normalized {}, default {}, units {})",
        p.id,
        p.title,
        p.display.as_deref().unwrap_or("unknown"),
        number(p.normalized),
        number(p.default_normalized),
        p.units.as_deref().unwrap_or("unknown")
    );
    println!(
        "    editable={} automatable={} bypass={} hidden={} list={} program_change={}",
        p.editable, p.automatable, p.bypass, p.hidden, p.list, p.program_change
    );
    println!(
        "    format_value={} parse_display={}",
        support(&p.format_value),
        support(&p.parse_display)
    );
    if p.discrete {
        let suffix = if p.choices_complete {
            ""
        } else {
            " (incomplete)"
        };
        println!("    discrete, intervals={}{}", p.intervals, suffix);
        for row in p.choices.chunks(4) {
            print!("    ");
            for choice in row {
                print!(
                    "  {}={}",
                    choice.normalized,
                    choice.label.as_deref().unwrap_or("unknown")
                );
            }
            println!();
        }
    } else {
        println!("    continuous");
    }
}
