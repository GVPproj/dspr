//! Run after scripts/build-fixtures.sh and building the hosted host_smoke example.
#![cfg(all(feature = "hosting", target_os = "macos", target_arch = "aarch64"))]

use assert_cmd::Command;
use jsonschema::Validator;
use serde_json::{Value, json};
use std::path::Path;
use std::process::Output;
use std::sync::LazyLock;
use std::time::Duration;

#[path = "native_cli/artifacts.rs"]
mod artifacts;
#[path = "native_cli/compare.rs"]
mod compare;
#[path = "support/contract.rs"]
mod contract;
#[path = "native_cli/control_probe.rs"]
mod control_probe;
#[path = "native_cli/curves.rs"]
mod curves;
#[path = "native_cli/delay.rs"]
mod delay;
#[path = "native_cli/diff.rs"]
mod diff;
#[path = "native_cli/distortion.rs"]
mod distortion;
#[path = "native_cli/dynamics.rs"]
mod dynamics;
#[path = "native_cli/grid.rs"]
mod grid;
#[path = "native_cli/lines.rs"]
mod lines;
#[path = "native_cli/measure.rs"]
mod measure;
#[path = "native_cli/modulation.rs"]
mod modulation;
#[path = "native_cli/motion.rs"]
mod motion;
#[path = "native_cli/regression.rs"]
mod regression;
#[path = "native_cli/render.rs"]
mod render;
#[path = "support/render.rs"]
mod render_contract;
#[path = "native_cli/smoke.rs"]
mod smoke;
#[path = "native_cli/startup.rs"]
mod startup;
#[path = "native_cli/steps.rs"]
mod steps;
#[path = "native_cli/suite.rs"]
mod suite;
#[path = "native_cli/sweep.rs"]
mod sweep;
#[path = "native_cli/trajectory.rs"]
mod trajectory;
#[path = "native_cli/wav.rs"]
mod wav;
#[path = "support/wav.rs"]
mod wav_fixture;

const DSPR: &str = env!("CARGO_BIN_EXE_dspr");
const VST: &str = "target/fixtures/plughost-test-delay.vst3";
const VST37: &str = "target/fixtures/delay37/plughost-test-delay.vst3";
const AU: &str = "target/fixtures/plughost-test-au.component";
const MULTI: &str = "target/fixtures/multi/plughost-test-delay.vst3";
const MIXED: &str = "target/fixtures/mixed/plughost-test-delay.vst3";
const DELAY37_ID: &str = "706C7567686F737444656C6179000102";
const INSTRUMENT: &str = "target/fixtures/instrument/plughost-test-delay.vst3";

static CATALOG: LazyLock<Validator> =
    LazyLock::new(|| schema(include_str!("../docs/src/catalog-v1.schema.json")));
static SMOKE: LazyLock<Validator> =
    LazyLock::new(|| schema(include_str!("../docs/src/host-smoke-v1.schema.json")));

fn schema(source: &str) -> Validator {
    jsonschema::validator_for(&serde_json::from_str(source).unwrap()).unwrap()
}

fn parameter(parameters: &Value, id: u64) -> &Value {
    parameters
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == id)
        .unwrap_or_else(|| panic!("missing parameter #{id}: {parameters}"))
}

fn install_delay_fixture(temp: &tempfile::TempDir, source: &str) -> std::path::PathBuf {
    let bundle = temp.path().join("plughost-test-delay.vst3");
    // Match build-fixtures.sh: reuse the path, not the signed executable's inode.
    // Overwriting a still-open binary can make macOS kill the next loader.
    if bundle.exists() {
        std::fs::remove_dir_all(&bundle).unwrap();
    }
    run(Command::new("cp").args(["-R", source]).arg(&bundle), 0);
    bundle
}

fn smoke() -> Command {
    Command::new(Path::new(DSPR).with_file_name("examples/host_smoke"))
}

fn output(cmd: &mut Command, exit: i32) -> Output {
    let seconds = if cmd.get_program() == DSPR { 15 } else { 10 };
    let output = cmd.timeout(Duration::from_secs(seconds)).output().unwrap();
    assert_eq!(output.status.code(), Some(exit), "{cmd:?}: {output:?}");
    output
}

fn run(cmd: &mut Command, exit: i32) -> String {
    String::from_utf8(output(cmd, exit).stdout).unwrap()
}

fn report(cmd: &mut Command, exit: i32) -> Value {
    report_with_log(cmd, exit).0
}

fn report_with_log(cmd: &mut Command, exit: i32) -> (Value, String) {
    let result = output(cmd.arg("--json"), exit);
    let doc: Value = serde_json::from_slice(&result.stdout).unwrap();
    let log = String::from_utf8_lossy(&result.stderr).into_owned();
    assert_eq!(doc["version"], 1);
    if cmd.get_program() == DSPR {
        CATALOG.validate(&doc).unwrap();
        assert_eq!(doc.get("error").is_some(), exit != 0);
        if doc.get("effects").is_some() {
            assert!(!log.contains("plugin Error:"), "{log}");
        }
    } else {
        SMOKE.validate(&doc).unwrap();
        if doc.get("error").is_some() {
            assert!(matches!(exit, 1..=3));
        } else {
            assert!(matches!(exit, 0 | 1));
            assert_eq!(doc["passed"], exit == 0);
        }
    }
    (doc, log)
}

#[test]
#[ignore = "requires native fixtures"]
fn catalog_schema_rejects_invalid_versions_and_incomplete_inspection_data() {
    for (args, exit) in [
        (["scan", "target/fixtures/half"], 0),
        (["inspect", VST], 0),
        (["inspect", AU], 0),
        (["inspect", MULTI], 0),
        (["inspect", MIXED], 0),
        (["inspect", "test.clap"], 2),
        (
            ["inspect", "target/fixtures/plughost-test-hang-on-scan.vst3"],
            3,
        ),
    ] {
        let (mut doc, log) = report_with_log(Command::new(DSPR).args(args), exit);
        if args[0] == "inspect" && exit == 0 {
            let mut invalid = doc.clone();
            invalid["effects"][0]["layout_probes"] = json!({});
            assert!(!CATALOG.is_valid(&invalid));
            let mut invalid = doc.clone();
            invalid["unsupported_classes"] = json!([{}]);
            assert!(!CATALOG.is_valid(&invalid));
        }
        if exit == 3 {
            assert_eq!(doc["error"]["kind"], "helper_timeout");
            assert!(log.contains("fixture fault pid="), "{log}");
        }
        doc["version"] = json!(2);
        assert!(!CATALOG.is_valid(&doc));
    }
}

#[test]
#[ignore = "requires native fixtures and host_smoke"]
fn scan_keeps_distinct_builds_without_executing_either() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let vendor = root.join("Vendor with spaces/Nested");
    std::fs::create_dir_all(&vendor).unwrap();
    let mut expected = Vec::new();
    for (dir, latency) in [(vendor, 480), (root.clone(), 37)] {
        let source = if latency == 480 { VST } else { VST37 };
        let bundle = dir.join("plughost-test-delay.vst3");
        run(Command::new("cp").args(["-R", source]).arg(&bundle), 0);
        // Both paths render independently before any scan, despite identical class IDs.
        let result = report(smoke().arg(&bundle), 0);
        assert_eq!(result["bundle"], json!(bundle));
        assert_eq!(result["renders"][0]["latency_frames"], latency);
        expected.push(bundle);
    }
    std::fs::create_dir_all(root.join("backup.vst3.old/nested.component")).unwrap();
    let sentinel = root.join("loaded");
    let mut scan = Command::new(DSPR);
    scan.env("DSPR_LOAD_SENTINEL", &sentinel)
        .arg("scan")
        .arg(&root);
    let human = run(&mut scan, 0);
    let result = report(&mut scan, 0);
    let candidates = result["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 2);
    for (item, bundle) in candidates.iter().zip(&expected) {
        assert_eq!(item["bundle"], json!(bundle));
        assert_eq!(item["format"], "vst3");
        assert_eq!(item["status"], "missing_metadata");
        assert_eq!(item["version"], "1.0.0"); // Info.plist is available without moduleinfo.json
        assert!(human.contains(&bundle.display().to_string()));
    }
    assert!(human.contains("vst3  missing_metadata"));
    assert!(!sentinel.exists());
    // A broken sentinel must not give us a false pass.
    report(
        Command::new(DSPR)
            .env("DSPR_LOAD_SENTINEL", &sentinel)
            .arg("inspect")
            .arg(&expected[0]),
        0,
    );
    assert!(sentinel.exists());
    let bad = report(Command::new(DSPR).arg("scan").arg(root.join("missing")), 2);
    assert_eq!(bad["error"]["kind"], "invalid_directory");
}

#[test]
#[ignore = "requires native fixtures"]
fn inspect_reports_native_values_without_guessing_units_or_support() {
    for (bundle, format, version, value) in [
        (VST, "vst3", "0.0.0", 1.0),
        (AU, "audio-unit", "1.0.0", 0.5),
    ] {
        let doc = report(Command::new(DSPR).args(["inspect", bundle]), 0);
        assert_eq!(doc["format"], format);
        assert_eq!(
            doc["bundle"],
            json!(Path::new(bundle).canonicalize().unwrap())
        );
        let effect = &doc["effects"][0];
        assert_eq!(effect["plugin_version"], version);
        assert_eq!(effect["main_input_layout"], "stereo");
        assert_eq!(effect["main_output_layout"], "stereo");
        let probes = &effect["layout_probes"];
        assert_eq!(probes["sample_rate_hz"], 48000);
        assert_eq!(probes["block_frames"], 512);
        assert_eq!(probes["stereo"], "supported");
        assert_eq!(probes["mono"], "unsupported");
        let gain = &effect["parameters"][0];
        assert_eq!(gain["id"], 0);
        assert_eq!(gain["title"], "Gain");
        assert_eq!(gain["normalized"], value);
        assert_eq!(gain["editable"], true);
        assert_eq!(gain["automatable"], true);
        assert_eq!(gain["bypass"], false);
        if bundle == AU {
            assert!(gain["default_normalized"].is_null());
            assert_eq!(gain["units"], "Gain");
        } else {
            assert_eq!(gain["units"], "units");
            assert_eq!(gain["default_normalized"], 1.0);
            assert_eq!(gain["display"], "100.000 units");
            assert_eq!(gain["format_value"], "supported");
            assert_eq!(gain["parse_display"], "supported");
            let state = &effect["parameters"][1];
            assert_eq!(state["editable"], false);
            assert_eq!(state["discrete"], true);
            assert!(state["units"].is_null());
            assert!(state["display"].is_null());
            assert_eq!(state["format_value"], "unsupported");
            assert_eq!(state["parse_display"], "unknown");
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn inspect_distinguishes_parameterless_au_from_discovery_failure() {
    let inspect = |variant: &str, exit| {
        let bundle = format!("target/fixtures/{variant}/plughost-test-au.component");
        report(Command::new(DSPR).args(["inspect", &bundle]), exit)
    };
    let empty = inspect("parameterless", 0);
    assert_eq!(empty["effects"][0]["layout_probes"]["stereo"], "supported");
    assert_eq!(empty["effects"][0]["parameters"], json!([]));

    let refused = inspect("no-layout", 2);
    assert_eq!(refused["error"]["kind"], "unsupported_effect");
    assert!(refused.get("effects").is_none());

    let failure = inspect("read-failure", 3);
    assert_eq!(failure["error"]["kind"], "helper_crashed");
    assert!(failure.get("effects").is_none());
}

#[test]
#[ignore = "requires native fixtures and host_smoke"]
fn choose_each_effect_by_id_and_read_bounded_discrete_labels() {
    let doc = report(Command::new(DSPR).args(["inspect", MULTI]), 0);
    let effects = doc["effects"].as_array().unwrap();
    assert_eq!(effects.len(), 2);
    let human = run(Command::new(DSPR).args(["inspect", MULTI]), 0);
    for fragment in [
        "unsupported",
        "unknown",
        "mono=unsupported stereo=supported",
        "0=Alpha",
        "1=Foxtrot",
        "incomplete",
        "--class-id",
    ] {
        assert!(human.contains(fragment));
    }
    for (effect, latency) in effects.iter().zip([480, 37]) {
        let id = effect["class_id"].as_str().unwrap();
        assert!(human.contains(id));
        let selected = report(
            Command::new(DSPR).args(["inspect", MULTI, "--class-id", id]),
            0,
        );
        assert_eq!(selected["effects"], json!([effect]));
        let result = report(smoke().args(["--class-id", id, MULTI]), 0);
        assert_eq!(result["class_id"], id);
        assert_eq!(result["renders"][0]["latency_frames"], latency);
        assert_eq!(result["passed"], true);
    }
    let selector = &effects[0]["parameters"][11];
    assert_eq!(selector["intervals"], 5);
    assert_eq!(selector["choices_complete"], true);
    assert_eq!(
        selector["choices"],
        json!([
            {"normalized": 0.0, "label": "Alpha"},
            {"normalized": 0.2, "label": "Bravo"},
            {"normalized": 0.4, "label": "Charlie"},
            {"normalized": 0.6, "label": "Delta"},
            {"normalized": 0.8, "label": "Echo"},
            {"normalized": 1.0, "label": "Foxtrot"}
        ])
    );
    assert_eq!(effects[1]["class_id"], DELAY37_ID);
    let large = &effects[0]["parameters"][12];
    assert_eq!(large["intervals"], 512);
    assert_eq!(large["choices"].as_array().unwrap().len(), 64);
    assert_eq!(large["choices_complete"], false);
}

#[test]
#[ignore = "requires native fixtures and host_smoke"]
fn missing_main_input_does_not_hide_a_usable_sibling() {
    let doc = report(Command::new(DSPR).args(["inspect", MIXED]), 0);
    assert_eq!(doc["effects"].as_array().unwrap().len(), 1);
    assert_eq!(doc["unsupported_classes"].as_array().unwrap().len(), 1);
    let id = doc["effects"][0]["class_id"].as_str().unwrap();
    assert_eq!(id, DELAY37_ID);
    let skipped = &doc["unsupported_classes"][0];
    let other = skipped["class_id"].as_str().unwrap();
    assert_ne!(id, other);
    assert!(skipped["reason"].as_str().unwrap().contains("main audio"));
    let human = run(Command::new(DSPR).args(["inspect", MIXED]), 0);
    for fragment in [id, other, "--class-id", "main audio"] {
        assert!(human.contains(fragment), "{human}");
    }
    let rejected = report(
        Command::new(DSPR).args(["inspect", MIXED, "--class-id", other]),
        2,
    );
    assert_eq!(rejected["error"]["kind"], "unsupported_effect");
    report(smoke().args([MIXED, "--class-id", other]), 2);
    assert_eq!(
        report(smoke().arg(MIXED), 2)["error"]["kind"],
        "ambiguous_class"
    );
    let render = report(smoke().args([MIXED, "--class-id", id]), 0);
    assert_eq!(render["renders"][0]["latency_frames"], 37);
}

#[test]
#[ignore = "requires native fixtures and host_smoke"]
fn never_render_a_fallback_class() {
    let ambiguous = report(smoke().arg(MULTI), 2);
    assert_eq!(ambiguous["error"]["kind"], "ambiguous_class");
    for (args, kind) in [
        (&[MULTI, "--class-id", "bad"][..], "unknown_class"),
        (&[INSTRUMENT][..], "unsupported_effect"),
    ] {
        let inspect = report(Command::new(DSPR).arg("inspect").args(args), 2);
        assert_eq!(inspect["error"]["kind"], kind);
        let render = report(smoke().args(args), 2);
        assert_eq!(render["error"]["kind"], kind);
    }
}
