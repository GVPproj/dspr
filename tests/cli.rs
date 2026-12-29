use clap::Parser;
use dspr::cli::{Cli, Command as DsprCommand};
use dspr::controls::Mode;
use std::process::Command;

fn run(args: &[&str], expected: i32) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_dspr"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(expected), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn motion_rejects_unscorable_requests_before_hosting() {
    let base = ["compare", "a.vst3", "b.vst3", "motion", "--json"];
    for option in ["--output", "--band-from-hz", "--band-to-hz"] {
        let value = if option == "--output" { "left" } else { "100" };
        error(&[&base[..], &[option, value]].concat(), "invalid_metric");
    }
    let spectrum = [&base[..], &["--metric", "spectrum"]].concat();
    for (low, high) in [("1", "2"), ("10", "9"), ("0", "24001"), ("NaN", "inf")] {
        error(
            &[
                spectrum.as_slice(),
                &["--band-from-hz", low, "--band-to-hz", high],
            ]
            .concat(),
            "invalid_band",
        );
    }
    error(
        &[spectrum.as_slice(), &["--output", "mono"]].concat(),
        "invalid_layout",
    );
    error(
        &[
            spectrum.as_slice(),
            &[
                "--measure-ms",
                "50000",
                "--output",
                "left",
                "--band-to-hz",
                "1",
            ],
        ]
        .concat(),
        "spectrum_budget",
    );
    error(
        &[
            spectrum.as_slice(),
            &[
                "--min-lag-frames",
                "10",
                "--max-lag-frames",
                "50",
                "--exclude-prompt-frames",
                "5",
            ],
        ]
        .concat(),
        "invalid_metric",
    );
}

#[test]
fn help_is_available_without_a_host() {
    let top = run(&["--help"], 0);
    assert!(top.contains("scan") && top.contains("inspect"));
    assert!(top.contains("test"));
    let suite = run(&["test", "--help"], 0);
    for fragment in [
        "<SUITE>",
        "--plugin",
        "--artifacts <DIR>",
        "--json",
        "YAML",
        "working directory",
    ] {
        assert!(suite.contains(fragment), "{suite}");
    }
    let scan = run(&["scan", "--help"], 0);
    for fragment in ["[DIR]", "--json", "system", "user", "without loading"] {
        assert!(scan.contains(fragment), "{scan}");
    }
    let inspect = run(&["inspect", "--help"], 0);
    for fragment in [
        "<PLUGIN>",
        "--class-id",
        "--json",
        "helper",
        "Audio Unit controls",
    ] {
        assert!(inspect.contains(fragment), "{inspect}");
    }
}

fn error(args: &[&str], kind: &str) {
    let report: serde_json::Value = serde_json::from_str(&run(args, 2)).unwrap();
    if args.first() == Some(&"measure") {
        static SCHEMA: std::sync::LazyLock<jsonschema::Validator> =
            std::sync::LazyLock::new(|| {
                let schema = include_str!("../docs/src/measure-v1.schema.json");
                jsonschema::validator_for(&serde_json::from_str(schema).unwrap()).unwrap()
            });
        SCHEMA.validate(&report).unwrap();
    }
    assert_eq!(report["version"], 1);
    assert_eq!(report["error"]["kind"], kind);
    assert!(!report["error"]["message"].as_str().unwrap().is_empty());
}

#[test]
fn startup_timeout_is_bounded_and_available_before_or_after_a_probe() {
    let help = run(&["inspect", "--help"], 0);
    assert!(help.contains("--startup-timeout-ms <MS>"), "{help}");
    for args in [
        &["--startup-timeout-ms", "1", "inspect", "fixture.vst3"][..],
        &[
            "measure",
            "fixture.vst3",
            "tone",
            "--startup-timeout-ms",
            "300000",
        ],
    ] {
        Cli::try_parse_from(std::iter::once("dspr").chain(args.iter().copied())).unwrap();
    }
    for value in ["0", "-1", "NaN", "1.5", "300001", "18446744073709551615"] {
        error(
            &[
                "inspect",
                "missing.vst3",
                "--startup-timeout-ms",
                value,
                "--json",
            ],
            "usage",
        );
    }
}

#[test]
fn grids_validate_axes_and_aggregate_work_before_opening_a_bundle() {
    let help = run(&["grid", "--help"], 0);
    for flag in [
        "--axis",
        "normalized:",
        "--jobs",
        "--checkpoint",
        "--resume",
        "--seed",
        "--fft-length",
    ] {
        assert!(help.contains(flag), "{help}");
    }
    for (flags, kind) in [
        ("", "usage"),
        ("--axis A", "invalid_grid"),
        ("--axis A=1,,2", "invalid_parameter"),
        ("--axis normalized:A=0,1,NaN", "invalid_parameter"),
        ("--axis normalized:A=0,1.1", "invalid_parameter"),
        ("--axis normalized:A=.5,0.50", "invalid_grid"),
        ("--axis A=foo,foo", "invalid_grid"),
        ("--axis A=1 --axis normalized:title:A=0", "invalid_grid"),
        ("--axis A=1 --jobs 0", "usage"),
        ("--axis A=1 --jobs 5", "usage"),
        ("--axis A=1 --resume", "usage"),
        ("--axis A=1 --fft-length 3", "invalid_fft"),
        ("--axis A=1 --level-dbfs-rms -1", "invalid_level"),
        (
            "--axis A=1,2,3,4,5,6,7,8,9,10,11 --settle-ms 0 --measure-ms 60000",
            "invalid_grid",
        ),
        (
            "--axis A=1,2,3,4 --axis B=1,2,3,4 --fft-length 65536 --measure-ms 6000",
            "invalid_grid",
        ),
        (
            "--axis A=1,2,3,4,5 --axis B=1,2,3,4 --axis C=1,2,3,4 --axis D=1,2,3,4",
            "invalid_grid",
        ),
    ] {
        let mut args = vec!["grid", "missing.vst3", "--json"];
        args.extend(flags.split_whitespace());
        error(&args, kind);
    }
}

#[test]
fn control_probes_are_explicit_and_bounded_before_loading() {
    let help = run(&["probe", "--help"], 0);
    for text in [
        "1–32",
        "fresh instance",
        "--class-id",
        "--layout",
        "--set-normalized",
        "resolution",
    ] {
        assert!(help.contains(text), "{help}");
    }
    let mut args = vec!["probe", "missing.vst3", "--json"];
    error(&args, "invalid_parameter");
    for _ in 0..32 {
        args.extend(["--set-normalized", "Gain=0.5"]);
    }
    args.extend(["--set", "Gain=25 units"]);
    error(&args, "invalid_parameter");
    error(
        &[
            "probe",
            "missing.vst3",
            "--set-normalized",
            "Gain=NaN",
            "--json",
        ],
        "invalid_parameter",
    );
    error(
        &[
            "inspect",
            "missing.vst3",
            "--set-normalized",
            "Gain=0",
            "--json",
        ],
        "usage",
    );
    #[cfg(not(all(feature = "hosting", target_os = "macos", target_arch = "aarch64")))]
    error(&args[..args.len() - 2], "no_host");
}

#[test]
fn compare_requires_two_explicit_builds_and_a_valid_input() {
    let help = run(&["compare", "--help"], 0);
    for word in [
        "<REFERENCE>",
        "<CANDIDATE>",
        "tone",
        "wav",
        "response",
        "noise",
        "distortion",
        "--reference-class-id",
        "--candidate-class-id",
        "--map <REFERENCE> <CANDIDATE>",
        "side-only pin",
        "normalized:",
        "--artifacts",
    ] {
        assert!(help.contains(word), "{help}");
    }
    error(&["compare", "ref.vst3", "tone", "--json"], "usage");
    for (args, kind) in [
        (&["silence"][..], "usage"),
        (
            &["response", "--frequencies-hz", "1000,24000"],
            "invalid_frequency",
        ),
        (
            &[
                "response",
                "--from-hz",
                "10",
                "--to-hz",
                "200",
                "--points",
                "257",
            ],
            "invalid_grid",
        ),
        (&["noise", "--fft-length", "99"], "invalid_fft"),
        (
            &[
                "distortion",
                "--levels-dbfs-peak=-18,-6",
                "--frequency-hz",
                "1001",
            ],
            "invalid_carrier",
        ),
        (&["tone", "--frequency-hz", "24000"], "invalid_frequency"),
        (&["tone", "--set-normalized", "Gain=2"], "invalid_parameter"),
        (&["tone", "--map", "Gain=1"], "usage"),
        (&["tone", "--map", "-", "-"], "invalid_map"),
        (&["tone", "--map", "Gain", "Level=1"], "invalid_parameter"),
        (
            &["tone", "--map", "-", "normalized:Trim=NaN"],
            "invalid_parameter",
        ),
        (
            &["--set", "Gain=1", "tone", "--map", "Gain=1", "Level=1"],
            "invalid_map",
        ),
        (
            &[
                "--map",
                "Gain=1",
                "Level=1",
                "tone",
                "--set-normalized",
                "Gain=0",
            ],
            "invalid_map",
        ),
    ] {
        let mut command = vec!["compare", "a.vst3", "b.vst3", "--json"];
        command.extend(args);
        error(&command, kind);
    }
}

#[test]
fn coherent_line_probes_reject_bad_requests_before_plugin_load() {
    for (probe, flags, kind) in [
        (
            "imd",
            "--preset ccif --sample-rate-hz 40000",
            "invalid_rate",
        ),
        (
            "imd",
            "--preset ccif --level-dbfs-peak -6 --phase-a-deg 90 --phase-b-deg 90",
            "invalid_level",
        ),
        ("imd", "--level-dbfs-peak -1", "invalid_level"),
        ("imd", "--phase-a-deg NaN", "invalid_phase"),
        ("imd", "--measure-ms 1", "unresolved_window"),
        ("imd", "--measure-ms 75", "invalid_carrier"),
        ("foldback", "--frequency-hz 997", "invalid_carrier"),
        ("foldback", "--frequency-hz 24000", "invalid_carrier"),
        ("foldback", "--cutoff-hz 999", "invalid_band"),
        ("foldback", "--cutoff-hz 24000", "invalid_band"),
        ("foldback", "--level-dbfs-peak 0.01", "invalid_level"),
        ("foldback", "--level-dbfs-peak -101", "invalid_level"),
        ("foldback", "--max-order 33", "invalid_order"),
        ("foldback", "--measure-ms 2000", "invalid_fft"),
    ] {
        let mut args = vec!["measure", "missing.vst3", probe, "--json"];
        args.extend(flags.split_whitespace());
        error(&args, kind);
    }
}

#[test]
fn overrides_keep_command_line_order_across_flags_and_probe_boundaries() {
    for probe in ["tone", "silence"] {
        let cli = Cli::try_parse_from([
            "dspr",
            "measure",
            "--set-normalized=Gain=0.2",
            "local.vst3",
            "--set",
            "Mode=On",
            "--set-normalized",
            "id:7=0.5",
            probe,
            "--set=Range=Low",
            "--json",
            "--set-normalized",
            "Gain=0.4",
            "--set",
            "Mode=Off",
        ])
        .unwrap();
        assert!(cli.json);
        let DsprCommand::Measure { controls, .. } = cli.command else {
            panic!("expected measure");
        };
        let requests = controls.requests().unwrap();
        assert_eq!(
            requests
                .iter()
                .map(|r| (r.mode, r.request.as_str()))
                .collect::<Vec<_>>(),
            [
                (Mode::Normalized, "Gain=0.2"),
                (Mode::Display, "Mode=On"),
                (Mode::Normalized, "id:7=0.5"),
                (Mode::Display, "Range=Low"),
                (Mode::Normalized, "Gain=0.4"),
                (Mode::Display, "Mode=Off"),
            ]
        );
    }
}

#[test]
fn first_invalid_override_wins_even_before_the_probe() {
    let report: serde_json::Value = serde_json::from_str(&run(
        &[
            "--json",
            "measure",
            "local.vst3",
            "--set-normalized",
            "First=NaN",
            "tone",
            "--set",
            "Second",
            "--set-normalized",
            "Third=0.4",
        ],
        2,
    ))
    .unwrap();
    assert_eq!(report["error"]["kind"], "invalid_parameter");
    assert!(
        report["error"]["message"]
            .as_str()
            .unwrap()
            .contains("First=NaN")
    );
}

#[test]
fn tone_help_and_request_validation_do_not_need_a_host() {
    let help = run(&["measure", "local.vst3", "tone", "--help"], 0);
    for flag in [
        "--artifacts <DIR>",
        "--frequency-hz",
        "--level-dbfs-peak",
        "--sample-rate-hz",
        "--block-frames",
        "--layout",
        "--set-normalized",
        "--set",
        "--settle-ms",
        "--measure-ms",
        "--class-id",
        "--json",
    ] {
        assert!(help.contains(flag), "{help}");
    }
    let silence = run(&["measure", "local.vst3", "silence", "--help"], 0);
    assert!(silence.contains("--settle-ms") && !silence.contains("--frequency-hz"));
    for usage in [run(&["measure", "--help"], 0), help, silence] {
        for fragment in ["--set ", "--set-normalized", "title:", "id:", "--json"] {
            assert!(usage.contains(fragment), "{usage}");
        }
    }
    error(
        &[
            "measure",
            "local.vst3",
            "silence",
            "--frequency-hz",
            "1000",
            "--json",
        ],
        "usage",
    );
    for (flag, value, kind) in [
        ("--set", "Gain", "invalid_parameter"),
        ("--set", "=name", "invalid_parameter"),
        ("--set-normalized", "Gain=NaN", "invalid_parameter"),
        ("--frequency-hz", "24000", "invalid_frequency"),
        ("--frequency-hz", "0", "invalid_frequency"),
        ("--frequency-hz", "NaN", "invalid_frequency"),
        ("--level-dbfs-peak", "-inf", "invalid_level"),
        ("--level-dbfs-peak", "-10000", "invalid_level"),
        ("--settle-ms", "NaN", "invalid_duration"),
        ("--measure-ms", "0", "invalid_duration"),
        ("--measure-ms", "1e300", "frame_budget"),
        ("--frequency-hz", "0.001", "frame_budget"),
        ("--block-frames", "0", "usage"),
        ("--layout", "surround", "usage"),
        ("--sample-rate-hz", "0", "usage"),
    ] {
        error(
            &["measure", "local.vst3", "tone", flag, value, "--json"],
            kind,
        );
    }
}

#[test]
fn spectrum_help_and_validation_precede_plugin_loading() {
    let help = run(&["measure", "local.vst3", "spectrum", "--help"], 0);
    for unit in ["dBFS peak", "dBFS/Hz", "dBFS RMS"] {
        assert!(help.contains(unit), "{help}");
    }
    for (flag, value, kind) in [
        ("--fft-length", "3", "invalid_fft"),
        ("--fft-length", "4801", "invalid_fft"),
        ("--fft-length", "65538", "invalid_fft"),
        ("--measure-ms", "50", "unavailable_window"),
        ("--overlap-frames", "4800", "invalid_overlap"),
        ("--overlap-frames", "3601", "invalid_overlap"),
        ("--band-from-hz", "NaN", "invalid_band"),
        ("--band-to-hz", "24001", "invalid_band"),
        ("--band-to-hz", "0", "invalid_band"),
    ] {
        error(
            &["measure", "local.vst3", "spectrum", flag, value, "--json"],
            kind,
        );
    }
    error(
        &[
            "measure",
            "local.vst3",
            "spectrum",
            "--band-from-hz",
            "1",
            "--band-to-hz",
            "9",
            "--json",
        ],
        "invalid_band",
    );
}

#[test]
fn sweep_validates_the_source_capture_and_inverse_before_loading() {
    let help = run(&["measure", "local.vst3", "sweep", "--help"], 0);
    assert!(help.contains("--law") && help.contains("--regularization-db"));
    for (flag, value, kind) in [
        ("--from-hz", "0", "invalid_band"),
        ("--from-hz", "20000", "invalid_band"),
        ("--to-hz", "24000", "invalid_band"),
        ("--to-hz", "NaN", "invalid_band"),
        ("--level-dbfs-peak", "1", "invalid_level"),
        ("--measure-ms", "50", "invalid_duration"),
        ("--measure-ms", "2000", "invalid_duration"),
        ("--to-hz", "21", "invalid_duration"),
        ("--tail-frames", "0", "invalid_duration"),
        ("--fade-frames", "0", "invalid_duration"),
        ("--fade-frames", "9999999", "invalid_duration"),
        ("--regularization-db", "-150", "invalid_inverse"),
        ("--regularization-db", "NaN", "invalid_inverse"),
        ("--regularization-db", "0", "invalid_inverse"),
    ] {
        error(
            &["measure", "missing.vst3", "sweep", flag, value, "--json"],
            kind,
        );
    }
}

#[test]
fn stereo_delay_help_and_preflight() {
    let help = run(&["measure", "local.vst3", "delay", "--help"], 0);
    for term in [
        "--threshold",
        "--offset-frames",
        "ping-pong",
        "fresh instance",
    ] {
        assert!(help.contains(term), "{help}");
    }
    for (flag, value, kind) in [
        ("--layout", "mono", "invalid_layout"),
        ("--threshold", "0", "invalid_threshold"),
        ("--offset-frames", "24000", "invalid_placement"),
        ("--amplitude", "1e-50", "invalid_level"),
        ("--measure-ms", "60000", "frame_budget"),
    ] {
        error(
            &["measure", "local.vst3", "delay", flag, value, "--json"],
            kind,
        );
    }
}

#[test]
fn impulse_settings_are_checked_before_loading() {
    let help = run(&["measure", "local.vst3", "impulse", "--help"], 0);
    for flag in [
        "--offset-frames",
        "--amplitude",
        "--threshold",
        "feedback",
        "three delayed returns",
    ] {
        assert!(help.contains(flag));
    }
    for (flag, value, kind) in [
        ("--offset-frames", "24000", "invalid_placement"),
        ("--measure-ms", "0", "invalid_duration"),
        ("--measure-ms", "60000", "frame_budget"),
        ("--amplitude", "0", "invalid_level"),
        ("--amplitude", "1.00000001", "invalid_level"),
        ("--amplitude", "-1.00000001", "invalid_level"),
        ("--amplitude", "1e-50", "invalid_level"),
        ("--amplitude", "-1.1", "invalid_level"),
        ("--threshold", "NaN", "invalid_threshold"),
        ("--hold-frames", "0", "invalid_hold"),
    ] {
        error(
            &["measure", "local.vst3", "impulse", flag, value, "--json"],
            kind,
        );
    }
}

#[test]
fn modulation_help_explains_evidence_and_carrier() {
    let help = run(&["measure", "local.vst3", "modulation", "--help"], 0);
    for term in [
        "--frequency-hz",
        "--level-dbfs-peak",
        "three cycles",
        "not absolute delay",
        "--measure-ms 8000",
    ] {
        assert!(help.contains(term), "{help}");
    }
}

#[test]
fn pitch_and_compact_reject_incompatible_requests_before_loading() {
    for (flag, kind) in [
        ("--pitch", "invalid_pitch"),
        ("--compact", "invalid_compact"),
    ] {
        error(&["measure", "missing.vst3", "tone", flag, "--json"], kind);
    }

    let output = Command::new(env!("CARGO_BIN_EXE_dspr"))
        .args(["measure", "missing.vst3", "modulation", "--compact"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("invalid_compact: --compact requires --json"));
}

#[test]
fn motion_help_distinguishes_local_response_from_static_gain() {
    let help = run(&["measure", "local.vst3", "motion", "--help"], 0);
    for term in [
        "--window-frames",
        "--level-dbfs-peak",
        "local",
        "notches",
        "--measure-ms 8000",
    ] {
        assert!(help.contains(term), "{help}");
    }
}

#[test]
fn dynamics_reject_bad_levels_windows_and_frame_budgets_before_loading() {
    for (probe, flag, value, kind) in [
        // Both near misses would round to valid endpoints in f32.
        ("step", "--from", "-1.00000001", "invalid_level"),
        ("step", "--to", "1.00000001", "invalid_level"),
        ("step", "--from", "-1.1", "invalid_level"),
        ("step", "--band", "0", "invalid_band"),
        ("step", "--offset-frames", "24000", "invalid_placement"),
        ("step", "--hold-frames", "0", "invalid_hold"),
        ("motion", "--level-dbfs-peak", "-100", "invalid_level"),
        ("motion", "--window-frames", "2047", "invalid_window"),
        ("motion", "--window-frames", "128", "invalid_window"),
        ("motion", "--window-frames", "16386", "invalid_window"),
        ("motion", "--measure-ms", "40", "unavailable_window"),
        ("modulation", "--frequency-hz", "23900", "invalid_frequency"),
        ("modulation", "--frequency-hz", "20", "invalid_frequency"),
        ("modulation", "--level-dbfs-peak", "-120", "invalid_level"),
        ("modulation", "--level-dbfs-peak", "0.001", "invalid_level"),
        ("modulation", "--measure-ms", "4", "unavailable_window"),
        ("modulation", "--measure-ms", "60000", "frame_budget"),
        ("envelope", "--frequency-hz", "24000", "invalid_frequency"),
        ("envelope", "--high-dbfs-peak", "-36", "invalid_level"),
        ("envelope", "--window-frames", "47", "invalid_window"),
        ("envelope", "--repetitions", "33", "invalid_repetitions"),
        ("envelope", "--measure-ms", "14", "unavailable_window"),
        ("envelope", "--measure-ms", "60000", "frame_budget"),
    ] {
        error(
            &["measure", "local.vst3", probe, flag, value, "--json"],
            kind,
        );
    }
}

#[test]
fn noise_input_bounds_are_checked_before_loading() {
    for (flag, value, kind) in [
        ("--from-hz", "0", "invalid_band"),
        ("--from-hz", "20000", "invalid_band"),
        ("--to-hz", "24000", "invalid_band"),
        ("--to-hz", "NaN", "invalid_band"),
        ("--measure-ms", "60000", "frame_budget"),
        ("--level-dbfs-rms", "0", "invalid_level"),
        ("--level-dbfs-rms", "-1000", "invalid_level"),
    ] {
        error(
            &["measure", "local.vst3", "noise", flag, value, "--json"],
            kind,
        );
    }
}

#[test]
fn rejects_bad_requests_as_one_json_document() {
    error(&["test", "--json"], "usage");
    error(&["test", "missing-suite.yaml", "--json"], "invalid_suite");
    error(&["inspect", "--json"], "usage");
    error(&["scan", "a", "b", "--json"], "usage");
    error(&["inspect", "test.clap", "--json"], "unsupported_format");
}

#[cfg(not(all(feature = "hosting", target_os = "macos", target_arch = "aarch64")))]
#[test]
fn disabled_host_does_not_pretend_to_find_no_plugins() {
    let doc: serde_json::Value =
        serde_json::from_str(&run(&["test", "examples/gain.yaml", "--json"], 2)).unwrap();
    assert_eq!(doc["exit_code"], 2);
    assert_eq!(doc["results"].as_array().unwrap().len(), 2);
    for result in doc["results"].as_array().unwrap() {
        assert_eq!(result["status"], "environment_error");
        assert_eq!(result["observation"]["error"]["kind"], "no_host");
    }
    error(&["scan", "--json"], "no_host");
    error(&["inspect", "local.component", "--json"], "no_host");
    error(
        &["grid", "local.vst3", "--axis", "A=1,2", "--json"],
        "no_host",
    );
    for probe in [
        "tone",
        "silence",
        "step",
        "envelope",
        "modulation",
        "motion",
    ] {
        error(&["measure", "local.vst3", probe, "--json"], "no_host");
    }
}
