//! The motion grid is an ordered list of individually readable compare reports.
#[path = "support/contract.rs"]
mod contract;

use serde_json::{Value, json};
use std::process::Command;
use std::sync::LazyLock;

static COMPARE: LazyLock<jsonschema::Validator> =
    LazyLock::new(|| contract::validator(include_str!("../docs/src/compare-v1.schema.json")));

fn motion() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_dspr"));
    command.args(["compare", "missing-a.vst3", "missing-b.vst3", "motion"]);
    command
}

fn failure(command: &mut Command) -> Value {
    let output = command.arg("--json").output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
    COMPARE.validate(&doc).unwrap();
    doc
}

#[test]
fn each_unloadable_pair_keeps_the_requested_map_and_independent_exit() {
    let doc = failure(motion().args([
        "--metric",
        "spectrum",
        "--axis",
        "normalized:Gain=1,0.5",
        "Level=50 units,25 units",
        "--map",
        "-",
        "normalized:Trim=1",
        "--held-out",
        "2",
    ]));
    assert_eq!(doc["comparison"], "motion_spectrum_grid", "{doc}");
    assert_eq!(doc["axis_row"], 1);
    let points = doc["points"].as_array().unwrap();
    assert_eq!(points.len(), 2);
    assert_ne!(points[0]["id"], points[1]["id"]);
    for (i, point) in points.iter().enumerate() {
        assert_eq!(point["index"], i + 1);
        assert_eq!(point["role"], ["calibration", "held_out"][i]);
        assert_eq!(point["exit_code"], 2);
        let report = &point["report"];
        COMPARE.validate(report).unwrap();
        assert!(report["reference"]["error"].is_object());
        assert!(report["candidate"]["error"].is_object());
        let map = &report["control_map"];
        assert_eq!(map[0]["reference"]["mode"], "normalized");
        assert_eq!(map[0]["reference"]["request"], ["Gain=1", "Gain=0.5"][i]);
        assert_eq!(
            map[0]["candidate"]["request"],
            ["Level=50 units", "Level=25 units"][i]
        );
        assert_eq!(map[1]["candidate"]["request"], "Trim=1");
    }
}

#[test]
fn grid_options_cannot_silently_change_an_ordinary_comparison() {
    let help = motion().arg("--help").output().unwrap();
    assert!(help.status.success());
    let text = String::from_utf8(help.stdout).unwrap();
    for flag in ["--axis", "--held-out", "--metric spectrum"] {
        assert!(text.contains(flag), "{text}");
    }
    let peak = failure(motion().args(["--axis", "Gain=25,50"]));
    assert_eq!(peak["error"]["kind"], "invalid_metric");
    assert!(
        peak["error"]["message"]
            .as_str()
            .unwrap()
            .contains("--metric spectrum")
    );
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("reports");
    let artifacts = failure(
        motion()
            .args([
                "--metric",
                "spectrum",
                "--axis",
                "Gain=25,50",
                "--artifacts",
            ])
            .arg(&output),
    );
    assert_eq!(artifacts["error"]["kind"], "usage");
    assert!(!output.exists());
    let before = failure(
        Command::new(env!("CARGO_BIN_EXE_dspr"))
            .args(["compare", "a.vst3", "b.vst3", "--artifacts"])
            .arg(&output)
            .args(["motion", "--metric", "spectrum", "--axis", "Gain=25,50"]),
    );
    assert!(
        before["error"]["message"]
            .as_str()
            .unwrap()
            .contains("--artifacts")
    );
    assert!(!output.exists());
    for args in ["--held-out 1", "--axis Gain=25 --axis Rate=50"] {
        assert_eq!(
            failure(motion().args(args.split_whitespace()))["error"]["kind"],
            "usage"
        );
    }
}

#[test]
fn validate_every_axis_value_and_holdout_before_trying_either_build() {
    let long = format!("Gain={}", "a".repeat(4092));
    let many = format!(
        "Rate={}",
        (0..257)
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join(",")
    );
    for (args, kind) in [
        ("Gain=25,50 --held-out 0", "invalid_grid"),
        ("Gain=25,50 --held-out 3", "invalid_grid"),
        ("Gain=25,50 --held-out 1,1", "invalid_grid"),
        ("Gain=25,50 Level=25", "invalid_grid"),
        ("Gain=25,50 Level=25,", "invalid_parameter"),
        ("Gain=25,50 normalized:Level=1,NaN", "invalid_parameter"),
        ("normalized:Gain=.5,0.50", "invalid_grid"),
        ("Gain=25,50 Level=25,25", "invalid_grid"),
        (&long, "invalid_grid"),
        (&many, "invalid_grid"),
        ("Gain=25,50 --set Other=1", "invalid_map"),
    ] {
        let doc = failure(
            motion()
                .args(["--metric", "spectrum", "--axis"])
                .args(args.split_whitespace()),
        );
        assert_eq!(doc["error"]["kind"], kind, "{args}");
        assert!(doc.get("points").is_none());
    }
}

#[test]
fn narrow_scoring_still_budgets_every_stereo_bin_on_both_builds_before_rendering() {
    // 234 complete pulses × 1025 bins × stereo × two builds = 959,400 gains per point.
    let run = |axis| {
        failure(motion().args([
            "--metric",
            "spectrum",
            "--measure-ms",
            "10000",
            "--input",
            "left",
            "--output",
            "left",
            "--band-from-hz",
            "100",
            "--band-to-hz",
            "200",
            "--axis",
            axis,
        ]))
    };
    let over = run("Rate=0,104,255,64,180,25,30");
    assert_eq!(over["error"]["kind"], "spectrum_budget");
    assert!(over.get("points").is_none());
    assert!(
        over["error"]["message"]
            .as_str()
            .unwrap()
            .contains("--measure-ms")
    );
    let fits = run("Rate=0,104,255,64,180,25");
    assert_eq!(fits["points"].as_array().unwrap().len(), 6);
}

#[test]
fn long_settling_cannot_bypass_the_grid_frame_budget() {
    // 11 × 55 seconds × 48 kHz = 29,040,000 input frames per build,
    // but only two complete scored windows per position.
    let doc = failure(motion().args([
        "--metric",
        "spectrum",
        "--axis",
        "Rate=0,1,2,3,4,5,6,7,8,9,10",
        "--settle-ms",
        "54900",
        "--measure-ms",
        "100",
    ]));
    assert_eq!(doc["error"]["kind"], "invalid_grid");
    assert!(
        doc["error"]["message"]
            .as_str()
            .unwrap()
            .contains("--settle-ms")
    );
}

#[test]
fn failed_grid_position_keeps_both_errors_and_the_unresolved_axis() {
    let error = json!({"kind":"helper_crash", "message":"helper terminated"});
    let endpoint = json!({"mode":"display", "request":"Gain=25 units", "id":null, "units":null});
    let pair = json!({"version":1,"reference":{"error":error},"candidate":{"error":error},
        "control_map":[{"reference":endpoint,"candidate":endpoint}],"error":error});
    let doc = json!({"version":1,"comparison":"motion_spectrum_grid","axis_row":1,"points":[{
        "index":1,"id":"ab".repeat(32),"role":"held_out","exit_code":3,"report":pair
    }]});
    COMPARE.validate(&doc).unwrap();
    for (path, value) in [
        ("/axis_row", json!(0)),
        ("/points", json!([])),
        ("/points/0/index", json!(0)),
        ("/points/0/id", json!("missing")),
        ("/points/0/role", json!("winner")),
        ("/points/0/exit_code", json!(0)),
        ("/points/0/report/version", json!(2)),
        ("/points/0/report/control_map", json!([])),
        ("/points/0/report/reference/error/message", Value::Null),
    ] {
        let mut invalid = doc.clone();
        *invalid.pointer_mut(path).unwrap() = value;
        assert!(!COMPARE.is_valid(&invalid), "accepted invalid {path}");
    }
}
