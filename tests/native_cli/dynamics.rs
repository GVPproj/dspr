use super::*;

const DELAY: &str = "target/fixtures/delay37/plughost-test-delay.vst3";
const TIMING: &str = "target/fixtures/timing/plughost-test-delay.vst3";
const SLOW: &str = "target/fixtures/slow/plughost-test-delay.vst3";

#[test]
#[ignore = "requires native fixtures"]
fn signed_step_stays_in_input_time_and_exposes_an_undeclared_delay() {
    for (plugin, exit, expected) in [
        (DELAY, 0, 0.),
        ("target/fixtures/hidden37/plughost-test-delay.vst3", 1, 37.),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = Command::new(DSPR);
        cmd.args(["test", "examples/step.yaml", "--plugin", plugin]);
        let (doc, settings) = artifacts::capture(&mut cmd, dir.path(), exit, artifacts::TEST);
        let result = &doc["results"][0];
        let obs = &result["observation"];
        assert_eq!(settings["points"][0]["probe"], obs["probe"]);
        assert_eq!(obs["step"]["transition_frame"], 511);
        assert_eq!(obs["step"]["removed_frames"], obs["latency_frames"]);
        for check in result["assertions"].as_array().unwrap() {
            if check["metric"] == "settling_frames" {
                assert_eq!(check["actual"], expected);
                assert_eq!(check["signed_error"], expected);
            } else {
                assert_eq!(check["status"], "pass");
            }
        }
        let svg = std::fs::read_to_string(dir.path().join("case-1-step.svg")).unwrap();
        roxmltree::Document::parse(&svg).unwrap();
        assert!(svg.contains("511"));
    }
    for block in ["127", "512"] {
        for edge in ["511", "513"] {
            let doc = measure::json_report(
                Command::new(DSPR).args([
                    "measure",
                    DELAY,
                    "step",
                    "--offset-frames",
                    edge,
                    "--settle-ms",
                    "0",
                    "--block-frames",
                    block,
                ]),
                0,
            );
            for output in doc["step"]["outputs"].as_array().unwrap() {
                assert_eq!(output["settling_frames"], 0);
                assert_eq!(output["steady"], 0.5);
            }
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn only_attack_changes_while_static_gains_and_release_still_pass() {
    let mut identities = Vec::new();
    for (plugin, exit, attack) in [(TIMING, 0, 40.), (SLOW, 1, 80.)] {
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = Command::new(DSPR);
        cmd.args(["test", "examples/timing.yaml", "--plugin", plugin]);
        let text = run(&mut cmd, exit);
        assert!(text.contains("Attack (repetition 1)"));
        assert!(text.contains("resolution 1.000000 ms"));
        let (doc, settings) = artifacts::capture(&mut cmd, dir.path(), exit, artifacts::TEST);
        assert_eq!(doc["results"][0]["status"], "pass");
        let result = &doc["results"][1];
        let obs = &result["observation"];
        assert_eq!(obs["probe"], settings["points"][2]["probe"]);
        assert_eq!(obs["envelope"]["detector"]["resolution_ms"], 1.0);
        identities.push(obs["plugin"].clone());
        let checks = result["assertions"].as_array().unwrap();
        assert_eq!(checks.len(), 8);
        for check in checks {
            assert_eq!(check["repetition"], 1);
            if check["transition"] == "attack" && check["metric"] == "duration_ms" {
                assert_eq!(check["status"], if exit == 0 { "pass" } else { "fail" });
                assert_eq!(check["expected"], json!({"target":40.0, "tolerance":1.0}));
                let actual = check["actual"].as_f64().unwrap();
                assert!((actual - attack).abs() <= 1.);
                assert!((check["signed_error"].as_f64().unwrap() - (actual - 40.)).abs() < 1e-10);
            } else {
                assert_eq!(check["status"], "pass");
            }
        }
        let svg = std::fs::read_to_string(dir.path().join("case-2-envelope.svg")).unwrap();
        roxmltree::Document::parse(&svg).unwrap();
        assert_eq!(
            doc["artifacts"]["audio"].as_array().unwrap().len(),
            exit as usize
        );
    }
    assert_eq!(identities[0]["class_id"], identities[1]["class_id"]);
    assert_ne!(
        identities[0]["binary_sha256"],
        identities[1]["binary_sha256"]
    );
}

#[test]
#[ignore = "requires native fixtures"]
fn muted_bursts_keep_gaps_instead_of_claiming_zero_gain() {
    let doc = measure::json_report(
        Command::new(DSPR).args([
            "measure",
            DELAY,
            "envelope",
            "--burst",
            "--set-normalized",
            "Gain=0",
        ]),
        0,
    );
    for row in doc["envelope"]["outputs"].as_array().unwrap() {
        for t in row["transitions"].as_array().unwrap() {
            assert!(t["duration_ms"].is_null());
            assert!(t["unavailable"].is_string());
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn continuous_and_gapped_tones_survive_a_delayed_render() {
    for burst in [false, true] {
        let mut cmd = Command::new(DSPR);
        cmd.args([
            "measure",
            DELAY,
            "envelope",
            "--settle-ms",
            "17",
            "--measure-ms",
            "205",
            "--repetitions",
            "2",
            "--block-frames",
            "127",
            "--set-normalized",
            "Gain=0.5",
        ]);
        if burst {
            cmd.arg("--burst");
        }
        let doc = measure::json_report(&mut cmd, 0);
        let capture = &doc["envelope"];
        assert_eq!(capture["removed_frames"], 37);
        assert_eq!(capture["segments"].as_array().unwrap().len(), 5);
        for row in capture["outputs"].as_array().unwrap() {
            assert_eq!(row["transitions"].as_array().unwrap().len(), 4);
            let trace = row["trace"].as_array().unwrap();
            assert_eq!(trace.len(), 205);
            for (i, point) in trace.iter().enumerate() {
                if burst && (i / 41) % 2 == 0 {
                    assert!(point["gain_db"].is_null());
                } else {
                    assert!((point["gain_db"].as_f64().unwrap() + 6.0206).abs() <= 0.01);
                }
            }
        }
    }
}
