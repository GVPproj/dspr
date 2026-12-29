#[path = "support/contract.rs"]
mod contract;

#[path = "support/render.rs"]
mod render_contract;
#[path = "support/wav.rs"]
pub mod wav;

use assert_cmd::Command;
use render_contract::{SCHEMA, report};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use wav::float;

fn render(plugin: &str, input: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_dspr"));
    cmd.args(["render", plugin]).arg(input);
    cmd
}

#[test]
fn render_help_matches_the_json_contract() {
    let result = Command::new(env!("CARGO_BIN_EXE_dspr"))
        .args(["render", "--help", "--json"])
        .output()
        .unwrap();
    assert!(result.status.success());
    let doc: Value = serde_json::from_slice(&result.stdout).unwrap();
    SCHEMA.validate(&doc).unwrap();
    assert!(doc["help"].as_str().unwrap().contains("--output"));
}

fn schedule() -> Value {
    json!([{
        "requested_frame": 512, "dispatched_frame": 512, "id": 0, "title": "Gain",
        "setting": {"mode": "normalized", "request": "Gain=0.5", "resolved_normalized": 0.5, "quantized": false},
        "readback": {"processed_frames": 512, "effective_normalized": 0.5, "display": null}
    }])
}

#[test]
fn saved_render_requires_complete_schedule_readback() {
    let mut recipe: Value =
        serde_json::from_str(include_str!("../docs/src/recipes/response/report.json")).unwrap();
    let doc = &mut recipe["results"][0]["points"][0]["observation"];
    doc["probe"] = json!({"type": "wav"});
    doc["settings"]["settle_ms"] = json!(0);
    doc["settling"]["end"] = json!(0);
    doc["measurement"] = json!({"start": 0, "end": 24000});
    doc["source"] = json!({"format": "float32", "frames": 24000, "encoding": "float32_le_interleaved",
        "file_sha256": "ab".repeat(32), "sample_sha256": "cd".repeat(32)});
    doc["destination"] = json!("wet.wav");
    doc["output"] = doc["source"].clone();
    SCHEMA.validate(doc).unwrap();
    doc["schedule"] = schedule();
    SCHEMA.validate(doc).unwrap();
    for path in [
        "/schedule/0/dispatched_frame",
        "/schedule/0/readback",
        "/schedule/0/readback/effective_normalized",
    ] {
        let mut bad = doc.clone();
        *bad.pointer_mut(path).unwrap() = Value::Null;
        assert!(!SCHEMA.is_valid(&bad), "accepted null {path}");
    }
    doc["schedule"][0]["first_mismatch"] = doc["schedule"][0]["readback"].clone();
    assert!(!SCHEMA.is_valid(doc));
}

#[test]
fn failed_render_preserves_mismatches_and_undispatched_events() {
    let mut doc = json!({"version": 1, "schedule": schedule(),
        "error": {"kind": "readback_mismatch", "message": "Gain drifted"}});
    let mut pending = doc["schedule"][0].clone();
    pending["requested_frame"] = json!(1536);
    pending["dispatched_frame"] = Value::Null;
    pending["readback"] = Value::Null;
    doc["schedule"].as_array_mut().unwrap().push(pending);
    doc["schedule"][0]["first_mismatch"] =
        json!({"processed_frames": 1024, "effective_normalized": null, "display": null});
    SCHEMA.validate(&doc).unwrap();
    contract::reject_missing(
        &SCHEMA,
        &doc,
        &[
            "/schedule/0/requested_frame",
            "/schedule/0/id",
            "/schedule/0/title",
            "/schedule/0/setting",
            "/schedule/0/setting/quantized",
            "/schedule/0/readback/processed_frames",
            "/schedule/0/readback/display",
            "/schedule/0/first_mismatch/effective_normalized",
            "/schedule/1/dispatched_frame",
            "/schedule/1/readback",
        ],
    );
    doc["schedule"] = json!([]);
    assert!(!SCHEMA.is_valid(&doc));
}

#[test]
fn requires_a_new_destination_even_for_aliases_and_dangling_links() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("dry.wav");
    float(&input, 1, &[1.25]);
    let original = fs::read(&input).unwrap();
    let cmd = || render("missing.vst3", &input);
    assert_eq!(report(&mut cmd(), 2)["error"]["kind"], "usage");
    assert_eq!(
        report(cmd().args(["--output", ""]), 2)["error"]["kind"],
        "usage"
    );
    let other = dir.path().join("wet.wav");
    fs::write(&other, b"keep me").unwrap();
    let alias = dir.path().join("alias.wav");
    fs::hard_link(&input, &alias).unwrap();
    let check = |path: &Path| {
        let doc = report(cmd().arg("--output").arg(path), 2);
        assert_eq!(doc["error"]["kind"], "output_exists");
    };
    for path in [&input, &other, &alias, dir.path()] {
        check(path);
    }
    #[cfg(unix)]
    {
        let link = dir.path().join("link.wav");
        let missing = dir.path().join("not-there.wav");
        std::os::unix::fs::symlink(&missing, &link).unwrap();
        check(&link);
        assert_eq!(fs::read_link(link).unwrap(), missing);
        assert!(!missing.exists());
    }
    assert_eq!(fs::read(&input).unwrap(), original);
    assert_eq!(fs::read(&alias).unwrap(), original);
    assert_eq!(fs::read(other).unwrap(), b"keep me");
}

#[test]
fn rejects_invalid_sources_controls_and_analysis_flags_before_loading() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("dry.wav");
    let output = dir.path().join("wet.wav");
    let reject = |flags: &[&str], exit, kind| {
        let doc = report(
            render("missing.vst3", &input)
                .arg("--output")
                .arg(&output)
                .args(flags),
            exit,
        );
        assert_eq!(doc["error"]["kind"], kind, "{doc}");
        assert!(!output.exists());
    };
    fs::write(&input, b"not a WAV").unwrap();
    reject(&[], 2, "invalid_wav");
    float(&input, 1, &[0.0, f32::INFINITY]);
    reject(&[], 1, "non_finite_input");
    float(&input, 1, &[0.25]);
    reject(&["--layout", "stereo"], 2, "source_mismatch");
    reject(&["--sample-rate-hz", "48000"], 2, "source_mismatch");
    reject(&["--set-normalized", "Gain=2"], 2, "invalid_parameter");
    for flag in ["--settle-ms", "--measure-ms", "--artifacts"] {
        reject(&[flag, "1"], 2, "usage");
    }
    #[cfg(not(all(feature = "hosting", target_os = "macos", target_arch = "aarch64")))]
    reject(&[], 2, "no_host");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}
