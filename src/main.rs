use dspr::artifacts::{Artifacts, Resolved};
use dspr::cli::{self, Cli, Command};
use dspr::host::{
    self, Candidate, CandidateStatus, Diagnostic, Format, Inspection, Parameter, Support,
};
use dspr::{curve, suite};
use serde::Serialize;
use std::process::ExitCode;

#[derive(Serialize)]
#[serde(untagged)]
enum Report {
    Scan { candidates: Vec<Candidate> },
    Inspect(Inspection),
    Probe(dspr::control_probe::Report),
    Measure(Box<dspr::probe::Report>),
    Delay(dspr::delay::Report),
    Grid(Box<dspr::grid::Report>),
    Render(dspr::render::Report),
    Compare(Box<dspr::compare::Report>),
    Diff(Box<dspr::compare::DiffReport>),
    Curve(curve::Report),
    Test(suite::Report),
    Error { error: Diagnostic },
}

#[derive(Serialize)]
struct Document {
    version: u8,
    #[serde(flatten)]
    report: Report,
    #[serde(skip_serializing_if = "Option::is_none")]
    artifacts: Option<Artifacts>,
}

fn main() -> ExitCode {
    if let Some(exit) = host::run_as_helper() {
        return exit;
    }
    let args: Cli = match cli::parse() {
        Ok(args) => args,
        Err(exit) => return exit,
    };
    if let Some(ms) = args.startup_timeout_ms
        && let Err(error) = host::set_startup_timeout_ms(ms)
    {
        return cli::report_error(error, args.json);
    }
    match run(args.command, args.json) {
        Ok(exit) => exit,
        Err(error) => cli::report_error(error, args.json),
    }
}

fn execute(command: Command, artifacts: &mut Artifacts) -> Result<Report, Diagnostic> {
    Ok(match command {
        Command::Measure {
            plugin,
            class_id,
            settings,
            controls,
            mut probe,
            compact,
            pitch,
            ..
        } => {
            if pitch
                && !matches!(
                    probe,
                    curve::Measurement::Single(dspr::probe::Single::Modulation(_))
                )
            {
                return Err(Diagnostic::invalid(
                    "invalid_pitch",
                    "--pitch requires modulation",
                ));
            }
            if compact {
                use dspr::probe::Single;
                match &mut probe {
                    curve::Measurement::Single(Single::Motion { options, .. }) => {
                        options.pulse_details = true
                    }
                    curve::Measurement::Single(Single::Modulation(_) | Single::Trajectory(_)) => {}
                    _ => {
                        return Err(Diagnostic::invalid(
                            "invalid_compact",
                            "--compact requires modulation, motion or trajectory",
                        ));
                    }
                }
            }
            let class_id = class_id.as_deref();
            match probe {
                curve::Measurement::Single(single) => {
                    let plan = single.plan(settings)?;
                    let mut report =
                        dspr::probe::run_plan(&plugin, class_id, plan, controls, artifacts)?;
                    if report.rejection.is_none() && report.analysis.is_none() {
                        return Err(Diagnostic::invalid(
                            "unavailable_window",
                            "no audio returned",
                        ));
                    }
                    if compact && let Some(analysis) = &mut report.analysis {
                        analysis.compact_traces();
                    } else if !pitch {
                        report.omit_pitch_json();
                    }
                    Report::Measure(Box::new(report))
                }
                curve::Measurement::Delay(pulse) => Report::Delay(pulse.run(
                    &plugin,
                    class_id,
                    settings.generated(),
                    controls,
                    artifacts,
                )?),
                other => Report::Curve(curve::run_with_artifacts(
                    &plugin,
                    class_id,
                    settings.generated(),
                    other,
                    controls,
                    artifacts,
                )?),
            }
        }
        Command::Grid(options) => Report::Grid(Box::new(options.run()?)),
        Command::Render(options) => Report::Render(options.run()?),
        Command::Compare(options) => Report::Compare(Box::new(options.run(artifacts)?)),
        Command::Diff(options) => Report::Diff(Box::new(options.run()?)),
        Command::Test { suite, plugin, .. } => Report::Test(suite::run_with_artifacts(
            &suite,
            plugin.as_deref(),
            artifacts,
        )?),
        Command::Scan { dir } => Report::Scan {
            candidates: host::scan(dir.as_deref())?,
        },
        Command::Probe(options) => Report::Probe(options.run()?),
        Command::Inspect { plugin, class_id } => {
            Report::Inspect(host::inspect(&plugin, class_id.as_deref())?)
        }
    })
}

impl Document {
    fn encode(&mut self) -> Result<String, Diagnostic> {
        if self.artifacts.as_ref().is_some_and(|a| a.error.is_some())
            && let Report::Test(suite) = &mut self.report
        {
            suite.exit_code = 3;
        }
        serde_json::to_string(self)
            .map_err(|e| Diagnostic::invalid("invalid_report", e.to_string()))
    }

    fn exit_code(&self) -> u8 {
        if self.artifacts.as_ref().is_some_and(|a| a.error.is_some()) {
            return 3;
        }
        match &self.report {
            Report::Error { error } => error.exit,
            Report::Compare(r) => r.exit_code(),
            Report::Diff(r) => r.exit_code(),
            Report::Curve(r) => r.exit_code(),
            Report::Delay(r) => r.exit_code(),
            Report::Test(r) => r.exit_code,
            Report::Probe(r) => r.exit_code(),
            Report::Grid(r) => r.exit_code,
            Report::Render(r) => r.exit_code(),
            Report::Measure(r) => match &r.rejection {
                Some(error) => error.exit,
                None => u8::from(
                    r.analysis
                        .as_ref()
                        .is_some_and(|a| a.first_non_finite.is_some()),
                ),
            },
            _ => 0,
        }
    }

    fn print(&self) {
        match &self.report {
            Report::Error { error } => eprintln!("{}: {}", error.kind, error.message),
            Report::Measure(r) => print_measurement(r),
            Report::Delay(r) => {
                for capture in r.captures() {
                    print_measurement(capture);
                }
                if let Some(error) = &r.error
                    && r.captures().all(|c| c.rejection.is_none())
                {
                    eprintln!("{}: {}", error.kind, error.message);
                }
            }
            Report::Grid(r) => r.print(),
            Report::Render(r) => r.print(),
            Report::Compare(r) => r.print(),
            Report::Diff(r) => r.print(),
            Report::Curve(r) => r.print(),
            Report::Test(r) => r.print(),
            Report::Scan { candidates } => print_candidates(candidates),
            Report::Inspect(inspection) => print_effects(inspection),
            Report::Probe(r) => r.print(),
        }
        if let Some(artifacts) = &self.artifacts {
            artifacts.print();
        }
    }
}

fn run(command: Command, json: bool) -> Result<ExitCode, Diagnostic> {
    if !json && matches!(command, Command::Measure { compact: true, .. }) {
        return Err(Diagnostic::invalid(
            "invalid_compact",
            "--compact requires --json",
        ));
    }
    let mut artifacts = match &command {
        Command::Compare(options) => options.artifacts.clone().map(Artifacts::new),
        Command::Measure { artifacts, .. } | Command::Test { artifacts, .. } => {
            artifacts.clone().map(Artifacts::new)
        }
        _ => None,
    };
    let report = execute(
        command,
        artifacts.as_mut().unwrap_or(&mut Artifacts::default()),
    )
    .unwrap_or_else(|error| Report::Error { error });
    if let Some(destination) = &mut artifacts {
        destination.save_settings(match &report {
            Report::Measure(r) => vec![Resolved::new(1, 1, r)],
            Report::Compare(r) => r.resolved(),
            Report::Curve(r) => r.resolved(),
            Report::Delay(r) => r.resolved(),
            Report::Test(r) => r.resolved(),
            _ => Vec::new(),
        });
    }
    let mut document = Document {
        version: 1,
        report,
        artifacts,
    };
    if json || document.artifacts.is_some() {
        let mut text = document.encode()?;
        if let Some(destination) = &mut document.artifacts
            && !destination.save_report(&text)
        {
            text = document.encode()?;
        }
        if json {
            println!("{text}");
        }
    }
    if !json {
        document.print();
    }
    Ok(ExitCode::from(document.exit_code()))
}

fn print_measurement(report: &dspr::probe::Report) {
    let window = &report.plan.measurement;
    let settings = &report.plan.settings;
    println!(
        "{}  {}  {}",
        report.plugin.name,
        report.plugin.class_id,
        report.plugin.bundle.display()
    );
    match report.plan.probe {
        dspr::probe::Probe::Tone {
            frequency_hz,
            level_dbfs_peak,
        } => println!("tone {frequency_hz} Hz at {level_dbfs_peak} dBFS peak"),
        dspr::probe::Probe::Wav => {
            let source = report.plan.source.as_ref().unwrap();
            println!(
                "WAV {} {:?} {} frames  sample sha256 {}  file sha256 {}",
                source.format,
                settings.layout,
                source.frames,
                source.sample_sha256,
                source.file_sha256
            );
        }
        dspr::probe::Probe::Silence => println!("silence"),
        dspr::probe::Probe::Imd(p) => {
            println!("{}-style IMD", p.preset);
            for (label, tone) in ["A", "B"]
                .iter()
                .zip(&report.plan.line_source.as_ref().unwrap().components)
            {
                println!(
                    "  {label}: {} Hz {:.4} dBFS peak, sine phase {}°",
                    tone.frequency_hz,
                    20. * tone.peak.log10(),
                    tone.phase_deg
                );
            }
        }
        dspr::probe::Probe::Foldback(p) => println!(
            "foldback {:?} {} Hz at {} dBFS sample peak, H2–H{}",
            p.waveform, p.frequency_hz, p.level_dbfs_peak, p.max_order
        ),
        dspr::probe::Probe::Sweep(sweep) => println!("{sweep}"),
        dspr::probe::Probe::Impulse(pulse) => println!("{pulse}"),
        dspr::probe::Probe::Delay { input, pulse } => println!(
            "delay · {input} input only · impulse {} linear · threshold {}",
            pulse.amplitude as f32, pulse.threshold
        ),
        dspr::probe::Probe::Step(step) => println!("{step}"),
        dspr::probe::Probe::Steps => println!("continuous stepped tones"),
        dspr::probe::Probe::Modulation(p) => println!("{p}"),
        dspr::probe::Probe::Motion(p) => println!("{p}"),
        dspr::probe::Probe::Envelope(envelope) => println!("{envelope}"),
        dspr::probe::Probe::Noise(n) => println!(
            "{:?} noise {}–{} Hz seed {} at {} dBFS RMS",
            n.color, n.from_hz, n.to_hz, n.seed, n.level_dbfs_rms
        ),
    }
    if let Some(error) = &report.rejection {
        eprintln!("{}: {}", error.kind, error.message);
    }
    if report.analysis.is_some() {
        if report.parameters.iter().any(|p| p.first_mismatch.is_some()) {
            println!("Rejected settings: readings are diagnostic only");
        }
        println!(
            "{} Hz  blocks of {}  float32  frames [{}, {})  latency {} frames removed",
            settings.sample_rate_hz,
            settings.block_frames,
            window.start,
            window.end,
            report.latency_frames
        );
    } else {
        println!("Not rendered: rejected settings");
    }
    report.print_settings();
    for diagnostic in &report.diagnostics {
        eprintln!("{diagnostic}");
    }
    let Some(analysis) = &report.analysis else {
        return;
    };
    if let Some(input) = &analysis.stimulus {
        println!(
            "  stimulus [0, {}) RMS {:.3} dBFS, peak {:.3} dBFS, crest {}  sha256 {}",
            input.normalization.end,
            input.levels.rms_dbfs,
            input.levels.peak_dbfs,
            input
                .crest_db
                .map_or_else(|| "unavailable".into(), |v| format!("{v:.3} dB")),
            input.sample_sha256
        );
    }
    if let Some(fault) = &analysis.first_non_finite {
        eprintln!(
            "non_finite_output: first invalid sample on {} at frame {} (raw frame {})",
            fault.channel, fault.frame, fault.raw_frame
        );
    }
    for row in &analysis.channels {
        print!("{}: ", row.channel);
        if !row.input.silent {
            print!(
                "input peak {:.3} RMS {:.3} dBFS DC {:+.3e} → ",
                row.input.peak_dbfs, row.input.rms_dbfs, row.input.dc_offset
            );
        }
        match row.output {
            None => print!(
                "invalid output ({} non-finite samples)",
                row.non_finite_count
            ),
            Some(levels) if levels.silent => print!("silent (peak 0, RMS 0, DC 0)"),
            Some(levels) => print!(
                "peak {:.3} RMS {:.3} dBFS DC {:+.3e}",
                levels.peak_dbfs, levels.rms_dbfs, levels.dc_offset
            ),
        }
        if let Some(gain) = row.gain_db {
            print!("  gain {gain:+.3} dB");
        }
        println!();
    }
    analysis.print_timing();
    if let (Some(fft), Some(spectrum)) = (&report.plan.fft, &analysis.spectrum) {
        spectrum.print(fft);
    }
    if let Some(imd) = &analysis.imd {
        imd.print();
    }
    if let Some(foldback) = &analysis.foldback {
        foldback.print();
    }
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

#[cfg(test)]
mod tests {
    use super::{Document, Format, Report};
    use dspr::probe::{self, EffectiveParameter, Layout, Plan, Plugin, Probe, Settings};
    use serde_json::{Value, json};
    use std::sync::LazyLock;

    static MEASURE: LazyLock<jsonschema::Validator> = LazyLock::new(|| {
        let schema = include_str!("../docs/src/measure-v1.schema.json");
        jsonschema::validator_for(&serde_json::from_str(schema).unwrap()).unwrap()
    });

    fn settings() -> Settings {
        Settings {
            sample_rate_hz: 48_000,
            block_frames: 64,
            layout: Layout::Stereo,
            settle_ms: 0.0,
            measure_ms: 10.0,
        }
    }

    fn measurement(probe: Probe, fault_frame: Option<usize>) -> Value {
        let plan = Plan::new(settings(), probe).unwrap();
        let input = plan.stimulus(0).unwrap();
        let mut output = [input.clone(), input.clone()];
        if let Some(frame) = fault_frame {
            output[1][frame] = f32::NAN;
        }
        let analysis = probe::analyze(&plan, &input, &output, 0, 0).unwrap();
        let report = probe::Report {
            tool_version: env!("CARGO_PKG_VERSION"),
            host_version: "synthetic",
            os: std::env::consts::OS,
            cpu: std::env::consts::ARCH,
            plugin: Plugin {
                bundle: "PassThrough.vst3".into(),
                format: Format::Vst3,
                class_id: "01".repeat(16),
                name: "PassThrough".into(),
                plugin_version: None,
                binary_sha256: "a".repeat(64),
            },
            parameters: vec![EffectiveParameter {
                id: 0,
                title: "Gain".into(),
                editable: true,
                effective_normalized: Some(1.0),
                display: Some("0 dB".into()),
                setting: None,
                first_mismatch: None,
            }],
            sample_format: "float32",
            plan,
            latency_frames: 0,
            analysis: Some(analysis),
            diagnostics: vec![],
            rejection: None,
        };
        let text = serde_json::to_string(&Document {
            version: 1,
            report: Report::Measure(Box::new(report)),
            artifacts: None,
        })
        .unwrap();
        let doc: Value = serde_json::from_str(&text).unwrap();
        MEASURE.validate(&doc).unwrap();
        doc
    }

    #[test]
    fn tone_document_matches_v1_schema() {
        let tone = Probe::Tone {
            frequency_hz: 1000.0,
            level_dbfs_peak: -18.0,
        };
        let mut doc = measurement(tone, None);
        assert_eq!(doc["channels"][0]["gain_db"], 0.0);
        doc["version"] = json!(2);
        assert!(!MEASURE.is_valid(&doc));
    }

    #[test]
    fn silence_document_matches_v1_schema() {
        let mut doc = measurement(Probe::Silence, None);
        assert_eq!(doc["channels"][0]["output"]["silent"], true);
        doc["channels"][0]["output"]["rms_dbfs"] = json!(0);
        assert!(!MEASURE.is_valid(&doc));
    }

    #[test]
    fn non_finite_document_matches_v1_schema() {
        let mut doc = measurement(Probe::Silence, Some(7));
        assert_eq!(doc["first_non_finite"]["channel"], "right");
        assert_eq!(doc["first_non_finite"]["raw_frame"], 7);
        doc["channels"][1]["output"] = doc["channels"][0]["output"].clone();
        assert!(!MEASURE.is_valid(&doc));
    }

    #[test]
    fn rejected_report_can_keep_completed_audio_or_omit_unrendered_channels() {
        let mut doc = measurement(Probe::Silence, Some(7));
        doc["error"] = json!({"kind":"readback_mismatch", "message":"unexpected position"});
        MEASURE.validate(&doc).unwrap();
        doc.as_object_mut().unwrap().remove("channels");
        assert!(!MEASURE.is_valid(&doc));
        doc.as_object_mut().unwrap().remove("first_non_finite");
        MEASURE.validate(&doc).unwrap();
        doc.as_object_mut().unwrap().remove("error");
        assert!(!MEASURE.is_valid(&doc));
    }
}
