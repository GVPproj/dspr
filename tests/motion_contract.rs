//! Consume v1 motion captures and suite checks without a plugin or host.
#[path = "support/contract.rs"]
mod contract;

use dspr::host::Format;
use dspr::motion::Motion;
use dspr::probe::{Layout, Plan, Plugin, Probe, Report, Settings, analyze};
use serde_json::{Value, json};
use std::sync::LazyLock;

static MEASURE: LazyLock<jsonschema::Validator> =
    LazyLock::new(|| contract::validator(include_str!("../docs/src/measure-v1.schema.json")));
static SUITE: LazyLock<jsonschema::Validator> = LazyLock::new(|| {
    let schema = include_str!("../docs/src/suite-v1.schema.json");
    jsonschema::validator_for(&serde_json::from_str(schema).unwrap()).unwrap()
});

const METRICS: [(&str, &str, u32); 5] = [
    ("delay_center_ms", "delays", 4),
    ("delay_excursion_ms", "delays", 2),
    ("delay_rate_hz", "delays", 1),
    ("sweep_range_hz", "sweeps", 600),
    ("sweep_rate_hz", "sweeps", 1),
];

fn signal() -> Value {
    json!({"type": "motion", "window_frames": 256, "level_dbfs_peak": -18})
}

fn observation(layout: Layout, nonfinite: bool) -> Value {
    motion_report(layout, nonfinite, Default::default())
}

fn motion_report(layout: Layout, nonfinite: bool, options: dspr::motion::Options) -> Value {
    let plan = Plan::new(
        Settings {
            sample_rate_hz: 8000,
            block_frames: 127,
            layout,
            settle_ms: 0.,
            measure_ms: 32.,
        },
        Probe::Motion(Motion {
            window_frames: 256,
            level_dbfs_peak: -18.,
        }),
    )
    .unwrap()
    .with_motion(options)
    .unwrap();
    let input = plan.stimulus(0).unwrap();
    // An inverted 4 ms return produces both a signed path and comb features.
    let mut output = input.clone();
    for (sample, dry) in output[32..].iter_mut().zip(&input) {
        *sample -= 0.5 * dry;
    }
    let mut outputs = vec![output; layout.channels().len()];
    if nonfinite {
        outputs[0][1] = f32::NAN;
    }
    let analysis = analyze(&plan, &input, &outputs, 0, 0).unwrap();
    let mut doc = json!(Report {
        tool_version: env!("CARGO_PKG_VERSION"),
        host_version: "synthetic",
        os: std::env::consts::OS,
        cpu: std::env::consts::ARCH,
        plugin: Plugin {
            bundle: "test.vst3".into(),
            format: Format::Vst3,
            class_id: "01".repeat(16),
            name: "Test".into(),
            plugin_version: None,
            binary_sha256: "ab".repeat(32),
        },
        parameters: vec![],
        sample_format: "float32",
        plan,
        latency_frames: 0,
        analysis: Some(analysis),
        rejection: None,
        diagnostics: vec![],
    });
    doc["version"] = json!(1);
    MEASURE.validate(&doc).unwrap();
    doc
}

#[test]
fn signed_motion_requires_gate_packet_evidence_and_exclusive_reasons() {
    let doc = motion_report(
        Layout::Mono,
        false,
        dspr::motion::Options {
            min_lag_frames: Some(1),
            max_lag_frames: Some(96),
            exclude_prompt_frames: Some(4),
            ..Default::default()
        },
    );
    let row = &doc["motion"]["outputs"][0]["rows"][0];
    assert_eq!(row["signed_return"]["lag_frames"], 32);
    contract::reject_missing(
        &MEASURE,
        &doc,
        &[
            "/motion_options/exclude_prompt_frames",
            "/motion/return_gate",
            "/motion/return_gate/excluded_lag_frames",
            "/motion/outputs/0/rows/0/signed_return",
            "/motion/outputs/0/rows/0/signed_return/packets/0/polarity",
        ],
    );
    for (path, value) in [
        ("/unavailable", json!("clipped_packet")),
        ("/lag_frames", Value::Null),
        ("/lag_frames", json!(0)),
        ("/packets/0/polarity", json!(1)),
        ("/packets", json!([])),
    ] {
        let mut bad = doc.clone();
        *bad["motion"]["outputs"][0]["rows"][0]["signed_return"]
            .pointer_mut(path)
            .unwrap() = value;
        assert!(!MEASURE.is_valid(&bad), "accepted invalid {path}");
    }
}

// Supply known fits at the serialized boundary without depending on cycle detection.
fn fitted() -> Value {
    let mut obs = observation(Layout::Stereo, false);
    let sweep = |track, kind| {
        json!({"track": track, "kind": kind, "low_hz": 300, "high_hz": 900,
        "range_hz": 600, "rate_hz": 1, "cycles_observed": 4, "periodicity": 0.95, "observations": 126, "complete":true})
    };
    obs["settings"]["measure_ms"] = json!(4032.);
    obs["measurement"]["end"] = json!(32256);
    for output in obs["motion"]["outputs"].as_array_mut().unwrap() {
        let mut row = output["rows"][0].clone();
        output["rows"] = Value::Array(
            (0..126)
                .map(|i| {
                    row["frame"] = json!(32 + i * 256);
                    row.clone()
                })
                .collect(),
        );
        output["delays"] = json!([{"track": 2, "center_ms": 4, "excursion_ms": 2, "rate_hz": 1,
            "cycles_observed": 4, "periodicity": 1, "observations":126, "complete":true}]);
        output["sweeps"] = json!([sweep(3, "peak"), sweep(4, "notch")]);
    }
    obs
}

fn artifacts() -> Value {
    json!({"report": "report.json", "settings": "settings.json", "audio": [],
        "plots": [{"case_index": 1, "svg": "case-1-motion.svg"}]})
}

#[test]
fn only_a_rendered_motion_capture_can_supply_a_motion_plot() {
    let mut doc = observation(Layout::Mono, false);
    doc["artifacts"] = artifacts();
    MEASURE.validate(&doc).unwrap();
    doc["artifacts"]["plots"][0]["svg"] = json!("case-1-modulation.svg");
    assert!(!MEASURE.is_valid(&doc));
    doc["artifacts"] = artifacts();
    doc["error"] = json!({"kind": "control_mismatch", "message": "rejected"});
    assert!(!MEASURE.is_valid(&doc));
    doc.as_object_mut().unwrap().remove("artifacts");
    MEASURE.validate(&doc).unwrap();
    doc["probe"] = json!({"type": "silence"});
    assert!(!MEASURE.is_valid(&doc));
    doc.as_object_mut().unwrap().remove("motion");
    MEASURE.validate(&doc).unwrap();
    doc["analyze"] = json!(["motion"]);
    assert!(!MEASURE.is_valid(&doc));
}

#[test]
fn only_nonfinite_outputs_lack_rows_and_only_ok_rows_have_bins() {
    let mut doc = observation(Layout::Stereo, true);
    let outputs = &doc["motion"]["outputs"];
    assert_eq!(
        outputs[0],
        json!({"channel": "left", "rows": [], "delays": [], "sweeps": []})
    );
    assert_eq!(
        outputs[1]["rows"][0]["gain_db"].as_array().unwrap().len(),
        129
    );
    let mut forged = doc.clone();
    forged["motion"]["outputs"][0]["rows"] = outputs[1]["rows"].clone();
    assert!(!MEASURE.is_valid(&forged));
    for status in ["weak_input", "silent", "overlap"] {
        let mut gap = doc.clone();
        gap["motion"]["outputs"][1]["rows"][0] = json!({"frame": 0, "status": status,
            "gain_db": [], "paths": [], "features": [], "comb_spacing_hz": null});
        MEASURE.validate(&gap).unwrap();
        let mut fake = gap.clone();
        fake["motion"]["outputs"][1]["rows"][0]["comb_spacing_hz"] = json!(500.);
        assert!(!MEASURE.is_valid(&fake));
        gap["motion"]["outputs"][1]["rows"][0]["gain_db"] = json!(vec![0; 129]);
        assert!(!MEASURE.is_valid(&gap), "accepted bins for {status}");
    }
    // A fault on the left does not discard the right channel's plot.
    doc["artifacts"] = artifacts();
    MEASURE.validate(&doc).unwrap();
}

#[test]
fn capture_requires_explicit_rows_tracks_and_reliable_fits() {
    let mut doc = fitted();
    let row = &mut doc["motion"]["outputs"][0]["rows"][0];
    row["gain_db"][0] = Value::Null;
    row["paths"][0]["track"] = Value::Null;
    row["features"][0]["track"] = Value::Null;
    MEASURE.validate(&doc).unwrap();
    for path in [
        "/probe",
        "/motion",
        "/motion/outputs/0",
        "/motion/outputs/0/rows/0",
        "/motion/outputs/0/rows/0/paths/0",
        "/motion/outputs/0/rows/0/features/0",
        "/motion/outputs/0/delays/0",
        "/motion/outputs/0/sweeps/0",
    ] {
        for key in doc.pointer(path).unwrap().as_object().unwrap().keys() {
            let mut bad = doc.clone();
            bad.pointer_mut(path)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove(key);
            assert!(!MEASURE.is_valid(&bad), "accepted missing {path}/{key}");
        }
        let mut bad = doc.clone();
        bad.pointer_mut(path).unwrap()["extra"] = json!(true);
        assert!(!MEASURE.is_valid(&bad), "accepted extra field at {path}");
    }
    for (path, value) in [
        ("/hop_frames", json!(257)),
        ("/window_frames", json!(254)),
        ("/excited_band_hz", json!([1, 4000])),
        ("/excited_band_hz", json!([0, 0])),
        ("/bin_hz", json!(0)),
        ("/removed_frames", json!(-1)),
        ("/outputs/1/channel", json!("left")),
        ("/outputs/0/rows", json!([])),
        ("/outputs/0/rows/0/gain_db", json!(vec![0; 128])),
        ("/outputs/0/rows/0/gain_db/1", json!("0")),
        ("/outputs/0/rows/0/paths/0/track", json!(0)),
        ("/outputs/0/rows/0/features/0/kind", json!("dip")),
        ("/outputs/0/rows/0/comb_spacing_hz", json!(0)),
        ("/outputs/0/delays/0/track", Value::Null),
        ("/outputs/0/delays/0/observations", json!(36)),
        ("/outputs/0/sweeps/0/rate_hz", json!(20.01)),
        ("/outputs/0/delays/0/cycles_observed", json!(2.99)),
        ("/outputs/0/delays/0/periodicity", json!(1.01)),
        ("/outputs/0/sweeps/0/periodicity", json!(0.949)),
        ("/outputs/0/sweeps/0/range_hz", json!(0)),
    ] {
        let mut bad = doc.clone();
        *bad["motion"].pointer_mut(path).unwrap() = value;
        assert!(!MEASURE.is_valid(&bad), "accepted invalid {path}");
    }
    doc.as_object_mut().unwrap().remove("motion");
    assert!(!MEASURE.is_valid(&doc));
}

#[test]
fn scored_motion_needs_one_delay_or_one_notch_on_the_selected_output() {
    let schema = contract::validator(include_str!("../docs/src/test-v1.schema.json"));
    let mut obs = fitted();
    obs["analyze"] = json!(["motion"]);
    let mut report = json!({
        "version": 1, "plugin": "test.vst3", "class_id": null, "exit_code": 0, "artifacts": artifacts(),
        "results": [{"test_id": "motion", "status": "pass", "window_frames": [0, 32256],
            "observation": obs, "assertions": []}]
    });
    for (i, channel) in ["left", "right"].into_iter().enumerate() {
        for (metric, fits, actual) in METRICS {
            report["results"][0]["assertions"] = json!([{"metric": metric, "channel": channel,
                "expected": {"min": 0}, "actual": actual, "signed_error": 0, "status": "pass"}]);
            schema.validate(&report).unwrap();
            if metric.ends_with("_rate_hz") {
                let mut too_fast = report.clone();
                too_fast["results"][0]["assertions"][0]["actual"] = json!(20.01);
                assert!(!schema.is_valid(&too_fast), "accepted excessive {metric}");
            }
            let mut unsupported = report.clone();
            let row =
                &mut unsupported["results"][0]["observation"]["motion"]["outputs"][i]["rows"][50];
            let field = if fits == "delays" {
                "paths"
            } else {
                "features"
            };
            // A tracked prompt or peak cannot stand in for a missing return or notch.
            for item in row[field].as_array_mut().unwrap() {
                if item["prompt"] == false || item["kind"] == "notch" {
                    item["track"] = Value::Null;
                }
            }
            assert!(!schema.is_valid(&unsupported), "scored untracked {metric}");
            unsupported["results"][0]["observation"]["motion"]["outputs"][i]["rows"][50][field] =
                json!([]);
            assert!(
                !schema.is_valid(&unsupported),
                "scored {metric} across a gap"
            );
            let mut partial = report.clone();
            let last = partial["results"][0]["observation"]["motion"]["outputs"][i][fits]
                .as_array_mut()
                .unwrap()
                .last_mut()
                .unwrap();
            last["complete"] = json!(false);
            assert!(!schema.is_valid(&partial));
            let mut missing = report.clone();
            let outputs = &mut missing["results"][0]["observation"]["motion"]["outputs"];
            // Remove the delay or notch, retaining any peak and the other channel's fit.
            let mut fit = outputs[i][fits].as_array_mut().unwrap().pop().unwrap();
            assert!(
                !schema.is_valid(&missing),
                "scored missing {channel} {metric}"
            );
            let mut ambiguous = report.clone();
            fit["track"] = json!(5);
            ambiguous["results"][0]["observation"]["motion"]["outputs"][i][fits]
                .as_array_mut()
                .unwrap()
                .push(fit);
            assert!(
                !schema.is_valid(&ambiguous),
                "scored ambiguous {channel} {metric}"
            );
            ambiguous["results"][0]["assertions"][0]["channel"] = json!(["right", "left"][i]);
            schema.validate(&ambiguous).unwrap();
            missing["exit_code"] = json!(2);
            missing["results"][0]["status"] = json!("unavailable");
            let check = &mut missing["results"][0]["assertions"][0];
            check["status"] = json!("unavailable");
            check["actual"] = Value::Null;
            check["signed_error"] = Value::Null;
            schema.validate(&missing).unwrap();
        }
    }
    for (key, value) in [
        ("actual", json!(0)),
        ("channel", json!("mono")),
        ("bin", json!(1)),
    ] {
        let mut bad = report.clone();
        bad["results"][0]["assertions"][0][key] = value;
        assert!(!schema.is_valid(&bad), "accepted invalid {key}");
    }
    report["results"][0]["observation"]["analyze"] = json!(["peak"]);
    assert!(!schema.is_valid(&report));
}

#[test]
fn skipped_motion_checks_have_no_plot_or_reading() {
    let schema = contract::validator(include_str!("../docs/src/test-v1.schema.json"));
    let mut report = json!({
        "version": 1, "plugin": "test.vst3", "class_id": null, "exit_code": 2,
        "results": [{"test_id": "motion", "status": "environment_error", "window_frames": null,
            "observation": {"version": 1, "error": {"kind": "no_host", "message": "not rendered"}},
            "assertions": [{"metric": "delay_center_ms", "channel": "left", "expected": {"min": 0},
                "status": "not_run", "actual": null, "signed_error": null}]}]
    });
    schema.validate(&report).unwrap();
    report["artifacts"] = artifacts();
    assert!(!schema.is_valid(&report));
}

#[test]
fn suites_and_saved_settings_accept_the_same_explicit_motion_probe() {
    let settings = contract::validator(include_str!("../docs/src/settings-v1.schema.json"));
    let mut saved: Value =
        serde_json::from_str(include_str!("../docs/src/recipes/response/settings.json")).unwrap();
    saved["points"][0]["probe"] = signal();
    settings.validate(&saved).unwrap();
    saved["points"][0]["analyze"] = json!(["motion", "peak"]);
    let mut suite = json!({"version": 1, "plugin": "test.vst3", "tests": [{
        "id": "motion", "analyze": ["motion", "peak"], "expect": {"peak": {"max": 1}}
    }]});
    let mut accepts = |probe: Value, valid| {
        suite["tests"][0]["signal"] = probe.clone();
        saved["points"][0]["probe"] = probe.clone();
        assert_eq!(SUITE.is_valid(&suite), valid, "suite: {probe}");
        assert_eq!(settings.is_valid(&saved), valid, "settings: {probe}");
    };
    accepts(signal(), true);
    accepts(
        json!({"type": "motion", "window_frames": 258, "level_dbfs_peak": -99.5}),
        true,
    );
    accepts(
        json!({"type": "motion", "window_frames": 16384, "level_dbfs_peak": 0}),
        true,
    );
    accepts(json!({"type": "silence"}), false);
    for key in ["window_frames", "level_dbfs_peak"] {
        let mut missing = signal();
        missing.as_object_mut().unwrap().remove(key);
        accepts(missing, false);
    }
    for (key, value) in [
        ("window_frames", 254),
        ("window_frames", 257),
        ("window_frames", 16386),
        ("level_dbfs_peak", -100),
        ("level_dbfs_peak", 1),
        ("hop_frames", 256),
    ] {
        let mut bad = signal();
        bad[key] = json!(value);
        accepts(bad, false);
    }
    saved["points"][0]["probe"] = signal();
    saved["points"][0]["analyze"] = json!(["modulation"]);
    assert!(!settings.is_valid(&saved));
}

#[test]
fn motion_metrics_require_the_matching_signal_and_analyzer() {
    for yaml in [
        include_str!("../examples/chorus.yaml"),
        include_str!("../examples/phaser.yaml"),
    ] {
        SUITE
            .validate(&yaml_serde::from_str(yaml).unwrap())
            .unwrap();
    }
    for (metric, _, _) in METRICS {
        let expect = json!({metric: {"channel": "left", "min": 0}});
        let mut suite = json!({"version": 1, "plugin": "test.vst3", "tests": [{
            "id": "motion", "signal": signal(), "analyze": ["motion", "peak"], "expect": expect
        }]});
        SUITE.validate(&suite).unwrap();
        suite["tests"][0]["signal"] = json!({"type": "silence"});
        assert!(!SUITE.is_valid(&suite), "accepted {metric} on silence");
        suite["tests"][0]["signal"] = signal();
        suite["tests"][0]["analyze"] = json!(["peak"]);
        assert!(!SUITE.is_valid(&suite), "accepted {metric} without motion");
        suite["tests"][0] = json!({"id": "named", "probe": "tone", "expect": expect});
        assert!(!SUITE.is_valid(&suite), "accepted {metric} on a named tone");
    }
}

#[test]
fn a_single_window_cannot_support_a_cycle() {
    let mut obs = fitted();
    obs["motion"]["outputs"][0]["rows"]
        .as_array_mut()
        .unwrap()
        .truncate(1);
    assert!(!MEASURE.is_valid(&obs));
}
