#[path = "support/contract.rs"]
mod contract;

use serde_json::{Value, json};
use std::fs;
use std::process::Command;

const DSPR: &str = env!("CARGO_BIN_EXE_dspr");
const TEST: &str = include_str!("../docs/site/public/test-v1.schema.json");
const MEASURE: &str = include_str!("../docs/site/public/measure-v1.schema.json");

#[test]
fn invalid_experiments_keep_diagnostics_and_never_claim_rendered_points() {
    for (args, kind, schema) in [
        (&["test", "missing.yaml"][..], "invalid_suite", TEST),
        (
            &["measure", "missing.vst3", "tone", "--frequency-hz", "0"],
            "invalid_frequency",
            MEASURE,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = Command::new(DSPR);
        cmd.args(args)
            .arg("--artifacts")
            .arg(dir.path())
            .arg("--json");
        let output = cmd.output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
        contract::validator(schema).validate(&doc).unwrap();
        assert_eq!(doc["error"]["kind"], kind);
        assert_eq!(
            doc["artifacts"],
            json!({"report":"report.json", "settings":"settings.json", "audio":[]})
        );
        let report = dir.path().join("report.json");
        assert_eq!(fs::read(&report).unwrap(), output.stdout);
        let settings = fs::read(dir.path().join("settings.json")).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&settings).unwrap(),
            json!({"version":1,"points":[]})
        );
        let again = cmd.output().unwrap();
        assert_eq!(again.status.code(), Some(3));
        let failed: Value = serde_json::from_slice(&again.stdout).unwrap();
        contract::validator(schema).validate(&failed).unwrap();
        assert_eq!(failed["error"], doc["error"]);
        assert_eq!(failed["artifacts"]["error"]["kind"], "artifact_io");
        assert!(failed["artifacts"].get("report").is_none());
        assert!(failed["artifacts"].get("settings").is_none());
        assert_eq!(fs::read(report).unwrap(), output.stdout);
    }
}

#[test]
fn unwritable_destination_does_not_hide_suite_results_or_claim_missing_files() {
    let temp = tempfile::tempdir().unwrap();
    let suite = temp.path().join("input.yaml");
    let source = include_str!("../examples/gain.yaml");
    fs::write(&suite, source).unwrap();
    let output = Command::new(DSPR)
        .arg("test")
        .arg(&suite)
        .args(["--plugin", "missing.vst3", "--json", "--artifacts"])
        .arg(&suite)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
    contract::validator(TEST).validate(&doc).unwrap();
    assert_eq!(doc["exit_code"], 3);
    assert_eq!(doc["artifacts"]["error"]["kind"], "artifact_io");
    assert_eq!(doc["artifacts"]["audio"], json!([]));
    assert!(doc["artifacts"].get("report").is_none());
    assert!(doc["artifacts"].get("settings").is_none());
    assert!(doc["results"][0]["observation"]["error"]["kind"].is_string());
    assert_eq!(fs::read_to_string(suite).unwrap(), source);
}
