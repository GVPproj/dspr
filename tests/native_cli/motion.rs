use super::*;
use std::f64::consts::PI;

fn fixture(name: &str) -> String {
    format!("target/fixtures/{name}/plughost-test-delay.vst3")
}

fn motion(name: &str, ms: &str) -> Command {
    let mut cmd = Command::new(DSPR);
    cmd.args([
        "measure",
        &fixture(name),
        "motion",
        "--block-frames",
        "127",
        "--measure-ms",
        ms,
    ]);
    cmd
}

pub(super) const SIGNED: [&str; 6] = [
    "--min-lag-frames",
    "-32",
    "--max-lag-frames",
    "96",
    "--exclude-prompt-frames",
    "4",
];

#[test]
#[ignore = "requires native fixtures"]
fn signed_motion_distinguishes_early_returns_from_missing_support() {
    let doc = measure::json_report(motion("lead17", "100").args(SIGNED), 0);
    let row = &doc["motion"]["outputs"][0]["rows"][0];
    assert_eq!(row["frame"], 24256);
    assert_eq!(row["routing"]["prompt_gain"], 0.);
    assert_eq!(row["signed_return"]["lag_frames"], -17);
    assert_eq!(row["signed_return"]["packets"][0]["polarity"], 1);
    let text = run(motion("lead17", "100").args(SIGNED), 0);
    for term in ["-17 frames", "prompt", "-4", "+4"] {
        assert!(text.contains(term), "{text}");
    }
    let text = run(motion("zero", "100").args(SIGNED), 0);
    assert!(text.contains("insufficient_lookahead"), "{text}");
    let compact = measure::json_report(motion("zero", "100").args(SIGNED).arg("--compact"), 0);
    let out = &compact["motion"]["outputs"][0];
    assert_eq!(out["rows"], json!([]));
    assert_eq!(out["coverage"]["signed_returns"]["detected"], 0);
    assert_eq!(
        out["coverage"]["signed_returns"]["rejected"]["insufficient_lookahead"],
        2
    );
}

#[test]
#[ignore = "requires native fixtures"]
fn motion_retains_valid_output_and_rejects_moving_controls() {
    for (name, exit) in [("infinity", 1), ("level-drift", 2)] {
        let dir = tempfile::tempdir().unwrap();
        let (doc, _) = artifacts::capture(
            &mut motion(name, "100"),
            dir.path(),
            exit,
            measure::MEASURE_SCHEMA,
        );
        if exit == 1 {
            assert_eq!(doc["first_non_finite"]["channel"], "right");
            assert_eq!(doc["motion"]["outputs"][1]["rows"], json!([]));
            assert_eq!(
                doc["motion"]["outputs"][0]["rows"]
                    .as_array()
                    .unwrap()
                    .len(),
                2
            );
            assert_eq!(doc["artifacts"]["plots"][0]["svg"], "case-1-motion.svg");
        } else {
            assert_eq!(doc["error"]["kind"], "readback_mismatch");
            assert!(doc["artifacts"].get("plots").is_none());
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn isolated_motion_preserves_input_and_cluster_evidence() {
    for (side, input) in ["left", "right"].into_iter().enumerate() {
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = motion("chorus", "250");
        cmd.args(["--input", input]);
        let (doc, settings) = artifacts::capture(&mut cmd, dir.path(), 0, measure::MEASURE_SCHEMA);
        assert_eq!(settings["points"][0]["motion_options"]["input"], input);
        assert_eq!(doc["motion"]["input"], input);
        assert_eq!(doc["channels"][1 - side]["input"]["silent"], true);
        let o = &doc["motion"]["outputs"][side];
        assert_eq!(o["coverage"]["delayed_detected"], 5);
        let row = &o["rows"][0];
        assert_eq!(row["routing"]["delayed"], "detected");
        let wet = &row["paths"][1];
        let cluster = &wet["observation"]["cluster"];
        assert_eq!(
            cluster["peak_frame"],
            row["frame"].as_u64().unwrap() + wet["lag_frames"].as_u64().unwrap()
        );
        let mut forged = doc.clone();
        forged["motion"]["outputs"][side]["rows"][0]["paths"][1]["observation"]["cluster"]["energy"] =
            json!(-1);
        assert!(!measure::MEASURE.is_valid(&forged));
        let svg = std::fs::read_to_string(dir.path().join("case-1-motion.svg")).unwrap();
        let plot = roxmltree::Document::parse(&svg).unwrap();
        assert_eq!(plot.root_element().attribute("data-input"), Some(input));
        assert!(
            plot.descendants()
                .any(|n| n.attribute("class") == Some("cluster"))
        );
    }
}

fn close(actual: &Value, expected: f64, tolerance: f64) {
    assert!(
        (actual.as_f64().unwrap() - expected).abs() <= tolerance,
        "{actual} vs {expected} ±{tolerance}"
    );
}

#[test]
#[ignore = "requires native fixtures"]
fn flanger_spacing_follows_the_wet_delay_and_short_windows_leave_gaps() {
    for (n, resolved) in [("2048", true), ("256", false)] {
        let doc = measure::json_report(motion("flanger", "1300").args(["--window-frames", n]), 0);
        let capture = &doc["motion"];
        assert_eq!(capture["removed_frames"], 37);
        for output in capture["outputs"].as_array().unwrap() {
            assert_eq!(output["sweeps"], json!([]));
            for row in output["rows"].as_array().unwrap() {
                if resolved {
                    let t = row["frame"].as_f64().unwrap() / 48000.;
                    let delay_ms = 2. + 0.5 * (PI * t).sin();
                    close(&row["comb_spacing_hz"], 1000. / delay_ms, 3.);
                    close(&row["features"][0]["frequency_hz"], 500. / delay_ms, 2.);
                } else {
                    assert!(row["comb_spacing_hz"].is_null());
                    assert_eq!(row["features"], json!([]));
                }
            }
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn motion_suites_catch_a_shallower_chorus_and_faster_phaser() {
    for (example, plugin, exit) in [
        ("chorus", "chorus", 0),
        ("chorus", "chorus-shallow", 1),
        ("phaser", "phaser", 0),
        ("phaser", "phaser-fast", 1),
        ("phaser", "zero", 2),
        ("phaser", "flanger", 2),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = Command::new(DSPR);
        cmd.args([
            "test",
            &format!("examples/{example}.yaml"),
            "--plugin",
            &fixture(plugin),
        ]);
        let (doc, settings) = artifacts::capture(&mut cmd, dir.path(), exit, artifacts::TEST);
        let case = &doc["results"][0];
        let obs = &case["observation"];
        assert_eq!(settings["points"][0]["probe"], obs["probe"]);
        assert_eq!(settings["points"][0]["analyze"], json!(["motion"]));
        let svg = "case-1-motion.svg";
        assert_eq!(doc["artifacts"]["plots"][0]["svg"], svg);
        let file = std::fs::read_to_string(dir.path().join(svg)).unwrap();
        let xml = roxmltree::Document::parse(&file).unwrap();
        let checks = case["assertions"].as_array().unwrap();
        assert_eq!(checks.len(), if example == "chorus" { 6 } else { 4 });
        if exit == 2 {
            if plugin == "flanger" {
                for output in obs["motion"]["outputs"].as_array().unwrap() {
                    let notches = output["sweeps"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|s| s["kind"] == "notch" && s["complete"] == true)
                        .count();
                    assert!(notches > 1);
                }
            }
            assert!(
                checks
                    .iter()
                    .all(|a| a["status"] == "unavailable" && a["actual"].is_null())
            );
            continue;
        }
        for key in [
            "lag-heatmap",
            "gain-heatmap",
            if example == "chorus" { "path" } else { "notch" },
        ] {
            assert_eq!(
                xml.descendants()
                    .filter(|n| n.attribute("class") == Some(key))
                    .count(),
                2
            );
        }
        let capture = &obs["motion"];
        assert_eq!(capture["removed_frames"], 37);
        assert_eq!(capture["window_frames"], 2048);
        assert_eq!(capture["hop_frames"], capture["window_frames"]);
        for output in capture["outputs"].as_array().unwrap() {
            let rows = output["rows"].as_array().unwrap();
            assert_eq!(rows.len(), 187);
            let fits = if example == "chorus" {
                "delays"
            } else {
                "sweeps"
            };
            let [fit] = output[fits].as_array().unwrap().as_slice() else {
                panic!("expected one {example} fit: {}", output[fits]);
            };
            assert_eq!(fit["complete"], true);
            assert_eq!(fit["observations"], rows.len());
            for (i, row) in rows.iter().enumerate() {
                assert_eq!(row["status"], "ok");
                assert_eq!(row["gain_db"].as_array().unwrap().len(), 2048 / 2 + 1);
                let frame = row["frame"].as_u64().unwrap() as usize;
                let window = 24000 + i * 2048;
                assert!((window + 128..=window + 384).contains(&frame));
                if i == 0 {
                    assert_eq!(frame, 24256);
                }
                let t = frame as f64 / 48000.;
                if example == "chorus" {
                    let wet = &row["paths"][1];
                    assert_eq!(wet["track"], fit["track"]);
                    let arrival = t + wet["lag_frames"].as_f64().unwrap() / 48000.;
                    let depth = if exit == 0 { 3. } else { 1.5 };
                    close(
                        &wet["lag_frames"],
                        48. * (12. + depth * (PI * arrival).sin()),
                        0.51,
                    );
                } else {
                    // Two first-order allpasses each rotate by π/2 at the design frequency.
                    assert_eq!(row["features"][0]["track"], fit["track"]);
                    let rate = if exit == 0 { 0.5 } else { 1. };
                    close(
                        &row["features"][0]["frequency_hz"],
                        1500. + 500. * (2. * PI * rate * t).sin(),
                        13.,
                    );
                }
            }
        }
        let failures: Vec<_> = checks.iter().filter(|a| a["status"] == "fail").collect();
        assert_eq!(failures.len(), if exit == 1 { 2 } else { 0 });
        for check in failures {
            if example == "chorus" {
                assert_eq!(check["metric"], "delay_excursion_ms");
                close(&check["signed_error"], -1.5, 0.025);
            } else {
                assert_eq!(check["metric"], "sweep_rate_hz");
                close(&check["signed_error"], 0.5, 0.002);
            }
        }
    }
}
