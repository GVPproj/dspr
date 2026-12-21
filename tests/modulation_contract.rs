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
        "/modulation/outputs/0/pitch",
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
            if key == "pitch" {
                // Older v1 captures contain only points and cycle fits.
                MEASURE.validate(&bad).unwrap();
            } else {
                assert!(!MEASURE.is_valid(&bad), "accepted missing {path}/{key}");
            }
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
        ("/modulation/stereo/phase_rad", json!(3.15)),
        ("/modulation/stereo/frequency_rad", json!(3.15)),
        ("/modulation/outputs/1/channel", json!("left")),
        ("/modulation/outputs/0/pitch/valid_fraction", json!(1.1)),
        ("/modulation/outputs/0/pitch/unavailable", Value::Null),
        (
            "/modulation/outputs/0/pitch/stable",
            json!({"hz":0, "cents":0}),
        ),
        ("/modulation/outputs/0/pitch/mad_hz", json!(-0.1)),
        ("/modulation/outputs/0/points/0/frame", json!(1.5)),
        ("/modulation/outputs/0/points/0/amplitude_peak", json!(-0.1)),
        ("/modulation/outputs/0/points/0/phase_rad", json!("0")),
        ("/modulation/outputs/0/points/0/phase_rad", Value::Null),
        ("/modulation/outputs/0/points/2/deviation_hz", Value::Null),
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
        ("/modulation/outputs/0/frequency/rate_hz", json!(20.1)),
        ("/modulation/outputs/1/phase/shape", json!([1.])),
        ("/modulation/outputs/1/phase/periodicity", json!(0.94)),
        ("/modulation/outputs/0/phase/cycles_observed", json!(2.99)),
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
fn centered_deviations_start_with_null_even_without_a_frequency_fit() {
    let mut doc = observation(Layout::Mono, false);
    let points = doc["modulation"]["outputs"][0]["points"]
        .as_array()
        .unwrap();
    let last = points.len() - 1;
    assert!(points[0]["deviation_hz"].is_null() && points[last]["deviation_hz"].is_null());
    assert!(
        points[1..last]
            .iter()
            .all(|p| p["deviation_hz"].is_number())
    );
    for (endpoint, interior) in [(0, 2), (last, 1)] {
        // Move an endpoint null without changing the null count or frame order.
        let mut bad = doc.clone();
        let points = &mut bad["modulation"]["outputs"][0]["points"];
        points[endpoint]["deviation_hz"] = points[interior]["deviation_hz"].take();
        assert!(
            !MEASURE.is_valid(&bad),
            "accepted displaced null from {endpoint}"
        );
    }
    let mut missing = doc.clone();
    missing["modulation"]["outputs"][0]["points"][last]["deviation_hz"] = json!(0);
    assert!(!MEASURE.is_valid(&missing), "accepted just one null");

    doc["modulation"]["outputs"][0]["frequency"] = Value::Null;
    MEASURE.validate(&doc).unwrap();
    doc["modulation"]["outputs"][0]["points"][0]["deviation_hz"] = json!(0);
    assert!(!MEASURE.is_valid(&doc));
}

#[test]
fn each_fit_requires_enough_readings_for_three_cycles() {
    let mut trace = observation(Layout::Mono, false);
    let output = &mut trace["modulation"]["outputs"][0];
    let fits = ["amplitude", "phase", "frequency"].map(|key| (key, output[key].take()));
    for (kind, fit) in fits {
        let mut fitted = trace.clone();
        fitted["modulation"]["outputs"][0][kind] = fit;
        MEASURE.validate(&fitted).unwrap();
        // Keep both null endpoints, even when deleting every numeric deviation.
        let minimum = if kind == "frequency" { 76 } else { 74 };
        for len in [2, 3, minimum - 1] {
            let mut short = fitted.clone();
            let output = &mut short["modulation"]["outputs"][0];
            let points = output["points"].as_array_mut().unwrap();
            points.drain(len - 1..points.len() - 1);
            assert!(
                !MEASURE.is_valid(&short),
                "accepted {kind} fit on {len} points"
            );
            short["modulation"]["outputs"][0][kind] = Value::Null;
            MEASURE.validate(&short).unwrap();
        }
    }
}

#[test]
fn empty_points_distinguish_nonfinite_output_from_an_unfitted_trace() {
    let mut doc = observation(Layout::Stereo, true);
    let left = &doc["modulation"]["outputs"][0];
    assert_eq!(
        left,
        &json!({"channel": "left", "points": [], "amplitude": null, "frequency": null, "phase": null,
            "pitch": {"carrier_hz": 1000., "valid_points": 0, "total_points": 0,
                "longest_run_points": 0, "valid_fraction": null, "median_hz": null, "median_cents": null,
                "mad_hz": null, "range_hz": null, "stable": null, "unavailable": "non_finite_output"}})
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
fn pitch_distinguishes_compact_traces_from_nonfinite_output() {
    let mut doc = observation(Layout::Stereo, true);
    let mut raw = doc.clone();
    let nonfinite = raw["modulation"]["outputs"][0]
        .as_object_mut()
        .unwrap()
        .remove("pitch")
        .unwrap();
    MEASURE.validate(&raw).unwrap(); // Pitch is optional for non-compact output.
    raw["modulation"]["outputs"][1]["pitch"] = nonfinite.clone();
    assert!(!MEASURE.is_valid(&raw));

    let stable = json!({
        "carrier_hz": 1000., "valid_points": 193, "total_points": 195,
        "longest_run_points": 193, "valid_fraction": 193. / 195.,
        "median_hz": 0., "median_cents": 0., "mad_hz": 0., "range_hz": 0.,
        "stable": {"hz": 0., "cents": 0.}, "unavailable": null
    });
    let mut silent = nonfinite.clone();
    silent["total_points"] = json!(195);
    silent["valid_fraction"] = json!(0.);
    silent["unavailable"] = json!("no_deviation");
    for pitch in [stable, silent] {
        doc["modulation"]["outputs"][1] = json!({
            "channel": "right", "compact": true, "points": [],
            "amplitude": null, "frequency": null, "phase": null, "pitch": pitch
        });
        MEASURE.validate(&doc).unwrap();
        let mut bad = doc.clone();
        bad["modulation"]["outputs"][0]["pitch"] = pitch.clone();
        assert!(!MEASURE.is_valid(&bad), "accepted {pitch} on invalid audio");
    }
    doc["modulation"]["outputs"][1]["pitch"] = nonfinite;
    assert!(!MEASURE.is_valid(&doc));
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
