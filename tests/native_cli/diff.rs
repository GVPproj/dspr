use super::*;

fn fixture(name: &str) -> String {
    format!("target/fixtures/{name}/plughost-test-delay.vst3")
}

#[test]
#[ignore = "requires native fixtures"]
fn mapped_diff_matches_live_coverage_and_worst_cells_without_reloading_either_effect() {
    let dir = tempfile::tempdir().unwrap();
    let reference = fixture("gain");
    let candidate = fixture("level");
    let a = dir.path().join("reference.json");
    let b = dir.path().join("candidate.json");
    let flags = [
        "--input",
        "left",
        "--measure-ms",
        "250",
        "--block-frames",
        "127",
    ];
    let map = [
        "--map",
        "Gain=25 units",
        "Level=25 units",
        "--map",
        "-",
        "normalized:Output Trim=0.5",
    ];
    for (file, bundle, edits) in [
        (&a, &reference, &["--set", "Gain=25 units"][..]),
        (
            &b,
            &candidate,
            &[
                "--set",
                "Level=25 units",
                "--set-normalized",
                "Output Trim=0.5",
            ][..],
        ),
    ] {
        let doc = measure::json_report(
            Command::new(DSPR)
                .args(["measure", bundle, "motion"])
                .args(flags)
                .args(edits),
            0,
        );
        std::fs::write(file, serde_json::to_vec(&doc).unwrap()).unwrap();
    }
    let sentinel = dir.path().join("loaded");
    for (selection, exit) in [(&["--output", "left"][..], 0), (&[][..], 2)] {
        let band = ["--band-from-hz", "100", "--band-to-hz", "16000", "--json"];
        let live: Value = serde_json::from_str(&run(
            Command::new(DSPR)
                .args([
                    "compare", &reference, &candidate, "motion", "--metric", "spectrum",
                ])
                .args(flags)
                .args(map)
                .args(band)
                .args(selection),
            exit,
        ))
        .unwrap();
        let saved: Value = serde_json::from_str(&run(
            Command::new(DSPR)
                .env("DSPR_LOAD_SENTINEL", &sentinel)
                .arg("diff")
                .arg(&a)
                .arg(&b)
                .args(map)
                .args(band)
                .args(selection),
            exit,
        ))
        .unwrap();
        assert!(!sentinel.exists());
        let schema = contract::validator(include_str!("../../docs/src/diff-v1.schema.json"));
        schema.validate(&saved).unwrap();
        assert_eq!(saved["control_map"], live["control_map"]);
        assert_eq!(saved["motion_spectrum"], live["motion_spectrum"]);
        assert_eq!(saved["motion_spectrum"]["outputs"][0]["matched"], 3390);
        if exit == 2 {
            assert_eq!(saved["error"]["kind"], "low_coverage");
            assert_eq!(saved["motion_spectrum"]["outputs"][1]["matched"], 0);
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn diff_explains_why_a_real_capture_is_unusable_even_when_both_files_agree() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("observation.json");
    for (name, compact, exit, reason) in [
        ("gain", true, 0, "compact"),
        ("infinity", false, 1, "first_non_finite"),
        ("level-drift", false, 2, "error"),
    ] {
        let mut measure = Command::new(DSPR);
        measure.args(["measure", &fixture(name), "motion", "--measure-ms", "100"]);
        if compact {
            measure.arg("--compact");
        }
        let report = measure::json_report(&mut measure, exit);
        std::fs::write(&path, serde_json::to_vec(&report).unwrap()).unwrap();
        let text = run(
            Command::new(DSPR)
                .arg("diff")
                .arg(&path)
                .arg(&path)
                .arg("--json"),
            2,
        );
        let doc: Value = serde_json::from_str(&text).unwrap();
        assert!(
            doc["error"]["message"].as_str().unwrap().contains(reason),
            "{text}"
        );
        assert!(doc.get("motion_spectrum").is_none());
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn diff_replays_a_quantized_motion_edit() {
    let doc = measure::json_report(
        Command::new(DSPR).args([
            "measure",
            MULTI,
            "motion",
            "--class-id",
            DELAY37_ID,
            "--measure-ms",
            "100",
            "--set-normalized",
            "Selector=0.29",
        ]),
        0,
    );
    assert_eq!(
        doc["control_edits"],
        json!([{"id":11, "units":null, "discrete":true, "intervals":5}])
    );
    assert_eq!(doc["parameters"][11]["effective_normalized"], 0.2);
    assert_eq!(doc["parameters"][11]["setting"]["quantized"], true);
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), serde_json::to_vec(&doc).unwrap()).unwrap();
    run(
        Command::new(DSPR)
            .arg("diff")
            .arg(file.path())
            .arg(file.path()),
        0,
    );
}

#[test]
#[ignore = "requires native fixtures"]
fn motion_saves_the_actual_stimulus_and_verified_edits_for_diff() {
    let doc = measure::json_report(
        Command::new(DSPR).args([
            "measure",
            &fixture("gain"),
            "motion",
            "--input",
            "left",
            "--settle-ms",
            "1",
            "--measure-ms",
            "6",
            "--window-frames",
            "256",
            "--level-dbfs-peak",
            "0",
            "--set",
            "Gain=25 units",
        ]),
        0,
    );
    // 48 settling frames, one +1.0 on the left at frame 80, then silence.
    assert_eq!(doc["frames"], 336);
    assert_eq!(
        doc["sample_sha256"],
        "4a238b8a16f82180aed6f74ffb037ab8a0ef24debfb24f59ccf6dd3cdfe6fb3e"
    );
    assert_eq!(doc["editable_ids"], json!([0]));
    assert_eq!(
        doc["control_edits"],
        json!([{"id":0, "units":"units", "discrete":false, "intervals":0}])
    );
    assert_eq!(doc["parameters"][0]["effective_normalized"], 0.5);
    for field in ["sample_sha256", "frames", "editable_ids", "control_edits"] {
        let mut bad = doc.clone();
        bad.as_object_mut().unwrap().remove(field);
        assert!(!measure::MEASURE.is_valid(&bad), "accepted missing {field}");
    }
}
