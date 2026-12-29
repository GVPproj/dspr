use super::*;

fn motion() -> Command {
    let mut cmd = builds("gain", "level");
    cmd.args([
        "motion",
        "--metric",
        "spectrum",
        "--input",
        "left",
        "--output",
        "left",
        "--settle-ms",
        "0",
        "--measure-ms",
        "100",
    ]);
    cmd
}

#[test]
#[ignore = "requires native fixtures"]
fn aggregate_gain_limit_and_invalid_late_positions_do_not_load_either_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let sentinel = dir.path().join("loaded");
    for (axis, kind) in [
        (
            "normalized:Gain=1,0.5,0.2,0.1,0.8,0.4,0.7",
            "spectrum_budget",
        ),
        ("normalized:Gain=1,0.5,2", "invalid_parameter"),
    ] {
        let doc = validated(
            builds("gain", "gain")
                .env("DSPR_LOAD_SENTINEL", &sentinel)
                .args([
                    "motion",
                    "--metric",
                    "spectrum",
                    "--measure-ms",
                    "10000",
                    "--output",
                    "left",
                    "--band-to-hz",
                    "100",
                    "--axis",
                    axis,
                ]),
            2,
        );
        assert_eq!(doc["error"]["kind"], kind);
        assert!(!sentinel.exists());
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn replacing_a_build_after_first_load_rejects_later_positions_without_losing_readbacks() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join("reference.vst3");
    let next = dir.path().join("next.vst3");
    let loaded = dir.path().join("loaded");
    let fixtures = Path::new("target/fixtures").canonicalize().unwrap();
    symlink(fixtures.join("gain/plughost-test-delay.vst3"), &link).unwrap();
    symlink(fixtures.join("lowpass/plughost-test-delay.vst3"), &next).unwrap();
    let mut cmd = builds(link.to_str().unwrap(), "gain");
    cmd.env("DSPR_LOAD_SENTINEL", &loaded).args([
        "motion",
        "--metric",
        "spectrum",
        "--measure-ms",
        "100",
        "--axis",
        "normalized:Gain=1,0.5,0.25",
        "--json",
    ]);
    // The first helper loads the canonical bundle. Redirect only future resolutions.
    let run = std::thread::spawn(move || cmd.timeout(Duration::from_secs(15)).output().unwrap());
    while !loaded.exists() && !run.is_finished() {
        std::thread::sleep(Duration::from_millis(1));
    }
    std::fs::rename(next, link).unwrap();
    let output = run.join().unwrap();
    let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
    COMPARE.validate(&doc).unwrap();
    let points = doc["points"].as_array().unwrap();
    assert_eq!(points.len(), 3);
    assert_eq!(points[0]["exit_code"], 0);
    for (point, gain) in points[1..].iter().zip([0.5, 0.25]) {
        let report = &point["report"];
        assert_ne!(
            report["reference"]["plugin"]["binary_sha256"],
            points[0]["report"]["reference"]["plugin"]["binary_sha256"]
        );
        assert_eq!(point["exit_code"], 2);
        assert_eq!(report["error"]["kind"], "plugin_changed");
        assert!(
            report["error"]["message"]
                .as_str()
                .unwrap()
                .contains("reference")
        );
        assert!(report.get("motion_spectrum").is_none());
        for side in ["reference", "candidate"] {
            assert_eq!(report[side]["parameters"][0]["effective_normalized"], gain);
        }
    }
    assert_eq!(output.status.code(), Some(2));
}

#[test]
#[ignore = "requires native fixtures"]
fn a_silent_holdout_is_inspectable_and_does_not_hide_the_next_position() {
    let command = || {
        let mut cmd = builds("gain", "level");
        cmd.args(HALF).args([
            "motion",
            "--metric",
            "spectrum",
            "--measure-ms",
            "100",
            "--axis",
            "Gain=100 units,0 units,25 units",
            "Level=100 units,0 units,25 units",
            "--held-out",
            "2",
        ]);
        cmd
    };
    let doc = validated(&mut command(), 2);
    assert_eq!(doc["axis_row"], 2);
    let points = doc["points"].as_array().unwrap();
    assert_eq!(points.len(), 3);
    assert_eq!(points[0]["exit_code"], 0);
    assert_eq!(points[1]["exit_code"], 2);
    assert_eq!(points[1]["role"], "held_out");
    let failed = &points[1]["report"];
    assert_eq!(failed["error"]["kind"], "low_coverage");
    assert_eq!(
        failed["control_map"][1]["reference"]["request"],
        "Gain=0 units"
    );
    for output in failed["motion_spectrum"]["outputs"].as_array().unwrap() {
        assert_eq!(output["matched"], 0);
        assert_eq!(output["planned"], 2050);
        assert_eq!(output["errors"], Value::Null);
    }
    assert_eq!(points[2]["exit_code"], 0);
    assert_eq!(
        points[2]["report"]["motion_spectrum"]["outputs"][0]["matched"],
        2050
    );
    let human = run(&mut command(), 2);
    for label in [
        "Point 2/3",
        "held out",
        "exit 2",
        "Point 3/3",
        "2/3 complete",
    ] {
        assert!(human.contains(label), "{human}");
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn five_mapped_positions_match_independent_comparisons_in_request_order() {
    let grid = validated(
        motion()
            .args([
                "--axis",
                "normalized:Gain=1,0.5,0.25,0.75,0.125",
                "normalized:Level=1,0.25,0.0625,0.5625,0.015625",
                "--held-out",
                "4,5",
            ])
            .args(HALF),
        0,
    );
    let points = grid["points"].as_array().unwrap();
    assert_eq!(points.len(), 5);
    for (i, gain) in [1., 0.5, 0.25, 0.75, 0.125].into_iter().enumerate() {
        // Gain displays 100 × position²; Level displays 100 × position.
        let level = gain * gain;
        let independent = validated(
            motion()
                .args([
                    "--map",
                    &format!("normalized:Gain={gain}"),
                    &format!("normalized:Level={level}"),
                ])
                .args(HALF),
            0,
        );
        let point = &points[i];
        assert_eq!(point["index"], i + 1);
        assert_eq!(
            point["role"],
            if i < 3 { "calibration" } else { "held_out" }
        );
        assert_eq!(point["exit_code"], 0);
        let pair = &point["report"];
        assert_eq!(pair, &independent);
        assert_eq!(
            pair["reference"]["parameters"][0]["effective_normalized"],
            gain
        );
        assert_eq!(
            pair["candidate"]["parameters"][1]["effective_normalized"],
            level
        );
        let score = &pair["motion_spectrum"]["outputs"][0];
        assert_eq!(score["matched"], 2050);
        close(&score["errors"]["rms_db"], 6.0206, 0.001);
    }
    let moved = validated(
        motion()
            .args(["--axis", "normalized:Gain=0.75", "normalized:Level=0.5625"])
            .args(HALF),
        0,
    );
    assert_eq!(moved["points"][0]["id"], points[3]["id"]);
}
