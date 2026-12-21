use dspr::probe::{Layout, Plan, Settings, analyze_channels};
use dspr::steps::Steps;
use serde_json::{Value, json};

#[path = "support/contract.rs"]
mod contract;

#[test]
fn suite_requires_indexed_gains_and_a_matching_signal() {
    let source = include_str!("../examples/steps.yaml");
    let spec: Value = yaml_serde::from_str(source).unwrap();
    let schema = jsonschema::validator_for(
        &serde_json::from_str(include_str!("../docs/src/suite-v1.schema.json")).unwrap(),
    )
    .unwrap();
    schema.validate(&spec).unwrap();
    for (pointer, value) in [
        ("/signal/frequencies_hz", json!([1000.])),
        ("/signal/level_dbfs_peak", json!(-120.)),
        ("/signal/discard_frames", json!(-1)),
        ("/analyze", json!(["peak"])),
        ("/signal", json!({"type":"silence"})),
        ("/expect_steps/0/step", json!(0)),
        ("/expect_steps/0", json!({"step":1, "gain_db":{"min":0}})),
        ("/expect_steps", json!([])),
    ] {
        let mut bad = spec.clone();
        *bad["tests"][0].pointer_mut(pointer).unwrap() = value;
        assert!(!schema.is_valid(&bad), "accepted {pointer}");
    }
    for invalid in ["step: 0", "step: 1", "step: 4"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.yaml");
        std::fs::write(&path, source.replace("step: 3", invalid)).unwrap();
        let run = std::process::Command::new(env!("CARGO_BIN_EXE_dspr"))
            .arg("test")
            .arg(path)
            .arg("--json")
            .output()
            .unwrap();
        assert_eq!(run.status.code(), Some(2));
        let doc: Value = serde_json::from_slice(&run.stdout).unwrap();
        assert_eq!(doc["error"]["kind"], "invalid_suite");
        assert!(
            doc["error"]["message"]
                .as_str()
                .unwrap()
                .contains("expect_steps[1]")
        );
    }
}

#[test]
fn contract_keeps_silence_a_missing_fit_and_a_raw_fault_distinct() {
    use dspr::host::Format;
    use dspr::probe::{Plugin, Report};
    let plan = Plan::steps(settings(), sequence()).unwrap();
    let input = plan.input(37).unwrap();
    let mut output = vec![vec![0.; 1201]; 2];
    output[0][0] = f32::INFINITY;
    output[1][37 + 588..].fill(0.5);
    let analysis = analyze_channels(&plan, &input, &output, 37, 0).unwrap();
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
            binary_sha256: "ab".repeat(32)
        },
        parameters: vec![],
        sample_format: "float32",
        plan,
        latency_frames: 37,
        analysis: Some(analysis),
        rejection: None,
        diagnostics: vec![],
    });
    doc["version"] = json!(1);
    let rows = &doc["steps"]["rows"];
    for i in 0..2 {
        assert_eq!(rows[i]["outputs"][0]["rms_unavailable"], "invalid_audio");
        assert_eq!(
            rows[i]["outputs"][0]["fundamental_unavailable"],
            "invalid_audio"
        );
        assert_eq!(
            rows[i]["outputs"][1]["fundamental_unavailable"],
            "below_floor"
        );
    }
    assert_eq!(rows[0]["outputs"][1]["rms_unavailable"], "silent_output");
    assert!(rows[1]["outputs"][1]["rms_gain_db"].is_number());
    let schema = contract::validator(include_str!("../docs/src/measure-v1.schema.json"));
    schema.validate(&doc).unwrap();
    for (pointer, value) in [
        ("/steps/rows/0/outputs/1/rms_gain_db", json!(0)),
        ("/steps/rows/1/outputs/1/fundamental_gain_db", json!(0)),
        ("/steps/rows/1/outputs/0/channel", json!("right")),
        ("/steps/rows/0/measurement", Value::Null),
        ("/steps_plan/discard_frames", json!(-1)),
        ("/steps/sample_sha256", json!("missing")),
        ("/probe/type", json!("silence")),
    ] {
        let mut bad = doc.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        assert!(!schema.is_valid(&bad), "accepted {pointer}");
    }
    doc.as_object_mut().unwrap().remove("steps");
    assert!(!schema.is_valid(&doc));
}

fn settings() -> Settings {
    Settings {
        sample_rate_hz: 48_000,
        block_frames: 127,
        layout: Layout::Stereo,
        settle_ms: 0.25,
        measure_ms: 24.,
    }
}

fn sequence() -> Steps {
    Steps {
        frequencies_hz: vec![1000., 2000.],
        level_dbfs_peak: 0.,
        discard_frames: 96,
    }
}

#[test]
fn gains_use_only_each_post_discard_window_after_removing_latency_once() {
    let plan = Plan::steps(settings(), sequence()).unwrap();
    let input = plan.input(37).unwrap();
    let mut left = vec![9.; 37];
    left.extend(input[0].iter().map(|x| x * 0.5 + 0.5));
    left[37..37 + 108].fill(9.);
    left[37 + 588..37 + 684].fill(9.);
    let mut right = vec![0.; 37];
    right.extend(input[0].iter().map(|x| -x));
    let analysis = analyze_channels(&plan, &input, &[left, right], 37, 0).unwrap();
    let capture = analysis.steps.unwrap();
    assert_eq!(capture.removed_frames, 37);
    assert_eq!(capture.rows.len(), 2);
    for (i, row) in capture.rows.iter().enumerate() {
        assert_eq!(row.step, i + 1);
        assert_eq!(row.frequency_hz, [1000., 2000.][i]);
        assert_eq!(row.discard, [12..108, 588..684][i]);
        assert_eq!(row.measurement, [108..588, 684..1164][i]);
        let [l, r] = &row.outputs[..] else { panic!() };
        // Left power is 1/8 (AC) + 1/4 (DC), input 1/2, ratio 3/4.
        assert!((l.rms_gain_db.unwrap() + 1.24938737).abs() < 1e-6);
        assert!((l.fundamental_gain_db.unwrap() + 6.02059991).abs() < 1e-6);
        assert_eq!(r.rms_gain_db, Some(0.));
        assert_eq!(r.fundamental_gain_db, Some(0.));
    }
}

#[test]
fn preflight_checks_every_frequency_discard_budget_and_analysis() {
    for frequencies_hz in [
        vec![],
        vec![1000.],
        vec![1000.; 257],
        vec![1000., 24_000.],
        vec![1000., 999.],
        vec![1000., f64::NAN],
    ] {
        assert!(
            Plan::steps(
                settings(),
                Steps {
                    frequencies_hz,
                    ..sequence()
                }
            )
            .is_err()
        );
    }
    for discard_frames in [97, usize::MAX] {
        assert!(
            Plan::steps(
                settings(),
                Steps {
                    discard_frames,
                    ..sequence()
                }
            )
            .is_err()
        );
    }
    assert!(
        Plan::steps(
            Settings {
                measure_ms: 60_000.,
                ..settings()
            },
            sequence()
        )
        .is_err()
    );
    let plan = Plan::steps(settings(), sequence()).unwrap();
    assert!(
        plan.with_fft(dspr::spectrum::Options {
            fft_length: 128,
            window: dspr::spectrum::Window::Hann,
            overlap_frames: 0,
            band_from_hz: 0.,
            band_to_hz: None,
        })
        .is_err()
    );
}

#[test]
fn a_wrong_stimulus_cannot_label_an_unrelated_render() {
    let plan = Plan::steps(settings(), sequence()).unwrap();
    let mut input = plan.input(0).unwrap();
    for channel in &mut input {
        channel[588..].fill(0.);
    }
    assert!(analyze_channels(&plan, &input, &input, 0, 0).is_err());
}

#[test]
fn one_phase_continues_across_settling_and_the_frequency_change() {
    let plan = Plan::steps(settings(), sequence()).unwrap();
    let input = plan.input(37).unwrap();
    assert_eq!(input[0], input[1]);
    let x = &input[0];
    assert_eq!(x.len(), 1164);
    // Settling is 1/4 cycle, the first step another 12 cycles. Re-starting
    // either sine would lose this peak. At 2 kHz half a cycle takes 12 frames.
    for (frame, expected) in [(0, 0.), (12, 1.), (588, 1.), (600, -1.)] {
        assert!((x[frame] - expected).abs() < 1e-6, "frame {frame}");
    }
}
