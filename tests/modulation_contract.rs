//! Consume serialized modulation captures and suite checks without a host.
#[path = "support/contract.rs"]
mod contract;

use dspr::host::Format;
use dspr::modulation::Modulation;
use dspr::probe::{Layout, Plan, Plugin, Probe, Report, Settings, analyze};
use serde_json::{Value, json};
use std::f64::consts::{PI, TAU};
use std::sync::LazyLock;

static MEASURE: LazyLock<jsonschema::Validator> =
    LazyLock::new(|| contract::validator(include_str!("../docs/src/measure-v1.schema.json")));

fn observation(layout: Layout, nonfinite: bool) -> Value {
    let plan = Plan::new(
        Settings {
            sample_rate_hz: 8000,
            block_frames: 127,
            layout,
            settle_ms: 10.0,
            measure_ms: 400.0,
        },
        Probe::Modulation(Modulation {
            frequency_hz: 1000.0,
            level_dbfs_peak: -18.0,
        }),
    )
    .unwrap();
    let input = plan.stimulus(0).unwrap();
    // Four 10 Hz cycles with both amplitude and phase motion exercise all three fits.
    let samples: Vec<_> = (0..input.len())
        .map(|i| {
            let t = i as f64 / 8000.0;
            let motion = (TAU * 10.0 * t).sin();
            ((0.4 + 0.1 * motion) * (TAU * 1000.0 * t + 0.25 * motion).sin()) as f32
        })
        .collect();
    let mut outputs = vec![samples; layout.channels().len()];
    if nonfinite {
        outputs[0][100] = f32::NAN;
    }
    let analysis = analyze(&plan, &input, &outputs, 0, 0).unwrap();
    let report = Report {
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
    };
    let mut doc = json!(report);
    doc["version"] = json!(1);
    MEASURE.validate(&doc).unwrap();
    doc
}

fn artifacts() -> Value {
    json!({"report": "report.json", "settings": "settings.json", "audio": [],
        "plots": [{"case_index": 1, "svg": "case-1-modulation.svg"}]})
}

#[test]
fn capture_requires_explicit_points_cycles_and_stereo_offsets() {
    let mut doc = observation(Layout::Stereo, false);
    doc["artifacts"] = artifacts();
    doc["modulation"]["stereo"]["amplitude_rad"] = json!(PI);
    doc["modulation"]["stereo"]["phase_rad"] = json!(-PI);
    MEASURE.validate(&doc).unwrap();
    for path in [
        "/probe",
        "/modulation",
        "/modulation/stereo",
        "/modulation/outputs/0",
        "/modulation/outputs/0/points/0",
        "/modulation/outputs/0/amplitude",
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
        ("/version", json!(2)),
        ("/artifacts/plots/0/svg", json!("case-1-envelope.svg")),
        ("/modulation/window_frames", json!(82)),
        ("/modulation/hop_frames", json!(0)),
        ("/modulation/removed_frames", json!(-1)),
        ("/modulation/stereo/phase_rad", json!(-3.15)),
        ("/modulation/stereo/frequency_rad", json!(3.15)),
        ("/modulation/outputs/1/channel", json!("left")),
        ("/modulation/outputs/0/points/0/frame", json!(1.5)),
        ("/modulation/outputs/0/points/0/amplitude_peak", json!(-0.1)),
        ("/modulation/outputs/0/points/0/phase_rad", json!("0")),
        ("/modulation/outputs/0/points/0/phase_rad", Value::Null),
        ("/modulation/outputs/0/points/1/deviation_hz", Value::Null),
        ("/modulation/outputs/0/points/0/deviation_hz", json!(false)),
        ("/modulation/outputs/0/amplitude/rate_hz", json!(0)),
        ("/modulation/outputs/0/amplitude/rate_hz", json!(20.01)),
        (
            "/modulation/outputs/0/amplitude/cycles_observed",
            json!(2.99),
        ),
        ("/modulation/outputs/0/amplitude/periodicity", json!(0.949)),
        ("/modulation/outputs/0/amplitude/periodicity", json!(1.01)),
        ("/modulation/outputs/0/amplitude/shape", json!(vec![1; 31])),
        ("/modulation/outputs/0/amplitude/shape", json!(vec![1; 33])),
        ("/modulation/outputs/0/amplitude/shape/0", Value::Null),
        ("/modulation/outputs/0/amplitude/depth", json!(101)),
        ("/modulation/outputs/0/amplitude/depth_unit", json!("hz")),
        ("/modulation/outputs/0/frequency/depth_unit", json!("rad")),
        ("/modulation/outputs/0/phase/depth_unit", json!("percent")),
        ("/modulation/outputs/0/phase", Value::Null),
    ] {
        let mut bad = doc.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(!MEASURE.is_valid(&bad), "accepted invalid {path}");
    }
    doc.as_object_mut().unwrap().remove("artifacts");
    let capture = doc.as_object_mut().unwrap().remove("modulation").unwrap();
    assert!(!MEASURE.is_valid(&doc));
    doc["probe"]["type"] = json!("tone");
    MEASURE.validate(&doc).unwrap();
    doc["modulation"] = capture;
    assert!(!MEASURE.is_valid(&doc));
}

#[test]
fn empty_points_distinguish_nonfinite_output_from_an_unfitted_trace() {
    let mut doc = observation(Layout::Stereo, true);
    let left = &doc["modulation"]["outputs"][0];
    assert_eq!(
        left,
        &json!({"channel": "left", "points": [], "amplitude": null, "frequency": null, "phase": null})
    );
    let mut forged = doc.clone();
    forged["modulation"]["outputs"][0]["points"] =
        doc["modulation"]["outputs"][1]["points"].clone();
    assert!(!MEASURE.is_valid(&forged));
    doc["modulation"]["stereo"]["frequency_rad"] = json!(0);
    assert!(!MEASURE.is_valid(&doc));

    let mut mono = observation(Layout::Mono, false);
    mono["modulation"]["stereo"]["amplitude_rad"] = json!(0);
    assert!(!MEASURE.is_valid(&mono));
    mono["modulation"]["stereo"]["amplitude_rad"] = Value::Null;
    let output = &mut mono["modulation"]["outputs"][0];
    for key in ["amplitude", "frequency", "phase"] {
        output[key] = Value::Null;
    }
    output["points"][0]["phase_rad"] = Value::Null;
    MEASURE.validate(&mono).unwrap();
    mono["modulation"]["outputs"][0]["points"] = json!([]);
    assert!(!MEASURE.is_valid(&mono));
}

#[test]
fn scored_scalars_need_a_reliable_fit_on_the_asserted_channel() {
    let schema = contract::validator(include_str!("../docs/src/test-v1.schema.json"));
    let mut obs = observation(Layout::Stereo, false);
    obs["analyze"] = json!(["modulation"]);
    let mut report = json!({
        "version": 1, "plugin": "test.vst3", "class_id": null, "exit_code": 0, "artifacts": artifacts(),
        "results": [{"test_id": "motion", "status": "pass", "window_frames": [80, 3280],
            "observation": obs, "assertions": []}]
    });
    for (metric, kind, field) in [
        ("amplitude_rate_hz", "amplitude", "rate_hz"),
        ("amplitude_depth_percent", "amplitude", "depth"),
        ("frequency_rate_hz", "frequency", "rate_hz"),
        ("frequency_depth_hz", "frequency", "depth"),
        ("phase_rate_hz", "phase", "rate_hz"),
        ("phase_depth_rad", "phase", "depth"),
    ] {
        let actual = &obs["modulation"]["outputs"][1][kind][field];
        report["results"][0]["assertions"] = json!([{"metric": metric, "channel": "right",
            "expected": {"min": 0}, "actual": actual, "signed_error": 0, "status": "pass"}]);
        schema.validate(&report).unwrap();
        let mut invalid = report.clone();
        invalid["results"][0]["assertions"][0]["actual"] = match (kind, field) {
            (_, "rate_hz") => json!(21),
            ("amplitude", _) => json!(101),
            _ => json!(-1),
        };
        assert!(!schema.is_valid(&invalid), "accepted impossible {metric}");
        let mut missing = report.clone();
        let capture = &mut missing["results"][0]["observation"]["modulation"];
        capture["stereo"][format!("{kind}_rad")] = Value::Null;
        capture["outputs"][1][kind] = Value::Null;
        assert!(
            !schema.is_valid(&missing),
            "scored {metric} from the other channel"
        );
        missing["exit_code"] = json!(2);
        missing["results"][0]["status"] = json!("unavailable");
        let check = &mut missing["results"][0]["assertions"][0];
        check["status"] = json!("unavailable");
        check["actual"] = Value::Null;
        check["signed_error"] = Value::Null;
        schema.validate(&missing).unwrap();
    }
    for (key, value) in [
        ("bin", json!(1)),
        ("frequency_hz", json!(1000)),
        ("transition", json!("attack")),
    ] {
        let mut bad = report.clone();
        bad["results"][0]["assertions"][0][key] = value;
        assert!(!schema.is_valid(&bad), "accepted {key} on a scalar");
    }
    report["results"][0]["observation"]["analyze"] = json!(["peak"]);
    assert!(!schema.is_valid(&report));
}
