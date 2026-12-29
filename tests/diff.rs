//! Saved pulse observations must be usable by the portable CLI.
#[path = "support/contract.rs"]
mod contract;

use dspr::motion::Motion;
use dspr::probe::{self, Layout, Plan, Probe, Settings};
use serde_json::{Value, json};
use std::process::Command;
use std::sync::LazyLock;

static MEASURE: LazyLock<jsonschema::Validator> =
    LazyLock::new(|| contract::validator(include_str!("../docs/src/measure-v1.schema.json")));

static DIFF: LazyLock<jsonschema::Validator> =
    LazyLock::new(|| contract::validator(include_str!("../docs/src/diff-v1.schema.json")));

fn observation(scale: f32) -> Value {
    let plan = Plan::new(
        Settings {
            sample_rate_hz: 8000,
            block_frames: 128,
            layout: Layout::Mono,
            settle_ms: 0.,
            measure_ms: 64.,
        },
        Probe::Motion(Motion {
            window_frames: 256,
            level_dbfs_peak: 0.,
        }),
    )
    .unwrap();
    let input = plan.stimulus(0).unwrap();
    let output = input.iter().map(|x| x * scale).collect();
    let analysis = probe::analyze(&plan, &input, &[output], 0, 0).unwrap();
    let mut doc = json!({
        "version": 1, "tool_version": "0.1.0", "host_version": "synthetic", "os": "macos", "cpu": "aarch64",
        "plugin": {"format":"vst3", "class_id":"01".repeat(16), "binary_sha256":"ab".repeat(32),
            "bundle":"not-installed.vst3", "name":"Test", "plugin_version":null},
        "sample_format":"float32", "latency_frames":0, "diagnostics":[],
        "editable_ids":[7], "control_edits":[],
        "parameters":[{"id":7,"title":"Gain","effective_normalized":1.0,"display":"100 units"}],
        // SHA-256 of 512 little-endian f32s: +1 at 32 and 298, zero elsewhere.
        "frames":512, "sample_sha256":"6a87631f7155674f3a3dc2648fc5a2cbcfccd794d47b576cf6f9ca5c77a6f8ee"
    });
    for fields in [json!(plan), json!(analysis)] {
        doc.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
    }
    MEASURE.validate(&doc).unwrap();
    doc
}

fn diff(reference: &Value, candidate: &Value, flags: &[&str], exit: i32) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_dspr"));
    cmd.arg("diff");
    for (name, doc) in [("reference.json", reference), ("candidate.json", candidate)] {
        let path = dir.path().join(name);
        std::fs::write(&path, serde_json::to_vec(doc).unwrap()).unwrap();
        cmd.arg(path);
    }
    let output = cmd.args(flags).arg("--json").output().unwrap();
    let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(exit), "{doc}");
    assert_eq!(doc["version"], 1);
    DIFF.validate(&doc).unwrap();
    doc
}

fn rejected(reference: &Value, candidate: &Value, flags: &[&str], field: &str) {
    let doc = diff(reference, candidate, flags, 2);
    assert!(doc.get("motion_spectrum").is_none(), "{doc}");
    assert!(
        doc["error"]["message"].as_str().unwrap().contains(field),
        "expected {field}: {doc}"
    );
}

#[test]
fn identical_levels_cannot_substitute_for_a_verified_stimulus_and_plan() {
    let reference = observation(1.);
    for (path, value, field) in [
        ("/version", json!(2), "version"),
        ("/sample_format", json!("float64"), "sample_format"),
        ("/sample_sha256", json!("ff".repeat(32)), "sample_sha256"),
        ("/settings/block_frames", json!(127), "block_frames"),
        ("/measurement/end", json!(511), "measurement"),
        ("/settling/end", json!(1), "settling"),
        ("/frames", json!(513), "frames"),
        ("/probe/level_dbfs_peak", json!(-2.), "sample_sha256"),
        ("/motion/removed_frames", json!(37), "removed_frames"),
        ("/motion/outputs/0/rows/1/frame", json!(288), "frame"),
    ] {
        let mut bad = reference.clone();
        *bad.pointer_mut(path).unwrap() = value;
        rejected(&reference, &bad, &[], field);
        if path == "/sample_sha256" {
            rejected(&bad, &bad, &[], field);
        }
    }
    let mut legacy = reference.clone();
    legacy.as_object_mut().unwrap().remove("sample_sha256");
    rejected(&legacy, &reference, &[], "sample_sha256");
}

#[test]
fn failed_compact_or_incomplete_observations_never_produce_a_score() {
    let reference = observation(1.);
    let failure = json!({"kind":"readback_mismatch", "message":"rejected"});
    rejected(
        &reference,
        &json!({"version":1, "error":failure}),
        &[],
        "error",
    );
    for (path, value, field) in [
        ("/error", failure.clone(), "error"),
        ("/artifacts", json!({"error":failure}), "error"),
        (
            "/first_non_finite",
            json!({"channel":"mono", "raw_frame":0, "frame":0}),
            "first_non_finite",
        ),
        ("/channels/0/non_finite_count", json!(1), "non_finite_count"),
        ("/channels/0/output", Value::Null, "output"),
        ("/motion/outputs/0/compact", json!(true), "compact"),
        (
            "/motion/outputs/0/rows",
            json!([reference["motion"]["outputs"][0]["rows"][0]]),
            "rows",
        ),
        (
            "/motion/outputs/0/rows/0/gain_db",
            json!(vec![0; 128]),
            "gain_db",
        ),
        (
            "/motion/outputs/0/rows/0/gain_db/0",
            json!(-121.),
            "gain_db",
        ),
        (
            "/motion/outputs/0/rows/0/gain_db/1",
            json!(1e300),
            "gain_db",
        ),
    ] {
        let mut bad = reference.clone();
        let (parent, key) = path.rsplit_once('/').unwrap();
        let target = bad.pointer_mut(parent).unwrap();
        if let Ok(index) = key.parse::<usize>() {
            target[index] = value;
        } else {
            target[key] = value;
        }
        rejected(&reference, &bad, &[], field);
    }
    for key in ["channels", "motion", "first_non_finite"] {
        let mut bad = reference.clone();
        bad.as_object_mut().unwrap().remove(key);
        rejected(&reference, &bad, &[], key);
    }
}

fn quantized_observation() -> Value {
    let mut doc = observation(1.);
    doc["control_edits"] = json!([{"id":7, "units":null, "discrete":true, "intervals":5}]);
    doc["parameters"][0]["setting"] = json!({
        "mode":"normalized", "request":"Gain=0.99", "resolved_normalized":1., "quantized":true
    });
    doc
}

#[test]
fn motion_edit_schema_requires_the_host_step_metadata() {
    let mut doc = quantized_observation();
    MEASURE.validate(&doc).unwrap();
    for key in ["discrete", "intervals"] {
        let mut bad = doc.clone();
        bad["control_edits"][0].as_object_mut().unwrap().remove(key);
        assert!(!MEASURE.is_valid(&bad), "accepted missing {key}");
    }
    for count in [json!(-1), json!(1.5), json!(4294967296_u64)] {
        doc["control_edits"][0]["intervals"] = count;
        assert!(!MEASURE.is_valid(&doc));
    }
}

#[test]
fn diff_verifies_normalized_resolution_even_when_both_captures_agree() {
    let doc = quantized_observation();
    diff(&doc, &doc, &[], 0);
    for (path, value) in [
        ("/parameters/0/setting/request", json!("Gain=0")),
        ("/parameters/0/setting/quantized", json!(false)),
        ("/control_edits/0/discrete", json!(false)),
        ("/control_edits/0/intervals", json!(0)),
        ("/control_edits/0/intervals", json!(100)),
    ] {
        let mut bad = doc.clone();
        *bad.pointer_mut(path).unwrap() = value;
        rejected(&bad, &bad, &[], "#7");
    }
    for key in ["discrete", "intervals"] {
        let mut bad = doc.clone();
        bad["control_edits"][0].as_object_mut().unwrap().remove(key);
        rejected(&bad, &bad, &[], key);
    }
}

#[test]
fn diff_allows_roundoff_but_not_half_a_discrete_step() {
    let mut doc = quantized_observation();
    doc["control_edits"][0]["intervals"] = json!(1_048_576);
    let p = &mut doc["parameters"][0];
    p["setting"]["request"] = json!("Gain=0.9999999");
    p["effective_normalized"] = json!(1.0 - 1.0 / 4_194_304.0);
    diff(&doc, &doc, &[], 0);
    doc["parameters"][0]["effective_normalized"] = json!(1.0 - 1.0 / 2_097_152.0);
    rejected(&doc, &doc, &[], "#7");
}

#[test]
fn strict_diff_needs_matching_effect_identity_and_all_editable_readbacks() {
    let reference = observation(1.);
    let mut candidate = reference.clone();
    candidate["plugin"]["binary_sha256"] = json!("cd".repeat(32));
    candidate["parameters"].as_array_mut().unwrap().push(json!({
        "id":8, "title":"Meter", "effective_normalized":null, "display":null
    }));
    let doc = diff(&reference, &candidate, &[], 0);
    assert_eq!(doc["candidate"]["plugin"], candidate["plugin"]);
    assert_eq!(doc["reference"]["editable_ids"], json!([7]));
    for (path, value, field) in [
        ("/plugin/class_id", json!("02".repeat(16)), "--map"),
        ("/plugin/format", json!("audio-unit"), "--map"),
        ("/plugin/binary_sha256", json!(""), "binary_sha256"),
        ("/editable_ids", json!([7, 7]), "editable_ids"),
        ("/editable_ids", json!([7, 19]), "editable_ids"),
        ("/parameters/0/title", json!("Rate"), "#7"),
        ("/parameters/0/display", json!("0 units"), "#7"),
        ("/parameters/0/effective_normalized", json!(0.5), "#7"),
        ("/parameters/0/effective_normalized", Value::Null, "#7"),
        ("/parameters/1/effective_normalized", json!(1.01), "#8"),
    ] {
        let mut bad = candidate.clone();
        *bad.pointer_mut(path).unwrap() = value;
        rejected(&reference, &bad, &[], field);
    }
    for key in ["editable_ids", "control_edits", "plugin", "parameters"] {
        let mut bad = reference.clone();
        bad.as_object_mut().unwrap().remove(key);
        rejected(&reference, &bad, &[], key);
    }
    let mut incomplete = reference.clone();
    incomplete["parameters"][0]
        .as_object_mut()
        .unwrap()
        .remove("display");
    rejected(&incomplete, &incomplete, &[], "display");
    let mut edited = reference.clone();
    edited["control_edits"] = json!([{"id":7, "units":"units", "discrete":false, "intervals":0}]);
    edited["parameters"][0]["setting"] = json!({"mode":"normalized", "request":"Gain=1", "resolved_normalized":1., "quantized":false});
    diff(&edited, &edited, &[], 0);
    rejected(&reference, &edited, &[], "#7");
    edited["parameters"][0]["setting"]["resolved_normalized"] = json!(0.25);
    rejected(&edited, &edited, &[], "#7");
}

#[test]
fn a_map_checks_recorded_requests_and_the_units_of_bare_readbacks() {
    let mut reference = observation(1.);
    reference["control_edits"] = json!([{"id":7, "units":"Hz", "discrete":false, "intervals":0}]);
    let p = &mut reference["parameters"][0];
    p["display"] = json!("1");
    p["setting"] = json!({"mode":"normalized", "request":"Gain=1", "resolved_normalized":1., "quantized":false});
    let mut candidate = reference.clone();
    candidate["plugin"]["class_id"] = json!("02".repeat(16));
    let map = ["--map", "normalized:Gain=1", "normalized:Gain=1"];
    diff(&reference, &candidate, &map, 0);
    let wrong = ["--map", "normalized:Gain=1", "normalized:Gain=0.5"];
    rejected(&reference, &candidate, &wrong, "map row 1");
    candidate["control_edits"][0]["units"] = json!("dB");
    rejected(&reference, &candidate, &map, "incompatible displays");
    candidate["control_edits"][0]
        .as_object_mut()
        .unwrap()
        .remove("units");
    rejected(&reference, &candidate, &map, "units");

    // An identical string may be a normalized or a display request. Never
    // treat two different kinds of edits as a single shared strict request.
    reference["control_edits"][0]["units"] = Value::Null;
    let mut display = reference.clone();
    display["parameters"][0]["setting"]["mode"] = json!("display");
    rejected(&reference, &display, &[], "mode");
}

#[test]
fn contradictory_audio_and_coverage_do_not_score() {
    let reference = observation(1.);
    let mut bad = reference.clone();
    bad["channels"][0]["output"] = observation(0.)["channels"][0]["output"].clone();
    rejected(&reference, &bad, &[], "output");
    let mut detailed = reference.clone();
    detailed["motion_options"] = json!({"input":null, "pulse_details":true});
    detailed["motion"]["outputs"][0]["coverage"] = json!({
        "total":2,"ok":2,"silent":0,"weak_input":0,"overlap":0,"invalid_audio":1,
        "delayed_detected":0,"delayed_absent":2,"delayed_unresolved":0,"suggested_window_frames":null
    });
    rejected(&reference, &detailed, &[], "coverage");
}

#[test]
fn signed_measurements_require_consistent_gates_but_do_not_gate_spectral_coverage() {
    let mut capture = observation(1.);
    let settings = serde_json::from_value::<Settings>(capture["settings"].clone()).unwrap();
    let options = dspr::motion::Options {
        min_lag_frames: Some(0),
        max_lag_frames: Some(52),
        exclude_prompt_frames: Some(3),
        ..Default::default()
    };
    let plan = Plan::new(
        settings,
        Probe::Motion(Motion {
            window_frames: 256,
            level_dbfs_peak: 0.,
        }),
    )
    .unwrap()
    .with_motion(options)
    .unwrap();
    let x = plan.stimulus(0).unwrap();
    let analysis = probe::analyze(&plan, &x, std::slice::from_ref(&x), 0, 0).unwrap();
    capture["motion"] = json!(analysis.motion);
    rejected(&capture, &capture, &[], "return_gate");
    capture["motion_options"] = json!(options);
    MEASURE.validate(&capture).unwrap();
    assert_eq!(
        capture["motion"]["outputs"][0]["rows"][0]["signed_return"]["unavailable"],
        "prompt_only"
    );
    let result = diff(&capture, &capture, &[], 0);
    assert_eq!(result["motion_spectrum"]["outputs"][0]["matched"], 258);
    assert!(result.get("traces").is_none());
    capture["motion"]["return_gate"]["max_lag_frames"] = json!(53);
    rejected(&capture, &capture, &[], "return_gate");
}

#[test]
fn oversized_files_are_rejected_before_reading_the_matrices() {
    let file = tempfile::NamedTempFile::new().unwrap();
    file.as_file().set_len(64 * 1024 * 1024 + 1).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_dspr"))
        .arg("diff")
        .arg(file.path())
        .arg(file.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let message = String::from_utf8(output.stderr).unwrap();
    assert!(
        message.contains("reference") && message.contains("64 MiB"),
        "{message}"
    );
}

#[test]
fn null_gains_remain_exclusions_and_require_a_low_coverage_diagnostic() {
    let reference = observation(1.);
    let mut candidate = observation(0.5);
    candidate["motion"]["outputs"][0]["rows"][0]["gain_db"][0] = Value::Null;
    let mut doc = diff(&reference, &candidate, &["--band-to-hz", "0"], 2);
    assert_eq!(doc["error"]["kind"], "low_coverage");
    let out = &doc["motion_spectrum"]["outputs"][0];
    assert_eq!(out["matched"], 1);
    assert_eq!(out["planned"], 2);
    assert_eq!(out["candidate"]["exclusions"]["missing_gain"], 1);
    assert_eq!(out["errors"]["worst"]["frame"], 298);
    doc.as_object_mut().unwrap().remove("error");
    assert!(!DIFF.is_valid(&doc));
}

#[test]
fn offline_half_gain_scores_the_saved_cells_without_a_plugin() {
    let doc = diff(
        &observation(1.),
        &observation(0.5),
        &["--band-from-hz", "125", "--band-to-hz", "250"],
        0,
    );
    let score = &doc["motion_spectrum"]["outputs"][0];
    assert_eq!(score["planned"], 10);
    assert_eq!(score["matched"], 10);
    assert!((score["errors"]["rms_db"].as_f64().unwrap() - 6.0206).abs() < 0.001);
    assert!((score["errors"]["worst"]["delta_db"].as_f64().unwrap() + 6.0206).abs() < 0.001);
    assert_eq!(score["windows"][1]["frame"], 298);
    assert!(doc.get("channels").is_none());
    contract::reject_missing(
        &DIFF,
        &doc,
        &[
            "/reference/parameters",
            "/candidate/plugin",
            "/motion_spectrum/outputs/0/errors/worst",
            "/settings",
            "/sample_sha256",
            "/motion_spectrum",
        ],
    );
}
