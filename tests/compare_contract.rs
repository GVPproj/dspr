//! Validate compare v1 as a consumer, without a plugin or host.
#[path = "support/contract.rs"]
mod contract;

use serde_json::{Value, json};
use std::sync::LazyLock;

static COMPARE: LazyLock<jsonschema::Validator> =
    LazyLock::new(|| contract::validator(include_str!("../docs/src/compare-v1.schema.json")));

fn remove(object: &mut Value, key: &str) -> Value {
    object.as_object_mut().unwrap().remove(key).unwrap()
}

fn artifacts() -> Value {
    json!({"report": "report.json", "settings": "settings.json", "audio": []})
}

fn reject_mutations(report: &Value, mutations: &[(&str, Value)]) {
    for (path, value) in mutations {
        let mut bad = report.clone();
        *bad.pointer_mut(path).unwrap() = value.clone();
        assert!(!COMPARE.is_valid(&bad), "accepted invalid {path}");
    }
}

fn tone() -> Value {
    let mut report: Value =
        serde_json::from_str(include_str!("../docs/src/recipes/response/report.json")).unwrap();
    let mut side = report["results"][0]["points"][0]["observation"].take();
    remove(&mut side, "version");
    side["frames"] = json!(48000);
    side["editable_ids"] = json!([0]);
    side["sample_sha256"] = json!("ab".repeat(32));
    let exact_null = |channel: &str| {
        json!({"channel": channel, "residual": {
            "peak": 0, "rms": 0, "dc_offset": 0, "silent": true, "peak_dbfs": null, "rms_dbfs": null
        }, "deltas": [
            {"metric": "peak", "unit": "linear", "value": 0},
            {"metric": "rms", "unit": "linear", "value": 0},
            {"metric": "peak_dbfs", "unit": "dB", "value": 0},
            {"metric": "rms_dbfs", "unit": "dB", "value": 0},
            {"metric": "dc_offset", "unit": "linear", "value": 0},
            {"metric": "gain_db", "unit": "dB", "value": 0}
        ]})
    };
    json!({"version": 1, "reference": side, "candidate": side,
        "channels": [exact_null("left"), exact_null("right")]})
}

#[test]
fn stereo_null_requires_complete_observations_and_ordered_results() {
    let report = tone();
    COMPARE.validate(&report).unwrap();
    reject_mutations(
        &report,
        &[
            ("/version", json!(2)),
            ("/reference/probe", json!({"type": "silence"})),
            ("/reference/sample_sha256", json!("AB".repeat(32))),
            ("/candidate/sample_sha256", json!("abc")),
            ("/candidate/frames", json!(0)),
            ("/candidate/editable_ids", json!([0, 0])),
            ("/reference/editable_ids", json!(["0"])),
            ("/channels/0/deltas/0/value", Value::Null),
            ("/channels/0/deltas/1/value", Value::Null),
            ("/channels/0/deltas/4/value", Value::Null),
            ("/candidate/settings/layout", json!("mono")),
            ("/reference/channels/1/channel", json!("left")),
            ("/channels/0/channel", json!("right")),
            ("/channels/0/residual/peak_dbfs", json!(0)),
            ("/channels/0/residual/rms", json!(0.01)),
            ("/channels/1/deltas/2/unit", json!("dBFS")),
            ("/channels/1/deltas/4/metric", json!("rms")),
            ("/channels/1/deltas/5/value", json!("0")),
        ],
    );
    for (key, value) in [("version", json!(1)), ("artifacts", artifacts())] {
        let mut bad = report.clone();
        bad["candidate"][key] = value;
        assert!(!COMPARE.is_valid(&bad), "accepted nested {key}");
    }
    for (path, key) in [
        ("", "candidate"),
        ("", "channels"),
        ("/reference", "plugin"),
        ("/reference", "frames"),
        ("/reference", "sample_sha256"),
        ("/candidate", "editable_ids"),
        ("/channels/0/deltas/0", "value"),
    ] {
        let mut bad = report.clone();
        remove(bad.pointer_mut(path).unwrap(), key);
        assert!(!COMPARE.is_valid(&bad), "accepted missing {path}/{key}");
    }
    for path in ["/channels", "/channels/1/deltas"] {
        let mut bad = report.clone();
        bad.pointer_mut(path).unwrap().as_array_mut().unwrap().pop();
        assert!(!COMPARE.is_valid(&bad), "accepted short {path}");
    }
}

#[test]
fn mapped_reports_distinguish_pins_from_unresolved_edits() {
    let mut report = tone();
    let gain = json!({"mode":"normalized", "request":"Gain=1", "id":0, "units":"units"});
    report["candidate"]["editable_ids"] = json!([0, 1]);
    report["candidate"]["parameters"].as_array_mut().unwrap().push(json!({
        "id":1, "title":"Trim", "effective_normalized":1.0, "display":null,
        "setting":{"mode":"normalized", "request":"Trim=1", "resolved_normalized":1.0, "quantized":false}
    }));
    let trim = json!({"mode":"normalized", "request":"Trim=1", "id":1, "units":null});
    report["control_map"] = json!([
        {"reference":gain, "candidate":gain},
        {"reference":null, "candidate":trim}
    ]);
    COMPARE.validate(&report).unwrap();
    reject_mutations(
        &report,
        &[
            ("/control_map", json!([])),
            ("/control_map/0/reference/id", json!(-1)),
            ("/control_map/0/reference/mode", json!("auto")),
            ("/control_map/0/reference/units", json!(1)),
            ("/control_map/1/candidate", Value::Null),
            ("/control_map/1/candidate/request", json!("")),
        ],
    );
    report["control_map"][1]["candidate"]["id"] = Value::Null;
    assert!(!COMPARE.is_valid(&report));
    remove(&mut report, "channels");
    report["error"] = json!({"kind":"invalid_parameter","message":"map row 2: unknown Trim"});
    COMPARE.validate(&report).unwrap();
    remove(&mut report["control_map"][1], "reference");
    assert!(!COMPARE.is_valid(&report));
}

#[test]
fn mono_wav_can_end_after_the_window_and_mute_has_no_db_deltas() {
    let mut report = tone();
    for name in ["reference", "candidate"] {
        let side = &mut report[name];
        side["probe"] = json!({"type": "wav"});
        side["frames"] = json!(96000);
        side["source"] = json!({"format": "float32", "frames": 96000, "encoding": "float32_le_interleaved",
            "file_sha256": "cd".repeat(32), "sample_sha256": side["sample_sha256"]});
        side["settings"]["layout"] = json!("mono");
        side["channels"].as_array_mut().unwrap().truncate(1);
        side["channels"][0]["channel"] = json!("mono");
    }
    let output = &report["reference"]["channels"][0]["output"];
    let mut row = report["channels"][0].clone();
    row["channel"] = json!("mono");
    let silence = row["residual"].take();
    row["residual"] = output.clone();
    row["deltas"][0]["value"] = json!(-output["peak"].as_f64().unwrap());
    row["deltas"][1]["value"] = json!(-output["rms"].as_f64().unwrap());
    for i in [2, 3, 5] {
        row["deltas"][i]["value"] = Value::Null;
    }
    report["channels"] = json!([row]);
    report["candidate"]["channels"][0]["output"] = silence;
    report["candidate"]["channels"][0]["gain_db"] = Value::Null;
    COMPARE.validate(&report).unwrap();
    remove(&mut report["candidate"], "source");
    assert!(!COMPARE.is_valid(&report));
}

#[test]
fn early_helper_and_rejection_errors_never_have_results() {
    let error = json!({"kind": "invalid_frequency", "message": "expected a tone below Nyquist"});
    let mut early = json!({"version": 1, "error": error});
    COMPARE.validate(&early).unwrap();
    early["artifacts"] = json!({"report": "report.json", "settings": "settings.json", "audio": []});
    COMPARE.validate(&early).unwrap();
    early["reference"] = json!({"error": error});
    assert!(!COMPARE.is_valid(&early));

    let mut report = tone();
    let rejected = json!({"kind": "readback_mismatch", "message": "unexpected Gain position"});
    report["error"] = rejected.clone();
    assert!(!COMPARE.is_valid(&report));
    let channels = remove(&mut report, "channels");
    COMPARE.validate(&report).unwrap();
    report["candidate"]["error"] = rejected;
    COMPARE.validate(&report).unwrap();
    let mut bad = report.clone();
    remove(&mut bad, "error");
    bad["channels"] = channels;
    assert!(!COMPARE.is_valid(&bad));
    remove(&mut report["candidate"], "channels");
    remove(&mut report["candidate"], "first_non_finite");
    COMPARE.validate(&report).unwrap();

    let failed = json!({"kind": "helper_crash", "message": "helper terminated"});
    report["candidate"] = json!({"error": failed});
    report["error"] = failed;
    COMPARE.validate(&report).unwrap();
    report["candidate"]["frames"] = json!(48000);
    assert!(!COMPARE.is_valid(&report));
    remove(&mut report["candidate"], "frames");
    remove(&mut report["candidate"]["error"], "message");
    assert!(!COMPARE.is_valid(&report));
}

#[test]
fn failure_wavs_belong_only_to_the_non_finite_side() {
    let mut report = tone();
    report["artifacts"] = artifacts();
    COMPARE.validate(&report).unwrap();
    let recording = |point| {
        json!({"case_index": 1, "point_index": point, "channels": ["left", "right"],
            "input": format!("case-1-point-{point}-input.wav"),
            "output": format!("case-1-point-{point}-output.wav")})
    };
    report["artifacts"]["audio"] = json!([recording(2)]);
    assert!(!COMPARE.is_valid(&report));
    report["artifacts"]["audio"] = json!([]);
    let side = &mut report["candidate"];
    side["first_non_finite"] = json!({"channel": "right", "frame": 7, "raw_frame": 7});
    let right = &mut side["channels"][1];
    right["non_finite_count"] = json!(1);
    right["output"] = Value::Null;
    right["gain_db"] = Value::Null;
    assert!(!COMPARE.is_valid(&report));
    remove(&mut report, "channels");
    report["error"] = json!({"kind": "invalid_audio", "message": "non-finite audio on right"});
    report["artifacts"]["audio"] = json!([recording(2)]);
    COMPARE.validate(&report).unwrap();
    report["artifacts"]["audio"][0]["channels"] = json!(["mono"]);
    assert!(!COMPARE.is_valid(&report));
    for point in [1, 3] {
        report["artifacts"]["audio"] = json!([recording(point)]);
        assert!(!COMPARE.is_valid(&report));
    }
    report["reference"] = report["candidate"].clone();
    report["artifacts"]["audio"] = json!([recording(1), recording(2)]);
    COMPARE.validate(&report).unwrap();
    report["artifacts"]["audio"][1]["input"] = json!("case-1-point-1-input.wav");
    assert!(!COMPARE.is_valid(&report));
}
