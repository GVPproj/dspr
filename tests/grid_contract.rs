//! Consume grid v1 without a host or plugin. Only the early error needs the CLI.
#[path = "support/contract.rs"]
mod contract;

use dspr::noise::{Color, Noise};
use dspr::probe::{Layout, Plan, Probe, Settings, analyze};
use dspr::spectrum::{Options, Window};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::process::Command;
use std::sync::LazyLock;

static GRID: LazyLock<jsonschema::Validator> =
    LazyLock::new(|| contract::validator(include_str!("../docs/src/grid-v1.schema.json")));

fn reject_mutations(report: &Value, mutations: &[(&str, Value)]) {
    for (path, value) in mutations {
        let mut bad = report.clone();
        *bad.pointer_mut(path).unwrap() = value.clone();
        assert!(!GRID.is_valid(&bad), "accepted {path} = {value}");
    }
}

// For these particular outcomes every field in the example is required.
fn check_exact_fields(report: &Value, paths: &[&str]) {
    GRID.validate(report).unwrap();
    for path in paths {
        for key in report.pointer(path).unwrap().as_object().unwrap().keys() {
            let mut bad = report.clone();
            let object = bad.pointer_mut(path).unwrap().as_object_mut().unwrap();
            object.remove(key);
            assert!(!GRID.is_valid(&bad), "accepted missing {path}/{key}");
        }
        let mut bad = report.clone();
        bad.pointer_mut(path).unwrap()["extra"] = json!(true);
        assert!(!GRID.is_valid(&bad), "accepted extra field at {path}");
    }
}

fn half_gain(layout: Layout) -> Value {
    let settings = Settings {
        sample_rate_hz: 48_000,
        block_frames: 512,
        layout,
        settle_ms: 0.0,
        measure_ms: 250.0,
    };
    let noise = Noise {
        color: Color::White,
        seed: 42,
        from_hz: 20.0,
        to_hz: 20_000.0,
        level_dbfs_rms: -18.0,
    };
    // Four overlapping Hann segments, with just the 1 kHz center in band.
    let plan = Plan::new(settings, Probe::Noise(noise))
        .unwrap()
        .with_fft(Options {
            fft_length: 4800,
            window: Window::Hann,
            overlap_frames: 2400,
            band_from_hz: 999.0,
            band_to_hz: Some(1001.0),
        })
        .unwrap();
    let input = plan.stimulus(0).unwrap();
    let half: Vec<_> = input.iter().map(|x| x * 0.5).collect();
    let outputs = vec![half; layout.channels().len()];
    let analysis = analyze(&plan, &input, &outputs, 0, 0).unwrap();
    let spectrum = analysis.spectrum.unwrap();
    let mut rows = Vec::new();
    for output in spectrum.outputs {
        rows.extend(dspr::grid::rows(
            1,
            output.channel,
            &output.response.unwrap(),
        ));
    }
    json!({
        "version": 1, "experiment": {
            "tool_version": "test", "tool_sha256": "ab".repeat(32), "host_version": "synthetic",
            "os": "test", "cpu": "test", "sample_format": "float32",
            "plugin": {"bundle": "Gain.vst3", "format": "vst3", "class_id": "gain", "name": "Gain",
                "plugin_version": null, "binary_sha256": "cd".repeat(32)},
            "starting_parameters": [{"id": 0, "title": "Gain", "effective_normalized": 1, "display": "100%"}],
            "settings": plan.settings, "probe": plan.probe, "settling": plan.settling,
            "measurement": plan.measurement, "fft": plan.fft, "stimulus": analysis.stimulus
        },
        "points": [{
            "index": 1, "id": "ef".repeat(32), "exit_code": 0,
            "requests": [{"mode": "normalized", "request": "Gain=0.5"}],
            "observation": {
                "parameters": [{"id": 0, "title": "Gain", "effective_normalized": 0.5, "display": "50%",
                    "setting": {"mode": "normalized", "request": "Gain=0.5", "resolved_normalized": 0.5, "quantized": false, "units": "%"}}],
                "latency_frames": 0, "diagnostics": [], "channels": analysis.channels,
                "first_non_finite": analysis.first_non_finite, "estimator": spectrum.estimator
            }
        }],
        "columns": ["point_index", "channel", "bin", "frequency_hz", "real", "imaginary", "gain_db", "coherence", "unavailable"],
        "rows": rows, "exit_code": 0
    })
}

#[test]
fn half_gain_has_a_complex_transfer_per_channel_and_one_shared_experiment() {
    let report = half_gain(Layout::Stereo);
    check_exact_fields(
        &report,
        &[
            "",
            "/experiment",
            "/points/0",
            "/points/0/requests/0",
            "/points/0/observation",
            "/points/0/observation/parameters/0",
            "/points/0/observation/parameters/0/setting",
        ],
    );
    assert_eq!(report["experiment"]["fft"]["segments"], 4);
    let rows = report["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for (row, channel) in rows.iter().zip(["left", "right"]) {
        assert_eq!(row[0], 1);
        assert_eq!(row[1], channel);
        assert_eq!(row[2], 100);
        assert_eq!(row[3], 1000.0);
        assert!((row[4].as_f64().unwrap() - 0.5).hypot(row[5].as_f64().unwrap()) < 1e-6);
        assert!((row[6].as_f64().unwrap() + 6.0206).abs() < 0.0001);
        assert!((row[7].as_f64().unwrap() - 1.0).abs() < 1e-6);
        assert!(row[8].is_null());
    }
    reject_mutations(
        &report,
        &[
            ("/version", json!(2)),
            ("/experiment/tool_sha256", json!("AB".repeat(32))),
            ("/experiment/probe", json!({"type": "silence"})),
            ("/experiment/fft/fft_length", json!(3)),
            ("/experiment/stimulus/channels", json!(["mono"])),
            (
                "/experiment/starting_parameters/0/effective_normalized",
                json!(2),
            ),
            ("/points", json!([])),
            ("/points/0/index", json!(0)),
            ("/points/0/index", json!(257)),
            ("/points/0/id", json!("abc")),
            ("/points/0/id", json!("FF".repeat(32))),
            ("/points/0/requests", json!([])),
            ("/points/0/requests/0/mode", json!("auto")),
            ("/points/0/requests/0/request", json!(0.5)),
            (
                "/points/0/observation",
                json!({"parameters": [], "latency_frames": 0, "diagnostics": []}),
            ),
            ("/points/0/observation/parameters", json!([])),
            (
                "/points/0/observation/parameters/0/effective_normalized",
                Value::Null,
            ),
            ("/points/0/observation/parameters/0/setting/units", json!(1)),
            ("/points/0/observation/channels/0/channel", json!("right")),
            ("/points/0/observation/estimator/min_segments", json!(1)),
            ("/exit_code", json!(1)),
        ],
    );
}

#[test]
fn rows_have_fixed_coordinates_and_nullable_transfer_only_for_known_gaps() {
    let mut report = half_gain(Layout::Mono);
    GRID.validate(&report).unwrap();
    let row = report["rows"][0].as_array().unwrap();
    let mut long = row.clone();
    long.push(Value::Null);
    reject_mutations(
        &report,
        &[
            ("/columns/4", json!("gain_db")),
            ("/rows", json!([])),
            ("/rows/0", json!(row[..8])),
            ("/rows/0", json!(long)),
            ("/rows/0/0", json!(0)),
            ("/rows/0/0", json!(257)),
            ("/rows/0/1", json!("left")),
            ("/rows/0/2", json!(1.5)),
            ("/rows/0/3", json!(-1)),
            ("/rows/0/4", Value::Null),
            ("/rows/0/5", json!("0")),
            ("/rows/0/6", Value::Null),
            ("/rows/0/7", Value::Null),
            ("/rows/0/7", json!(0.89)),
            ("/rows/0/7", json!(1.01)),
            ("/rows/0/8", json!("silent_output")),
        ],
    );
    for reason in [
        "too_few_segments",
        "outside_source_band",
        "below_input_floor",
        "silent_output",
    ] {
        report["rows"][0] = json!([1, "mono", 100, 1000, null, null, null, null, reason]);
        GRID.validate(&report).unwrap();
    }
    reject_mutations(
        &report,
        &[
            ("/rows/0/4", json!(0)),
            ("/rows/0/5", json!(0)),
            ("/rows/0/6", json!(0)),
            ("/rows/0/7", json!(0.5)),
            ("/rows/0/8", json!("invalid_audio")),
            ("/rows/0/8", Value::Null),
        ],
    );
    report["rows"][0][7] = json!(0.89);
    report["rows"][0][8] = json!("low_coherence");
    GRID.validate(&report).unwrap();
    reject_mutations(
        &report,
        &[
            ("/rows/0/7", json!(0.9)),
            ("/rows/0/7", json!(-0.1)),
            ("/rows/0/7", Value::Null),
        ],
    );
}

#[test]
fn scalar_grids_preflight_the_carrier_and_reject_noise_or_fft_options() {
    for (flags, kind) in [
        ("--scalar pitch-hz --frequency-hz 10", "invalid_frequency"),
        ("--scalar pitch-hz,pitch-hz", "invalid_grid"),
        ("--scalar gain-db --fft-length 4800", "usage"),
        ("--scalar pitch-cents --seed 42", "usage"),
        ("--level-dbfs-peak -18", "usage"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_dspr"))
            .args(["grid", "--json", "missing.vst3", "--axis", "Gain=1"])
            .args(flags.split_whitespace())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["error"]["kind"], kind, "{flags}");
        GRID.validate(&report).unwrap();
    }
}

#[test]
fn invalid_axis_fails_before_loading_and_has_no_grid() {
    let output = Command::new(env!("CARGO_BIN_EXE_dspr"))
        .args(["grid", "--json", "missing.vst3", "--axis", "Gain"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let mut report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["error"]["kind"], "invalid_grid");
    check_exact_fields(&report, &["", "/error"]);
    report["rows"] = json!([]);
    assert!(!GRID.is_valid(&report));
}

#[test]
fn mismatched_readback_can_fail_before_or_after_analysis_but_never_succeed() {
    let mut report = half_gain(Layout::Mono);
    report["points"][0]["observation"]["parameters"][0]["first_mismatch"] =
        json!({"processed_frames": 0, "effective_normalized": 1, "display": "100%"});
    assert!(!GRID.is_valid(&report));
    report["points"][0]["error"] = json!({"kind": "readback_mismatch", "message": "Gain changed"});
    report["points"][0]["exit_code"] = json!(2);
    report["exit_code"] = json!(2);
    report["rows"] = json!([]);
    GRID.validate(&report).unwrap();
    let observation = report["points"][0]["observation"].as_object_mut().unwrap();
    let estimator = observation.remove("estimator").unwrap();
    observation.remove("channels");
    observation.remove("first_non_finite");
    check_exact_fields(&report, &["/points/0/observation", "/points/0/error"]);
    for (field, value) in [("first_non_finite", Value::Null), ("estimator", estimator)] {
        let mut bad = report.clone();
        bad["points"][0]["observation"][field] = value;
        assert!(!GRID.is_valid(&bad), "accepted standalone {field}");
    }
}

#[test]
fn non_finite_audio_keeps_evidence_and_requires_an_error_without_rows() {
    let mut report = half_gain(Layout::Stereo);
    let observation = &mut report["points"][0]["observation"];
    observation["first_non_finite"] = json!({"channel": "right", "frame": 7, "raw_frame": 7});
    let right = &mut observation["channels"][1];
    right["non_finite_count"] = json!(1);
    right["output"] = Value::Null;
    right["gain_db"] = Value::Null;
    assert!(!GRID.is_valid(&report));
    report["exit_code"] = json!(1);
    report["points"][0]["exit_code"] = json!(1);
    report["points"][0]["error"] = json!({"kind": "non_finite_output", "message": "bad sample"});
    assert!(!GRID.is_valid(&report));
    report["rows"] = json!([]);
    GRID.validate(&report).unwrap();
    reject_mutations(
        &report,
        &[
            ("/points/0/observation/first_non_finite", Value::Null),
            (
                "/points/0/observation/first_non_finite/channel",
                json!("left"),
            ),
            ("/exit_code", json!(0)),
        ],
    );
    report["points"][0].as_object_mut().unwrap().remove("error");
    assert!(!GRID.is_valid(&report));
}

#[test]
fn failures_still_count_towards_the_point_and_request_limits() {
    let mut report = half_gain(Layout::Mono);
    let points = (1..=256)
        .map(|index| {
            json!({"index": index, "id": format!("{index:064x}"), "exit_code": 2,
                "requests": [{"mode": "display", "request": format!("Gain={index} dB")}],
                "error": {"kind": "invalid_parameter", "message": "out of range"}})
        })
        .collect();
    report["points"] = Value::Array(points);
    report["exit_code"] = json!(2);
    report["rows"] = json!([]);
    GRID.validate(&report).unwrap();
    let points = report["points"].as_array_mut().unwrap();
    points.push(points[0].clone());
    assert!(!GRID.is_valid(&report));

    report["points"].as_array_mut().unwrap().truncate(1);
    let requests = (1..=16)
        .map(|id| json!({"mode": "display", "request": format!("id:{id}=1 dB")}))
        .collect();
    report["points"][0]["requests"] = Value::Array(requests);
    GRID.validate(&report).unwrap();
    let requests = report["points"][0]["requests"].as_array_mut().unwrap();
    requests.push(json!({"mode": "display", "request": "id:17=1 dB"}));
    assert!(!GRID.is_valid(&report));
}

// Draft 2020-12 cannot join separate arrays. After schema validation,
// check each requested edit and the one-based row keys against the points.
fn evidence_matches_points(report: &Value) -> bool {
    let points = report["points"].as_array().unwrap();
    let mut successful = HashSet::new();
    for (i, point) in points.iter().enumerate() {
        if point["index"] != i + 1 {
            return false;
        }
        if point["exit_code"] == 0 {
            let parameters = point["observation"]["parameters"].as_array().unwrap();
            for request in point["requests"].as_array().unwrap() {
                if !parameters.iter().any(|p| {
                    p["setting"]["request"] == request["request"]
                        && p["setting"]["mode"] == request["mode"]
                }) {
                    return false;
                }
            }
            successful.insert(&point["index"]);
        }
    }
    let rows = report["rows"].as_array().unwrap();
    rows.iter().map(|row| &row[0]).collect::<HashSet<_>>() == successful
}

#[test]
fn mixed_results_keep_the_highest_code_and_only_successful_points_have_rows() {
    let mut report = half_gain(Layout::Mono);
    let error = json!({"kind": "helper_crash", "message": "helper terminated"});
    report["points"][0]["error"] = error.clone();
    assert!(!GRID.is_valid(&report));
    report["points"][0].as_object_mut().unwrap().remove("error");
    report["points"] = json!([
        report["points"][0],
        {"index": 2, "id": "aa".repeat(32), "requests": [{"mode": "display", "request": "Gain=25%"}],
            "exit_code": 3, "error": error},
        {"index": 3, "id": "bb".repeat(32), "requests": [{"mode": "display", "request": "Gain=200%"}],
            "exit_code": 2, "error": {"kind": "invalid_parameter", "message": "out of range"}}
    ]);
    report["exit_code"] = json!(3);
    check_exact_fields(&report, &["/points/1", "/points/2"]);
    assert!(evidence_matches_points(&report));
    let mut missing = report.clone();
    missing["points"][0]["requests"]
        .as_array_mut()
        .unwrap()
        .push(json!({"mode":"display", "request":"Frequency=1000 Hz"}));
    GRID.validate(&missing).unwrap();
    assert!(!evidence_matches_points(&missing));
    reject_mutations(
        &report,
        &[
            ("/exit_code", json!(2)),
            ("/points/2/exit_code", json!(4)),
            ("/points/1/error/message", Value::Null),
        ],
    );
    for index in [2, 3, 4] {
        let mut bad = report.clone();
        let mut row = bad["rows"][0].clone();
        row[0] = json!(index);
        bad["rows"].as_array_mut().unwrap().push(row);
        assert!(
            !evidence_matches_points(&bad),
            "accepted row for point {index}"
        );
    }
}
