use super::*;
use crate::host::Format;
use crate::probe::{self, Plugin};
use serde_json::{Value, json};
use std::sync::LazyLock;

const GAIN: &str = include_str!("../../examples/gain.yaml");
const SUITE_SCHEMA: &str = include_str!("../../docs/site/public/suite-v1.schema.json");

#[path = "../../tests/support/contract.rs"]
mod contract;

static REPORT: LazyLock<jsonschema::Validator> = LazyLock::new(|| {
    contract::validator(include_str!("../../docs/site/public/test-v1.schema.json"))
});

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

fn synthetic(plan: Plan, right: f32) -> probe::Report {
    let input = plan.stimulus(0).unwrap();
    let output = [input.clone(), input.iter().map(|v| v * right).collect()];
    let analysis = probe::analyze(&plan, &input, &output, 0, 0).unwrap();
    probe::Report {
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
    }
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
    let render = |yaml: &str| parse(yaml).execute(|_, _, plan, _| Ok(synthetic(plan, 0.999999)));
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
    let render = |yaml: &str| parse(yaml).execute(|_, _, plan, _| Ok(synthetic(plan, 1.0)));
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
        let doc = document(suite.execute(|_, _, plan, _| Ok(synthetic(plan, 1.0))), 2);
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
                parse(GAIN).execute(|_, _, plan, _| match actions.next().unwrap() {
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
        parse(GAIN).execute(|_, _, plan, _| {
            let mut report = synthetic(plan, 1.0);
            if matches!(report.plan.probe, Probe::Tone { .. }) {
                report.analysis = None;
            } else {
                report.rejection = Some(Diagnostic::invalid("readback_mismatch", "drift"));
            }
            Ok(report)
        }),
        2,
    );
    for case in doc["results"].as_array().unwrap() {
        assert_eq!(case["status"], "environment_error");
        assert_eq!(case["assertions"][0]["status"], "not_run");
    }
}
