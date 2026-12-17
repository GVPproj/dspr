use super::*;
use crate::host::Format;
use crate::probe::{self, Plugin};
use serde_json::{Value, json};
use std::sync::LazyLock;

const GAIN: &str = include_str!("../../examples/gain.yaml");
const RESPONSE: &str = include_str!("../../examples/response.yaml");
const TRANSFER: &str = include_str!("../../examples/transfer.yaml");
const SUITE_SCHEMA: &str = include_str!("../../docs/src/suite-v1.schema.json");

#[path = "../../tests/support/contract.rs"]
mod contract;

static REPORT: LazyLock<jsonschema::Validator> =
    LazyLock::new(|| contract::validator(include_str!("../../docs/src/test-v1.schema.json")));

fn parse(source: &str) -> Suite {
    Suite::parse(source, Path::new("cases"), None).unwrap()
}

fn document(report: Report, exit: u8) -> Value {
    assert_eq!(report.exit_code, exit);
    let mut value = serde_json::to_value(report).unwrap();
    value["version"] = json!(1);
    REPORT.validate(&value).unwrap();
    value
}

impl Suite {
    fn simulate(self, mut render: impl FnMut(Plan) -> Render) -> Report {
        self.execute(|_, _, plan, _| render(plan), &mut Artifacts::default())
    }
}

fn synthetic(plan: Plan, right: f32) -> (probe::Report, Option<probe::Audio>) {
    synthetic_with(plan, |output| {
        if let Some(channel) = output.get_mut(1) {
            for sample in channel {
                *sample *= right;
            }
        }
    })
}

fn synthetic_with(
    plan: Plan,
    process: impl FnOnce(&mut [Vec<f32>]),
) -> (probe::Report, Option<probe::Audio>) {
    let input = plan.stimulus(0).unwrap();
    let mut output = vec![input.clone(); plan.settings.layout.channels().len()];
    process(&mut output);
    let analysis = probe::analyze(&plan, &input, &output, 0, 0).unwrap();
    let report = probe::Report {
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
            binary_sha256: "a".repeat(64),
        },
        parameters: vec![],
        sample_format: "float32",
        plan,
        latency_frames: 0,
        analysis: Some(analysis),
        rejection: None,
        diagnostics: vec![],
    };
    (report, Some(probe::Audio { input, output }))
}

#[test]
fn handbook_starter_suite_is_valid() {
    let guide = include_str!("../../docs/src/test.md");
    let (_, block) = guide.split_once("```yaml\n").unwrap();
    let (yaml, _) = block.split_once("```").unwrap();
    let schema = jsonschema::validator_for(&serde_json::from_str(SUITE_SCHEMA).unwrap()).unwrap();
    schema
        .validate(&yaml_serde::from_str(yaml).unwrap())
        .unwrap();
    assert_eq!(parse(yaml).cases.len(), 1);
}

#[test]
fn versioned_examples_and_error_contract() {
    let schema = jsonschema::validator_for(&serde_json::from_str(SUITE_SCHEMA).unwrap()).unwrap();
    for (source, exit) in [
        (include_str!("../../examples/gain-pass.json"), 0),
        (include_str!("../../examples/gain-fail.json"), 1),
    ] {
        let mut doc: Value = serde_json::from_str(source).unwrap();
        REPORT.validate(&doc).unwrap();
        assert_eq!(doc["exit_code"], exit);
        let yaml = if exit == 1 {
            GAIN.replace("-6.0206", "-7.0206")
        } else {
            GAIN.to_owned()
        };
        let mut suite = yaml_serde::from_str::<Value>(&yaml).unwrap();
        schema.validate(&suite).unwrap();
        assert_eq!(parse(&yaml).cases.len(), 2);
        let target = &suite["tests"][0]["expect"]["gain_db"];
        for check in doc["results"][0]["assertions"].as_array().unwrap() {
            assert_eq!(&check["expected"], target);
            let delta = check["actual"].as_f64().unwrap() - target["target"].as_f64().unwrap();
            assert!((delta - f64::from(exit)).abs() < 0.01);
        }
        suite["tests"][0]["expect"]["gain_db"]["min"] = json!(-9);
        assert!(!schema.is_valid(&suite));
        doc["exit_code"] = json!(1 - exit);
        assert!(!REPORT.is_valid(&doc));
        doc["exit_code"] = json!(exit);
        doc["results"][0]["assertions"][0]["actual"] = Value::Null;
        assert!(!REPORT.is_valid(&doc));
    }
    REPORT
        .validate(&json!({"version":1, "error":{"kind":"invalid_suite", "message":"empty suite"}}))
        .unwrap();
}

#[test]
fn curve_examples_validate_and_bad_selectors_never_reach_the_host() {
    let schema = jsonschema::validator_for(&serde_json::from_str(SUITE_SCHEMA).unwrap()).unwrap();
    for source in [RESPONSE, TRANSFER] {
        schema
            .validate(&yaml_serde::from_str(source).unwrap())
            .unwrap();
        assert_eq!(parse(source).cases.len(), 1);
    }
    for bad in [
        RESPONSE.replace("[100, 1000, 10000]", "[100, 100.0, 10000]"),
        RESPONSE.replace("[100, 1000, 10000]", "[]"),
        RESPONSE.replace("frequency_hz: 100\n", "level_dbfs_peak: -24\n"),
        RESPONSE.replace(
            "frequency_hz: 100\n",
            "frequency_hz: 100\n        level_dbfs_peak: -24\n",
        ),
        RESPONSE.replace("frequency_hz: 100\n", "frequency_hz: 0\n"),
        RESPONSE.replace("gain_db:", "gain_dB:"),
        RESPONSE.replace("max: -12.6", "target: -12.6"),
        RESPONSE.replace("tolerance: 0.1", "tolerance: -0.1"),
        RESPONSE.replace("tolerance: 0.1", "tolerance: 0.1, min: 0"),
        RESPONSE.replace(
            "expect_points:",
            "expect: {gain_db: {min: 0}}\n    expect_points:",
        ),
        TRANSFER.replace("level_dbfs_peak: -12", "frequency_hz: 1000"),
        TRANSFER.replace("level_dbfs_peak: -12", "level_dbfs_peak: 1"),
        TRANSFER.replace("levels_dbfs_peak", "frequencies_hz"),
    ] {
        let value: Value = yaml_serde::from_str(&bad).unwrap();
        assert!(!schema.is_valid(&value), "schema accepted {bad}");
        assert!(
            Suite::parse(&bad, Path::new("."), None).is_err(),
            "accepted {bad}"
        );
    }
    // Cross-field constraints that JSON Schema cannot express.
    for bad in [
        RESPONSE.replace("frequency_hz: 100\n", "frequency_hz: 100.00000000001\n"),
        RESPONSE.replace("frequency_hz: 10000", "frequency_hz: 100"),
        RESPONSE.replace("max: -12.6", "min: -12, max: -13"),
        TRANSFER.replace("level_dbfs_peak: -12", "level_dbfs_peak: -15"),
        TRANSFER.replace(
            "levels_dbfs_peak: [-24, -18, -12, -6]",
            "levels_dbfs_peak: [-24, -18, -12, -6, 0, -0.0]",
        ),
    ] {
        assert!(
            Suite::parse(&bad, Path::new("."), None).is_err(),
            "accepted {bad}"
        );
    }
}

#[test]
fn response_pins_only_listed_points_and_uses_the_fit_not_rms() {
    let source = RESPONSE.replace("max: -12.6", "channel: right, min: 0, max: 0");
    let mut doc = document(
        parse(&source).simulate(|plan| {
            let (mut data, mut audio) = synthetic(plan, 1.0);
            let buffers = audio.as_mut().unwrap();
            // A DC component raises RMS without changing the fitted fundamental.
            for sample in &mut buffers.output[0] {
                *sample += 0.25;
            }
            data.analysis =
                Some(probe::analyze(&data.plan, &buffers.input, &buffers.output, 0, 0).unwrap());
            Ok((data, audio))
        }),
        0,
    );
    let points = &doc["results"][0]["points"];
    assert!(
        points[0]["observation"]["channels"][0]["gain_db"]
            .as_f64()
            .unwrap()
            > 10.0
    );
    assert_eq!(
        points[0]["assertions"][0]["actual"],
        points[0]["fundamental"][0]["fundamental_gain_db"]
    );
    assert_eq!(points[1]["assertions"], json!([]));
    assert_eq!(points[2]["assertions"].as_array().unwrap().len(), 1);
    assert_eq!(points[2]["assertions"][0]["channel"], "right");
    assert_eq!(points[2]["assertions"][0]["actual"], 0.0);
    doc["results"][0]["points"][2]["assertions"][0]["actual"] = Value::Null;
    assert!(!REPORT.is_valid(&doc));
}

#[test]
fn transfer_uses_unrounded_readings_and_ranks_errors_by_magnitude() {
    let source = "version: 1
plugin: test.vst3
tests:
  - id: near-limit
    probe: transfer
    levels_dbfs_peak: [-6, -12]
    expect_points:
      - {level_dbfs_peak: -12, gain_db: {channel: right, min: -6.0205999}}
      - {level_dbfs_peak: -6, gain_db: {channel: right, max: -6.020599915}}";
    let doc = document(parse(source).simulate(|plan| Ok(synthetic(plan, 0.5))), 1);
    let curve = &doc["results"][0];
    let first = &curve["points"][0]["assertions"][0];
    let second = &curve["points"][1]["assertions"][0];
    // Both compare equal at six decimals. The larger miss is negative.
    assert_eq!(first["status"], "fail");
    assert_eq!(second["status"], "fail");
    assert!(first["signed_error"].as_f64().unwrap() > 0.0);
    let worst = &curve["worst_error"];
    assert_eq!(worst["channel"], "right");
    assert_eq!(worst["level_dbfs_peak"], -12.0);
    assert_eq!(worst["signed_error"], second["signed_error"]);
    assert!(worst["signed_error"].as_f64().unwrap() < 0.0);
}

#[test]
fn missing_curve_gains_are_not_zero_or_skipped() {
    for source in [RESPONSE, TRANSFER] {
        let doc = document(parse(source).simulate(|plan| Ok(synthetic(plan, 0.0))), 2);
        let curve = &doc["results"][0];
        assert_eq!(curve["status"], "unavailable");
        let point = &curve["points"][0];
        let check = &point["assertions"][1];
        assert_eq!(check["status"], "unavailable");
        assert!(check["actual"].is_null() && check["signed_error"].is_null());
        if source == RESPONSE {
            assert_eq!(point["fundamental"][1]["unavailable"], "below_floor");
            assert_eq!(curve["points"][1]["status"], "unavailable");
        }
        assert!(curve["points"][2]["assertions"][0]["actual"].is_number());
    }
    let doc = document(
        parse(RESPONSE).simulate(|_| Err(Diagnostic::invalid("no_host", "not rendered"))),
        2,
    );
    let curve = &doc["results"][0];
    assert!(curve["worst_error"].is_null());
    assert_eq!(curve["points"][0]["assertions"][0]["status"], "not_run");
}

#[test]
fn artifacts_are_one_based_once_per_failed_render_even_with_multiple_bad_channels() {
    let mut suite = parse(GAIN);
    suite.cases.extend(parse(RESPONSE).cases);
    suite.cases.extend(parse(TRANSFER).cases);
    let mut renders = 0;
    let dir = tempfile::tempdir().unwrap();
    let mut artifacts = Artifacts::new(dir.path().into());
    let report = suite.execute(
        |_, _, plan, _| {
            renders += 1;
            if renders == 2 {
                return Err(Diagnostic::invalid("no_host", "not rendered"));
            }
            // Non-finite output at the unasserted 1 kHz response point.
            Ok(synthetic(plan, if renders == 4 { f32::NAN } else { 1.0 }))
        },
        &mut artifacts,
    );
    assert_eq!(renders, 9);
    let files = serde_json::to_value(artifacts).unwrap();
    let captured: Vec<_> = files["audio"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            (
                a["case_index"].as_u64().unwrap(),
                a["point_index"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(captured, [(1, 1), (3, 2), (3, 3), (4, 3), (4, 4)]);
    assert_eq!(
        files["plots"],
        json!([
            {"case_index":3,"svg":"case-3-response.svg"},
            {"case_index":4,"svg":"case-4-transfer.svg"}
        ])
    );
    let doc = document(report, 2);
    assert_eq!(doc["results"][2]["points"][1]["status"], "invalid_audio");
}

mod distortion;
mod dynamics;
mod plots;
mod signal;

#[test]
fn reject_malformed_and_incompatible_requests_before_hosting() {
    let invalid = |s: &str| {
        assert!(
            Suite::parse(s, Path::new("."), None).is_err(),
            "accepted {s}"
        )
    };
    invalid("version: 1\nplugin: test.vst3\ntests: []");
    for (old, new) in [
        ("version: 1", "version: 2"),
        ("known-gain", "quiet-output"),
        ("known-gain", "''"),
        ("block_frames", "block_size"),
        ("48000", "100"),
        ("512", "8193"),
        ("1000", "24000"),
        ("-18", "null"),
        ("-18", ".nan"),
        ("probe: silence", "probe: silence\n    frequency_hz: 1000"),
        ("rms:", "gain_db:"),
        ("rms:", "rmz:"),
        ("rms:", "dc_offset:"),
        ("min: -0.00001", "min: 1"),
        ("max: 0 }", "max: .inf }"),
        ("max: 0 }", "max: 0, max: 1 }"),
        ("max: 0 }", "max: 0, channel: mono }"),
        ("tolerance: 0.01", "min: -7"),
        ("tolerance: 0.01", "tolerance: -1"),
        ("tolerance: 0.01", "tolerance: 1, max: 1"),
        ("text: \"25 units\"", "normalized: -1"),
        ("text: \"25 units\"", "text: 25"),
        ("text: \"25 units\"", "text: wrong, normalized: 0.5"),
    ] {
        invalid(&GAIN.replace(old, new));
    }
    invalid("version: 1\nplugin: test.vst3\ntests: [{id: empty, probe: tone, expect: {}}]");
}

#[test]
fn right_only_failure_and_explicit_channel_scope_compare_unrounded_values() {
    let yaml = GAIN.replace("-6.0206", "0").replace("0.01", "0");
    let render = |yaml: &str| parse(yaml).simulate(|plan| Ok(synthetic(plan, 0.999999)));
    let doc = document(render(&yaml), 1);
    let checks = &doc["results"][0]["assertions"];
    assert_eq!(checks[0]["status"], "pass");
    assert_eq!(checks[1]["channel"], "right");
    assert_eq!(checks[1]["status"], "fail");
    let delta = checks[1]["signed_error"].as_f64().unwrap();
    assert!(delta < 0.0 && delta > -0.0001);
    assert_eq!(doc["results"][1]["status"], "pass");
    let scoped = document(
        render(&yaml.replace("target: 0", "channel: left, target: 0")),
        0,
    );
    assert_eq!(
        scoped["results"][0]["assertions"].as_array().unwrap().len(),
        1
    );
}

#[test]
fn boundary_is_inclusive_but_silent_log_levels_are_unavailable() {
    let yaml = GAIN
        .replace("-6.0206", "-0.01")
        .replace("min: -0.00001, max: 0.00001", "min: 0, max: 0");
    let render = |yaml: &str| parse(yaml).simulate(|plan| Ok(synthetic(plan, 1.0)));
    let doc = document(render(&yaml), 0);
    assert_eq!(doc["results"][0]["assertions"][0]["signed_error"], 0.01);
    let doc = document(render(&yaml.replace("rms:", "rms_dbfs:")), 2);
    let quiet = &doc["results"][1];
    assert_eq!(quiet["status"], "unavailable");
    assert!(quiet["assertions"][2]["actual"].is_null());
    assert_eq!(quiet["assertions"][2]["status"], "unavailable");
}

#[test]
fn unavailable_metric_outranks_a_failed_assertion_in_both_orders() {
    let yaml = GAIN
        .replace("rms:", "peak_dbfs:")
        .replace("target: -6.0206, tolerance: 0.01", "max: -1");
    for reverse in [false, true] {
        let mut suite = parse(&yaml);
        if reverse {
            suite.cases.reverse();
        }
        let doc = document(suite.simulate(|plan| Ok(synthetic(plan, 1.0))), 2);
        let failed = &doc["results"][usize::from(reverse)];
        assert_eq!(failed["status"], "fail");
        assert_eq!(failed["assertions"][0]["signed_error"], 1.0);
        assert_eq!(
            doc["results"][usize::from(!reverse)]["status"],
            "unavailable"
        );
    }
}

#[test]
fn mixed_failures_keep_order_and_highest_exit_even_when_first_case_fails() {
    for (first, second) in [(1, 2), (1, 3), (2, 3)] {
        for order in [[first, second], [second, first]] {
            let mut actions = order.into_iter();
            let doc = document(
                parse(GAIN).simulate(|plan| match actions.next().unwrap() {
                    1 => Ok(synthetic(plan, f32::NAN)),
                    exit => Err(Diagnostic {
                        kind: "synthetic",
                        message: "error".into(),
                        exit,
                    }),
                }),
                second,
            );
            for (i, code) in order.into_iter().enumerate() {
                let row = &doc["results"][i];
                assert_eq!(row["test_id"], ["known-gain", "quiet-output"][i]);
                assert_eq!(
                    row["status"],
                    match code {
                        1 => "invalid_audio",
                        2 => "environment_error",
                        _ => "execution_error",
                    }
                );
            }
        }
    }
}

#[test]
fn missing_audio_or_rejected_settings_cannot_pass() {
    let doc = document(
        parse(GAIN).simulate(|plan| {
            let (mut report, audio) = synthetic(plan, 1.0);
            if matches!(report.plan.probe, Probe::Tone { .. }) {
                report.analysis = None;
            } else {
                report.rejection = Some(Diagnostic::invalid("readback_mismatch", "drift"));
            }
            Ok((report, audio))
        }),
        2,
    );
    for case in doc["results"].as_array().unwrap() {
        assert_eq!(case["status"], "environment_error");
        assert_eq!(case["assertions"][0]["status"], "not_run");
    }
}
