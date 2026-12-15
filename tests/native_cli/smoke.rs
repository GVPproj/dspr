use super::{AU, SMOKE, VST, report, report_with_log, run, smoke};
use assert_cmd::Command;
use rustix::process::{Pid, test_kill_process};
use serde_json::{Value, json};
use std::os::unix::fs::symlink;
use std::path::Path;

fn assert_db(actual: &Value, expected: f64) {
    let actual = actual.as_f64().unwrap();
    assert!(
        (actual - expected).abs() <= 0.01,
        "{actual} dB, expected {expected} ±0.01 dB"
    );
}

fn check_gain(bundle: &str, latency: u32, offset_db: f64, onset: Option<u32>) -> Value {
    let mut cmd = smoke();
    let (stimulus, start) = if onset.is_some() {
        cmd.arg("--transition");
        ("step", 1024)
    } else {
        ("reference_tone", 0)
    };
    let mismatch = offset_db != 0.0 || onset.is_some_and(|frame| frame != 511);
    let doc = report(cmd.arg(bundle), i32::from(mismatch));
    assert_eq!(
        doc["bundle"],
        json!(Path::new(bundle).canonicalize().unwrap())
    );
    assert_eq!(doc["stimulus"], stimulus);
    assert_eq!(doc["sample_rate_hz"], 48000);
    assert_eq!(doc["block_frames"], 512);
    let renders = doc["renders"].as_array().unwrap();
    assert_eq!(renders.len(), 2);
    for (point, target) in renders.iter().zip([0.0, -6.0]) {
        assert_eq!(point["requested_db"].as_f64(), Some(target));
        assert_db(&point["readback_db"], target);
        assert_eq!(point["latency_frames"], latency);
        assert_eq!(point["removed_frames"], latency);
        assert_eq!(point["tail_frames"], 0);
        assert_eq!(point["compensation"], "host");
        assert_eq!(point["window"], json!({"start": start, "end": 48000}));
        if let Some(frame) = onset {
            assert_eq!(point["transition_frames"], json!([frame, frame]));
        }
        let gains = point["gain_db"].as_array().unwrap();
        assert_eq!(gains.len(), 2);
        for gain in gains {
            assert_db(gain, target + offset_db);
        }
    }
    doc
}

#[test]
#[ignore = "requires native fixtures and host_smoke"]
fn vst_and_au_match_and_the_requested_au_build_is_rendered() {
    let vst = check_gain(VST, 480, 0.0, None);
    let au = check_gain(AU, 0, 0.0, None);
    for render in 0..2 {
        for channel in 0..2 {
            assert_db(
                &vst["renders"][render]["gain_db"][channel],
                au["renders"][render]["gain_db"][channel].as_f64().unwrap(),
            );
        }
    }
    // Same identity and readback, but the second build halves the samples again.
    let half = check_gain(
        "target/fixtures/half/plughost-test-au.component",
        0,
        20.0 * 0.5_f64.log10(),
        None,
    );
    assert_eq!(au["class_id"], half["class_id"]);
}

#[test]
#[ignore = "requires native fixtures and host_smoke"]
fn only_declared_latency_is_removed() {
    for (variant, declared, onset) in [("zero", 0, 511), ("delay37", 37, 511), ("hidden37", 0, 548)]
    {
        let bundle = format!("target/fixtures/{variant}/plughost-test-delay.vst3");
        check_gain(&bundle, declared, 0.0, Some(onset));
    }
}

#[test]
#[ignore = "requires native fixtures and host_smoke"]
fn schema_rejects_invalid_render_order_and_stimulus() {
    let mut doc = check_gain(VST, 480, 0.0, None);
    for (a, b) in [(0, 0), (1, 1), (1, 0)] {
        let mut invalid = doc.clone();
        invalid["renders"] = json!([doc["renders"][a], doc["renders"][b]]);
        assert!(!SMOKE.is_valid(&invalid));
    }
    let mut invalid = doc.clone();
    invalid["renders"][0]["transition_frames"] = json!([511, 511]);
    assert!(!SMOKE.is_valid(&invalid));
    doc["stimulus"] = json!("step");
    assert!(!SMOKE.is_valid(&doc));
}

#[test]
#[ignore = "requires native fixtures and host_smoke"]
fn non_finite_output_is_a_failed_check() {
    let doc = report(
        smoke().arg("target/fixtures/nonfinite/plughost-test-delay.vst3"),
        1,
    );
    assert_eq!(doc["error"]["kind"], "non_finite_output");
}

#[test]
#[ignore = "requires native fixtures and host_smoke"]
fn processing_failure_preserves_diagnostics() {
    let (doc, log) = report_with_log(
        smoke().arg("target/fixtures/plughost-test-start-failure.vst3"),
        3,
    );
    assert_eq!(doc["error"]["kind"], "host_failure");
    assert!(
        doc["error"]["message"]
            .as_str()
            .unwrap()
            .contains("process call failed")
    );
    assert!(log.contains("process call failed"), "{log}");
}

#[test]
#[ignore = "requires native fixtures and host_smoke"]
fn failed_helpers_are_reaped_without_retry_and_a_fresh_render_works() {
    for (variant, kind) in [
        ("crash-in-process", "helper_crashed"),
        ("crash-on-destroy", "helper_crashed"),
        ("latency-overflow", "helper_timeout"),
        ("hang-in-process", "helper_timeout"),
        ("hang-on-scan", "helper_timeout"),
    ] {
        let bundle = format!("target/fixtures/plughost-test-{variant}.vst3");
        let (doc, log) = report_with_log(smoke().arg(bundle), 3);
        assert_eq!(doc["error"]["kind"], kind, "{variant}: {doc}");
        let message = doc["error"]["message"].as_str().unwrap();
        assert!(!message.is_empty());
        if variant == "latency-overflow" {
            assert!(message.contains("render deadline"));
        }
        if variant == "crash-on-destroy" {
            assert!(message.contains("shutdown"));
        }
        let mut attempts = log.split("fixture fault pid=").skip(1);
        let fault = attempts.next().expect("missing fixture PID");
        assert!(attempts.next().is_none(), "{log}");
        let pid = fault.split_whitespace().next().unwrap().parse().unwrap();
        assert_eq!(
            test_kill_process(Pid::from_raw(pid).unwrap()),
            Err(rustix::io::Errno::SRCH)
        );
        check_gain(VST, 480, 0.0, None);
    }
}

#[test]
#[ignore = "requires native fixtures and host_smoke"]
fn invalid_requests_match_the_guide_and_reject_misleading_paths() {
    let doc = report(smoke().arg("effect.clap"), 2);
    let guide = include_str!("../../docs/site/src/content/docs/guides/native-fixtures.md");
    let (_, example) = guide.split_once("```json\n").unwrap();
    let (error, _) = example.split_once("```").unwrap();
    assert_eq!(doc, serde_json::from_str::<Value>(error).unwrap());

    let tmp = tempfile::tempdir().unwrap();
    let alias = tmp.path().join("other.component");
    assert_eq!(
        report(smoke().arg(&alias), 2)["error"]["kind"],
        "invalid_bundle"
    );
    symlink(Path::new(VST).canonicalize().unwrap(), &alias).unwrap();
    assert_eq!(
        report(smoke().arg(&alias), 2)["error"]["kind"],
        "invalid_bundle"
    );
}

#[test]
#[ignore = "requires native fixtures and host_smoke"]
fn rejects_an_intel_only_bundle() {
    let tmp = tempfile::tempdir().unwrap();
    let bundle = tmp.path().join("plughost-test-delay.vst3");
    run(Command::new("cp").args(["-R", VST]).arg(&bundle), 0);
    let binary = bundle.join("Contents/MacOS/plughost-test-delay");
    // Link an empty Intel bundle without requiring an Intel Rust target.
    run(
        Command::new("cc")
            .args([
                "-arch",
                "x86_64",
                "-bundle",
                "-x",
                "assembler",
                "/dev/null",
                "-o",
            ])
            .arg(binary),
        0,
    );
    let doc = report(smoke().arg(bundle), 2);
    assert_eq!(doc["error"]["kind"], "unsupported_architecture");
}
