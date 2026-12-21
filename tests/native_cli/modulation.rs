use super::*;
use std::f64::consts::{PI, TAU};

fn fixture(name: &str) -> String {
    format!("target/fixtures/{name}/plughost-test-delay.vst3")
}

fn measure(name: &str, ms: &str) -> Command {
    let mut cmd = Command::new(DSPR);
    cmd.args([
        "measure",
        &fixture(name),
        "modulation",
        "--frequency-hz",
        "1000",
        "--level-dbfs-peak",
        "-18",
        "--sample-rate-hz",
        "48000",
        "--block-frames",
        "127",
        "--settle-ms",
        "17",
        "--measure-ms",
        ms,
    ]);
    cmd
}

fn close(value: &Value, expected: f64, tolerance: f64) {
    assert!(
        (value.as_f64().unwrap() - expected).abs() <= tolerance,
        "{value} vs {expected} ± {tolerance}"
    );
}

fn cycle(fit: &Value, rate: f64, unit: &str, depth: f64, tolerance: f64) {
    close(&fit["rate_hz"], rate, 0.001);
    close(&fit["depth"], depth, tolerance);
    assert_eq!(fit["depth_unit"], unit);
    assert!(fit["periodicity"].as_f64().unwrap() > 0.999);
    assert_eq!(fit["shape"].as_array().unwrap().len(), 32);
}

#[test]
#[ignore = "requires native fixtures"]
fn sub_hz_tremolo_and_opposing_pan_keep_absolute_output_peaks_in_input_time() {
    let peak = 10_f64.powf(-18. / 20.);
    for (name, ms, latency, rate, depth, offset) in [
        ("tremolo", 8000, 37, 0.5, 50., 0.),
        ("autopan", 2000, 0, 2., 75., PI),
    ] {
        let mut cmd = measure(name, &ms.to_string());
        let doc = measure::json_report(&mut cmd, 0);
        assert_eq!(
            doc["probe"],
            json!({"type":"modulation", "frequency_hz":1000., "level_dbfs_peak":-18.})
        );
        assert_eq!(doc["latency_frames"], latency);
        let capture = &doc["modulation"];
        assert_eq!(capture["removed_frames"], latency);
        assert_eq!(capture["window_frames"], 481);
        assert_eq!(capture["hop_frames"], 96);
        let stereo = &capture["stereo"];
        let angle = stereo["amplitude_rad"].as_f64().unwrap();
        assert!((angle.abs() - offset).abs() < 0.001);
        assert!(stereo["frequency_rad"].is_null() && stereo["phase_rad"].is_null());
        for (i, channel) in ["left", "right"].into_iter().enumerate() {
            let row = &capture["outputs"][i];
            assert_eq!(row["channel"], channel);
            assert!(row["phase"].is_null() && row["frequency"].is_null());
            let fit = &row["amplitude"];
            cycle(fit, rate, "percent", depth, 0.02);
            close(&fit["cycles_observed"], 4., 0.03);
            let sign = if name == "autopan" && i == 1 { -1. } else { 1. };
            let amplitude = |phase: f64| peak * 0.5 * (1. + sign * depth / 100. * phase.sin());
            let points = row["points"].as_array().unwrap();
            assert_eq!(points.len(), (ms * 48 - 481) / 96 + 1);
            // 17 ms of pre-roll, then half of the 481-frame analysis window.
            let start = 17 * 48 + 240;
            for (j, point) in points.iter().enumerate() {
                let frame = start + j * 96;
                assert_eq!(point["frame"], frame);
                let phase = TAU * rate * frame as f64 / 48000.;
                close(&point["amplitude_peak"], amplitude(phase), 0.00001);
                close(&point["phase_rad"], 0., 0.0001);
            }
            for (j, sample) in fit["shape"].as_array().unwrap().iter().enumerate() {
                let phase = TAU * (rate * start as f64 / 48000. + j as f64 / 32.);
                close(sample, amplitude(phase), 0.00002);
            }
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn vibrato_tracks_phase_and_its_derivative_without_inventing_tremolo() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = measure("vibrato", "1000");
    let text = run(&mut cmd, 0);
    assert!(text.contains("amplitude: no stable cycle"));
    assert!(text.contains("frequency right − left"));
    let (mut doc, settings) = artifacts::capture(&mut cmd, dir.path(), 0, measure::MEASURE_SCHEMA);
    assert_eq!(settings["points"][0]["probe"], doc["probe"]);
    assert_eq!(doc["latency_frames"], 37);
    let capture = &doc["modulation"];
    assert_eq!(capture["removed_frames"], 37);
    assert!(capture["stereo"]["amplitude_rad"].is_null());
    for key in ["phase_rad", "frequency_rad"] {
        close(&capture["stereo"][key], 0., 1e-6);
    }
    let file = "case-1-modulation.svg";
    assert_eq!(
        doc["artifacts"]["plots"],
        json!([{"case_index":1, "svg":file}])
    );
    let svg = std::fs::read_to_string(dir.path().join(file)).unwrap();
    let plot = roxmltree::Document::parse(&svg).unwrap();
    for row in capture["outputs"].as_array().unwrap() {
        assert!(row["amplitude"].is_null());
        cycle(&row["frequency"], 5., "hz", 5., 0.01);
        cycle(&row["phase"], 5., "rad", 1., 0.002);
        let points = row["points"].as_array().unwrap();
        for (i, point) in points.iter().enumerate() {
            let t = point["frame"].as_f64().unwrap() / 48000.;
            let angle = TAU * 5. * t;
            close(&point["amplitude_peak"], 10_f64.powf(-18. / 20.), 0.00001);
            close(&point["phase_rad"], angle.sin(), 0.001);
            // Centered differentiation has no evidence at the two endpoints.
            if i == 0 || i == points.len() - 1 {
                assert!(point["deviation_hz"].is_null());
            } else {
                close(&point["deviation_hz"], 5. * angle.cos(), 0.01);
            }
        }
        for i in 0..32 {
            let angle = |start: usize| {
                TAU * (5. * points[start]["frame"].as_f64().unwrap() / 48000. + i as f64 / 32.)
            };
            close(&row["phase"]["shape"][i], angle(0).sin(), 0.002);
            close(&row["frequency"]["shape"][i], 5. * angle(1).cos(), 0.01);
        }
        for class in ["amplitude", "frequency", "phase"] {
            let path = plot
                .descendants()
                .find(|n| {
                    n.attribute("class") == Some(class)
                        && n.parent().unwrap().attribute("data-channel") == row["channel"].as_str()
                })
                .unwrap();
            let count = points.len() - if class == "frequency" { 2 } else { 0 };
            assert_eq!(path.attribute("d").unwrap().matches('L').count(), count - 1);
        }
    }
    // Vibrato has no amplitude fits to support a stereo amplitude offset.
    doc["modulation"]["stereo"]["amplitude_rad"] = json!(0.);
    assert!(!measure::MEASURE.is_valid(&doc));
}

#[test]
#[ignore = "requires native fixtures"]
fn only_declared_latency_is_removed_from_carrier_phase() {
    // A hidden 37-frame delay leaves -37/48 turns, or +11/48 on the principal branch.
    for (name, removed, phase) in [("delay37", 37, 0.), ("hidden37", 0, TAU * 11. / 48.)] {
        let doc = measure::json_report(&mut measure(name, "1000"), 0);
        let capture = &doc["modulation"];
        assert_eq!(capture["removed_frames"], removed);
        assert!(capture["stereo"]["phase_rad"].is_null());
        for row in capture["outputs"].as_array().unwrap() {
            assert!(row["phase"].is_null() && row["frequency"].is_null());
            for point in row["points"].as_array().unwrap() {
                close(&point["phase_rad"], phase, 1e-6);
            }
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn silence_has_zero_amplitude_but_invalid_audio_has_no_trace() {
    let muted = measure::json_report(
        measure("delay37", "100").args(["--set-normalized", "Gain=0"]),
        0,
    );
    for row in muted["modulation"]["outputs"].as_array().unwrap() {
        let points = row["points"].as_array().unwrap();
        assert!(!points.is_empty());
        for point in points {
            assert_eq!(point["amplitude_peak"], 0.);
            assert!(point["phase_rad"].is_null() && point["deviation_hz"].is_null());
        }
    }
    // A single non-finite right sample during pre-roll invalidates only that output.
    let bad = measure::json_report(&mut measure("infinity", "100"), 1);
    assert_eq!(bad["first_non_finite"]["frame"], 7);
    let outputs = &bad["modulation"]["outputs"];
    close(&outputs[0]["points"][0]["phase_rad"], 0., 1e-6);
    assert_eq!(outputs[1]["points"], json!([]));
}

#[test]
#[ignore = "requires native fixtures"]
fn suite_scores_only_reliable_cycles_on_the_asserted_channel() {
    let schema = contract::validator(artifacts::TEST);
    for (name, exit, status) in [
        ("tremolo", 0, "pass"),
        ("autopan", 1, "fail"),
        ("zero", 2, "unavailable"),
        ("level-drift", 2, "not_run"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = Command::new(DSPR);
        cmd.args([
            "test",
            "examples/modulation.yaml",
            "--plugin",
            &fixture(name),
        ]);
        let (mut doc, settings) = artifacts::capture(&mut cmd, dir.path(), exit, artifacts::TEST);
        assert_eq!(doc["exit_code"], exit);
        assert_eq!(settings["points"][0]["analyze"], json!(["modulation"]));
        if status == "not_run" {
            assert!(doc["artifacts"].get("plots").is_none());
            let result = &doc["results"][0];
            assert_eq!(result["status"], "environment_error");
            assert_eq!(result["observation"]["error"]["kind"], "readback_mismatch");
        } else {
            assert_eq!(doc["artifacts"]["plots"][0]["svg"], "case-1-modulation.svg");
        }
        if exit == 1 {
            assert_eq!(doc["artifacts"]["audio"].as_array().unwrap().len(), 1);
        }
        let result = &mut doc["results"][0];
        let checks = result["assertions"].as_array().unwrap();
        assert_eq!(checks.len(), 4);
        for check in checks {
            assert_eq!(check["status"], status);
            if exit == 2 {
                assert!(check["actual"].is_null() && check["signed_error"].is_null());
            } else if exit == 1 {
                match check["metric"].as_str().unwrap() {
                    "amplitude_rate_hz" => close(&check["signed_error"], 1.5, 0.001),
                    "amplitude_depth_percent" => close(&check["signed_error"], 25., 0.02),
                    metric => panic!("unexpected metric {metric}"),
                }
            }
        }
        if exit == 0 {
            // Remove the right fit and the stereo comparison that depends on it.
            // The measurement remains valid; the scored right assertion does not.
            let obs = &mut result["observation"];
            obs["modulation"]["outputs"][1]["amplitude"] = Value::Null;
            obs["modulation"]["stereo"]["amplitude_rad"] = Value::Null;
            measure::MEASURE.validate(obs).unwrap();
            assert!(!schema.is_valid(&doc));
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn pitch_suite_requires_a_stable_offset_not_a_cycle_or_a_descriptive_median() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pitch.yaml");
    let suite = include_str!("../../examples/pitch.yaml");
    let validator = schema(include_str!("../../docs/src/suite-v1.schema.json"));
    validator
        .validate(&yaml_serde::from_str(suite).unwrap())
        .unwrap();
    let report = contract::validator(artifacts::TEST);
    for (name, target, exit, status) in [
        ("delay37", "0", 0, "pass"),
        ("delay37", "-5", 1, "fail"),
        ("vibrato", "0", 2, "unavailable"),
    ] {
        std::fs::write(
            &path,
            suite.replace("target: 0", &format!("target: {target}")),
        )
        .unwrap();
        let mut cmd = Command::new(DSPR);
        cmd.arg("test")
            .arg(&path)
            .args(["--plugin", &fixture(name), "--json"]);
        let mut doc: Value = serde_json::from_str(&run(&mut cmd, exit)).unwrap();
        report.validate(&doc).unwrap();
        let result = &mut doc["results"][0];
        let outputs = &result["observation"]["modulation"]["outputs"];
        assert!(outputs[0]["pitch"]["median_hz"].is_number());
        for (i, unit) in ["hz", "cents"].into_iter().enumerate() {
            let check = &result["assertions"][i];
            assert_eq!(check["status"], status);
            assert_eq!(check["actual"], outputs[i]["pitch"]["stable"][unit]);
            assert_eq!(check["actual"].is_null(), exit == 2);
        }
        if exit == 0 {
            result["observation"]["modulation"]["outputs"][1]
                .as_object_mut()
                .unwrap()
                .remove("pitch");
            assert!(!report.is_valid(&doc));
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn vibrato_suite_does_not_substitute_zero_for_missing_pitch_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vibrato.yaml");
    let suite = r#"version: 1
plugin: vibrato.vst3
tests:
  - id: pitch
    measure_ms: 1000
    signal: {type: modulation, frequency_hz: 1000, level_dbfs_peak: -18}
    analyze: [modulation]
    expect:
      frequency_rate_hz: {target: 5, tolerance: 0.001}
      frequency_depth_hz: {target: 5, tolerance: 0.01}
      phase_rate_hz: {target: 5, tolerance: 0.001}
      phase_depth_rad: {target: 1, tolerance: 0.002}
"#;
    let validator = schema(include_str!("../../docs/src/suite-v1.schema.json"));
    validator
        .validate(&yaml_serde::from_str(suite).unwrap())
        .unwrap();
    std::fs::write(&path, suite).unwrap();
    let report = contract::validator(artifacts::TEST);
    for (name, exit, status) in [("vibrato", 0, "pass"), ("tremolo", 2, "unavailable")] {
        let mut cmd = Command::new(DSPR);
        cmd.arg("test")
            .arg(&path)
            .args(["--plugin", &fixture(name), "--json"]);
        let doc: Value = serde_json::from_str(&run(&mut cmd, exit)).unwrap();
        report.validate(&doc).unwrap();
        let case = &doc["results"][0];
        let checks = case["assertions"].as_array().unwrap();
        assert_eq!(checks.len(), 8);
        for check in checks {
            assert_eq!(check["status"], status);
            assert_eq!(check["actual"].is_null(), exit == 2);
        }
        if exit == 2 {
            // Half a tremolo cycle still has a measured trace, but no reliable fit.
            for row in case["observation"]["modulation"]["outputs"]
                .as_array()
                .unwrap()
            {
                assert!(row["points"][0]["amplitude_peak"].is_number());
                assert!(row["amplitude"].is_null());
            }
        }
    }
}
