use super::*;

const GAIN: &str = include_str!("../../examples/gain.yaml");

static REPORT: LazyLock<Validator> =
    LazyLock::new(|| contract::validator(include_str!("../../docs/src/test-v1.schema.json")));

fn suite(cmd: &mut Command, exit: i32) -> Value {
    let doc: Value = serde_json::from_str(&run(cmd.arg("--json"), exit)).unwrap();
    REPORT.validate(&doc).unwrap();
    assert_eq!(doc["exit_code"], exit);
    doc
}

#[test]
fn suite_plots_exclude_measure_only_sweeps() {
    let mut report: Value =
        serde_json::from_str(include_str!("../../docs/src/recipes/timing/report.json")).unwrap();
    REPORT.validate(&report).unwrap();
    report["artifacts"]["plots"][0]["svg"] = json!("case-1-sweep.svg");
    assert!(!REPORT.is_valid(&report));
}

#[test]
#[ignore = "requires native fixtures"]
fn suite_rejects_valid_standalone_sweep_and_wav_observations() {
    let mut report = suite(Command::new(DSPR).args(["test", "examples/gain.yaml"]), 0);
    let sweep = measure::json_report(
        Command::new(DSPR).args(["measure", VST, "sweep", "--measure-ms", "80"]),
        0,
    );
    assert_eq!(sweep["probe"]["type"], "sweep");
    report["results"][0]["observation"] = sweep;
    assert!(!REPORT.is_valid(&report));

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pulses.wav");
    wav_fixture::pcm(&path, 2, &wav_fixture::PULSES);
    let wav = measure::json_report(
        Command::new(DSPR).args(["measure", VST, "wav"]).arg(path),
        0,
    );
    assert_eq!(wav["probe"]["type"], "wav");
    report["results"][0]["observation"] = wav;
    assert!(!REPORT.is_valid(&report));
}

#[test]
#[ignore = "requires native fixtures"]
fn impulse_repeat_checks_detect_a_frame_or_polarity_change_but_never_score_missing_fits() {
    for (name, exit, failure) in [
        ("echo", 0, ""),
        ("echo-shifted", 1, "repeat_spacing_frames"),
        ("echo-inverted", 1, "repeat_gain"),
        ("multitap", 2, ""),
        ("lowpass", 2, ""),
    ] {
        let plugin = format!("target/fixtures/{name}/plughost-test-delay.vst3");
        let mut cmd = Command::new(DSPR);
        cmd.args(["test", "examples/echo.yaml", "--plugin", &plugin]);
        let human = run(&mut cmd, exit);
        assert_eq!(human.contains("consistent with feedback"), exit != 2);
        let doc = suite(&mut cmd, exit);
        let checks = doc["results"][0]["assertions"].as_array().unwrap();
        assert_eq!(checks.len(), 6);
        for check in checks {
            if exit == 2 {
                assert_eq!(check["status"], "unavailable");
                assert!(check["actual"].is_null());
            } else if check["metric"] == failure {
                assert_eq!(check["status"], "fail");
                let error = if name == "echo-shifted" { 1.0 } else { -1.2 };
                assert!((check["signed_error"].as_f64().unwrap() - error).abs() < 1e-7);
            } else {
                assert_eq!(check["status"], "pass");
            }
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn impulse_short_capture_never_passes_a_tail_limit_between_echoes() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("case.yaml");
    for (ms, exit, status, duration) in [(600, 2, "unavailable", 24001), (1600, 1, "fail", 72001)] {
        let yaml = include_str!("../../examples/impulse.yaml")
            .replace("measure_ms: 12", &format!("measure_ms: {ms}"))
            .replace("max: 1", "max: 25000");
        std::fs::write(&path, yaml).unwrap();
        let mut cmd = Command::new(DSPR);
        cmd.arg("test")
            .arg(&path)
            .args(["--plugin", "target/fixtures/echo/plughost-test-delay.vst3"]);
        let report = suite(&mut cmd, exit);
        let case = &report["results"][0];
        for i in 0..2 {
            let output = &case["observation"]["impulse"]["outputs"][i];
            assert_eq!(output["tail"]["duration_frames"], duration);
            assert_eq!(output["echoes"]["capture_limited"], true);
            assert_eq!(case["assertions"][i + 2]["status"], status);
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn impulse_suite_distinguishes_completed_failed_and_unavailable_tails() {
    let root = tempfile::tempdir().unwrap();
    for (name, budget, exit, length, summary) in [
        ("delay37", "12", 0, 1, "tail complete: 1 frame"),
        ("hidden37", "12", 1, 1, "tail complete: 1 frame"),
        ("lowpass", "12", 1, 17, "tail complete: 17 frames"),
        ("lowpass", "11.25", 2, 17, "tail truncated: ≥17 frames"),
    ] {
        let dir = root.path().join(format!("{name}-{budget}"));
        let path = root.path().join("case.yaml");
        let yaml = include_str!("../../examples/impulse.yaml")
            .replace("measure_ms: 12", &format!("measure_ms: {budget}"));
        std::fs::write(&path, yaml).unwrap();
        let plugin = format!("target/fixtures/{name}/plughost-test-delay.vst3");
        let mut cmd = Command::new(DSPR);
        cmd.arg("test").arg(&path).args(["--plugin", &plugin]);
        let human = run(&mut cmd, exit);
        assert_eq!(human.matches(summary).count(), 2);
        let (report, settings) = artifacts::capture(&mut cmd, &dir, exit, artifacts::TEST);
        let case = &report["results"][0];
        let obs = &case["observation"];
        assert_eq!(settings["points"][0]["probe"], obs["probe"]);
        let svg = std::fs::read_to_string(dir.join("case-1-impulse.svg")).unwrap();
        assert_eq!(svg.matches(summary).count(), 2);
        assert_eq!(
            report["artifacts"]["audio"].as_array().unwrap().len(),
            usize::from(exit == 1)
        );
        for i in 0..2 {
            let tail = &obs["impulse"]["outputs"][i]["tail"];
            let delay = &case["assertions"][i];
            let hidden = name == "hidden37";
            assert_eq!(delay["actual"], if hidden { 37.0 } else { 0.0 });
            assert_eq!(delay["status"], if hidden { "fail" } else { "pass" });
            let check = &case["assertions"][i + 2];
            assert_eq!(check["metric"], "tail_duration_frames");
            if exit == 2 {
                assert_eq!(tail["lower_bound_frames"], length);
                assert_eq!(tail["quiet_frames"], 12);
                assert_eq!(check["status"], "unavailable");
                assert!(check["actual"].is_null());
            } else {
                assert_eq!(tail["duration_frames"], length);
                assert_eq!(check["actual"], f64::from(length));
                assert_eq!(check["status"], if length > 1 { "fail" } else { "pass" });
            }
        }
        if name == "lowpass" {
            assert_eq!(svg.matches("post-peak +0.09375 at frame 512").count(), 2);
            assert!(human.contains("last active 527 (-39.980 dB vs peak)"));
            assert!(svg.contains("last active 527 (-39.980 dB vs peak)"));
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn pink_noise_suite_detects_only_the_flat_replacements_high_frequency_gain() {
    use sha2::{Digest, Sha256};

    let root = tempfile::tempdir().unwrap();
    let mut hashes = Vec::new();
    for exit in [0, 1] {
        let dir = root.path().join(exit.to_string());
        let mut cmd = Command::new(DSPR);
        cmd.args(["test", "examples/noise.yaml"]);
        if exit == 1 {
            cmd.args(["--plugin", VST]);
        }
        let (report, settings) = artifacts::capture(&mut cmd, &dir, exit, artifacts::TEST);
        assert_eq!(report["exit_code"], exit);
        let result = &report["results"][0];
        let observed = &result["observation"];
        assert_eq!(settings["points"].as_array().unwrap().len(), 1);
        assert_eq!(
            settings["points"][0]["analyze"],
            json!(["rms", "peak", "dc", "response"])
        );
        assert_eq!(observed["fft"]["segments"], 199);
        assert_eq!(observed["parameters"][0]["effective_normalized"], 1.0);
        let hash = observed["stimulus"]["sample_sha256"].as_str().unwrap();
        hashes.push(hash.to_owned());
        let checks = result["assertions"].as_array().unwrap();
        assert_eq!(checks.len(), 12);
        let mut selected = vec![];
        for check in checks {
            if check["metric"] == "response_gain_db" && check["frequency_hz"] == 10000.0 {
                selected.push(check["channel"].as_str().unwrap());
                assert_eq!(check["bin"], 1000);
                assert_eq!(check["expected"]["max"], -12.6);
                assert_eq!(check["status"], if exit == 0 { "pass" } else { "fail" });
                let expected = if exit == 0 { -12.73888 } else { 0.0 };
                assert!((check["actual"].as_f64().unwrap() - expected).abs() < 0.01);
            } else {
                assert_eq!(check["status"], "pass");
            }
        }
        assert_eq!(selected, ["left", "right"]);
        if exit == 1 {
            let wav = dir.join(report["artifacts"]["audio"][0]["input"].as_str().unwrap());
            let mut digest = Sha256::new();
            for sample in hound::WavReader::open(wav).unwrap().into_samples::<f32>() {
                digest.update(sample.unwrap().to_le_bytes());
            }
            assert_eq!(hash, format!("{:x}", digest.finalize()));
        }
    }
    assert_eq!(hashes[0], hashes[1]);
}

#[test]
#[ignore = "requires native fixtures"]
fn gain_suite_and_deliberate_failure_match_the_published_results() {
    let dir = tempfile::tempdir().unwrap();
    let path = Path::new("examples/gain.yaml").canonicalize().unwrap();
    let mut cmd = Command::new(DSPR);
    cmd.current_dir(dir.path()).arg("test").arg(path);
    let human = run(&mut cmd, 0);
    for text in [
        "known-gain",
        "quiet-output",
        "left",
        "right",
        "gain_db",
        "[24000, 48000)",
    ] {
        assert!(human.contains(text), "{human}");
    }
    let passing = suite(&mut cmd, 0);
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    let path = dir.path().join("wrong.yaml");
    std::fs::write(&path, GAIN.replace("-6.0206", "-7.0206")).unwrap();
    let failing = suite(
        Command::new(DSPR)
            .arg("test")
            .arg(path)
            .args(["--plugin", VST]),
        1,
    );
    for (actual, file) in [(passing, "gain-pass.json"), (failing, "gain-fail.json")] {
        let expected: Value =
            serde_json::from_slice(&std::fs::read(Path::new("examples").join(file)).unwrap())
                .unwrap();
        assert_eq!(actual["exit_code"], expected["exit_code"]);
        assert_eq!(actual["results"].as_array().unwrap().len(), 2);
        for i in 0..2 {
            let result = &actual["results"][i];
            let reference = &expected["results"][i];
            for key in ["test_id", "status", "window_frames"] {
                assert_eq!(result[key], reference[key]);
            }
            let observation = &result["observation"];
            assert_eq!(
                observation["plugin"]["bundle"],
                json!(Path::new(VST).canonicalize().unwrap())
            );
            assert_eq!(observation["parameters"][0]["effective_normalized"], 0.5);
            // A cumulative counter reveals accidental reuse between tests.
            assert!(
                (observation["parameters"][5]["effective_normalized"]
                    .as_f64()
                    .unwrap()
                    * 1e6
                    - 48480.0)
                    .abs()
                    < 0.01
            );
            assert_eq!(
                result["assertions"].as_array().unwrap().len(),
                reference["assertions"].as_array().unwrap().len()
            );
            for (j, check) in result["assertions"].as_array().unwrap().iter().enumerate() {
                let saved = &reference["assertions"][j];
                for key in ["status", "channel", "metric", "expected"] {
                    assert_eq!(check[key], saved[key]);
                }
                for key in ["actual", "signed_error"] {
                    let delta = check[key].as_f64().unwrap() - saved[key].as_f64().unwrap();
                    assert!(delta.abs() <= if i == 0 { 0.01 } else { 1e-5 });
                }
            }
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn lowpass_landmarks_detect_a_flat_response_only_at_the_stopband_pin() {
    let mut cmd = Command::new(DSPR);
    cmd.args(["test", "examples/response.yaml"]);
    let doc = suite(&mut cmd, 0);
    let result = &doc["results"][0];
    assert_eq!(result["curve"], "response");
    for (i, (hz, gain)) in [(100.0, -0.00892), (1000.0, -0.81104), (10000.0, -12.73888)]
        .into_iter()
        .enumerate()
    {
        let point = &result["points"][i];
        assert_eq!(point["frequency_hz"], hz);
        assert_eq!(point["window_frames"], json!([24000, 48000]));
        for j in 0..2 {
            let actual = &point["fundamental"][j]["fundamental_gain_db"];
            assert!((actual.as_f64().unwrap() - gain).abs() < 0.001);
            if i == 1 {
                assert_eq!(point["assertions"], json!([]));
            } else {
                assert_eq!(&point["assertions"][j]["actual"], actual);
            }
        }
    }
    // Replace the one-pole with a unity delay. A change at 1 kHz isn't a pin.
    let changed = suite(
        Command::new(DSPR).args(["test", "examples/response.yaml", "--plugin", VST]),
        1,
    );
    let curve = &changed["results"][0];
    assert_eq!(curve["points"][0]["status"], "pass");
    assert_eq!(curve["points"][1]["assertions"], json!([]));
    let point = &curve["points"][2];
    assert_eq!(point["status"], "fail");
    assert_eq!(point["frequency_hz"], 10000.0);
    assert_eq!(curve["worst_error"]["frequency_hz"], point["frequency_hz"]);
    for j in 0..2 {
        let check = &point["assertions"][j];
        assert_eq!(check["expected"], json!({"max": -12.6}));
        assert_eq!(check["status"], "fail");
        assert_eq!(check["actual"], 0.0);
        assert_eq!(check["signed_error"], 12.6);
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn below_floor_response_cannot_pass_using_the_available_rms_reading() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("quiet.yaml");
    let source = include_str!("../../examples/response.yaml").replace("-24", "-110");
    std::fs::write(&path, source).unwrap();
    let doc = suite(
        Command::new(DSPR).arg("test").arg(path).args([
            "--plugin",
            "target/fixtures/lowpass/plughost-test-delay.vst3",
        ]),
        2,
    );
    let point = &doc["results"][0]["points"][2];
    assert_eq!(point["status"], "unavailable");
    assert_eq!(point["fundamental"][0]["unavailable"], "below_floor");
    assert!(
        point["observation"]["channels"][0]["gain_db"]
            .as_f64()
            .unwrap()
            < -12.6
    );
    assert_eq!(point["assertions"][0]["status"], "unavailable");
    assert!(point["assertions"][0]["actual"].is_null());
}

#[test]
#[ignore = "requires native fixtures"]
fn wrong_ratio_fails_both_above_threshold_pins_and_reports_the_worst_level() {
    let passing = suite(
        Command::new(DSPR).args(["test", "examples/transfer.yaml"]),
        0,
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wrong-ratio.yaml");
    let source = include_str!("../../examples/transfer.yaml").replace("4:1", "2:1");
    std::fs::write(&path, source).unwrap();
    let mut cmd = Command::new(DSPR);
    cmd.arg("test").arg(path).args([
        "--plugin",
        "target/fixtures/compressor/plughost-test-delay.vst3",
    ]);
    let human = run(&mut cmd, 1);
    for text in [
        "Fail  compressor-knee",
        "-12 dBFS peak",
        "expected -4.5 ± 0.2",
        "worst gain_db error",
        "-6 dBFS peak",
    ] {
        assert!(human.contains(text), "{human}");
    }
    let failed = suite(&mut cmd, 1);
    let curve = &failed["results"][0];
    assert_eq!(curve["curve"], "transfer");
    for (i, level) in [-24.0, -18.0, -12.0, -6.0].into_iter().enumerate() {
        let reference = &passing["results"][0]["points"][i];
        let point = &curve["points"][i];
        assert_eq!(point["level_dbfs_peak"], level);
        assert_eq!(point["window_frames"], json!([72000, 96000]));
        assert_eq!(point["observation"]["parameters"][0]["display"], "2:1");
        for j in 0..2 {
            let check = &point["assertions"][j];
            assert_eq!(check["expected"], reference["assertions"][j]["expected"]);
            assert_eq!(check["status"], if i < 2 { "pass" } else { "fail" });
            assert_eq!(
                check["actual"],
                point["observation"]["channels"][j]["gain_db"]
            );
            let error = check["signed_error"].as_f64().unwrap();
            assert!((error - [0.0, 0.0, 1.5, 3.0][i]).abs() < 0.001);
        }
    }
    let worst = &curve["worst_error"];
    assert_eq!(worst["level_dbfs_peak"], -6.0);
    assert_eq!(worst["channel"], "left");
    assert_eq!(
        worst["signed_error"],
        curve["points"][3]["assertions"][0]["signed_error"]
    );
}

#[test]
#[ignore = "requires native fixtures"]
fn override_precedes_path_validation_and_class_and_controls_are_verified() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("other-machine.yaml");
    let yaml = GAIN
        .replace(
            "../target/fixtures/plughost-test-delay.vst3",
            "/another-machine/not-a-plugin\nclass_id: '706C7567686F737444656C6179000102'",
        )
        .replace(
            "Gain: { text: \"25 units\" }",
            "'id:0': { normalized: 0.5 }",
        );
    std::fs::write(&path, &yaml).unwrap();
    let mut cmd = Command::new(DSPR);
    cmd.arg("test").arg(&path).args(["--plugin", MULTI]);
    let doc = suite(&mut cmd, 0);
    assert_eq!(doc["results"][0]["observation"]["latency_frames"], 37);
    std::fs::write(&path, yaml.replace("normalized: 0.5", "text: nonsense")).unwrap();
    let rejected = suite(
        Command::new(DSPR)
            .arg("test")
            .arg(path)
            .args(["--plugin", MULTI]),
        2,
    );
    for result in rejected["results"].as_array().unwrap() {
        assert_eq!(result["observation"]["error"]["kind"], "invalid_parameter");
        assert_eq!(result["status"], "environment_error");
        assert_eq!(result["assertions"][0]["status"], "not_run");
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn preflight_checks_later_cases_before_loading_and_host_errors_are_not_assertions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("suite.yaml");
    let sentinel = dir.path().join("loaded");
    let mut cmd = Command::new(DSPR);
    cmd.env("DSPR_LOAD_SENTINEL", &sentinel)
        .arg("test")
        .arg(&path)
        .args(["--plugin", VST, "--json"]);
    let (_, curve) = include_str!("../../examples/response.yaml")
        .split_once("tests:\n")
        .unwrap();
    let (_, noise) = include_str!("../../examples/noise.yaml")
        .split_once("tests:\n")
        .unwrap();
    for source in [
        format!(
            "{GAIN}{}",
            noise.replace("frequency_hz: 10000", "frequency_hz: 9999.99")
        ),
        format!("{GAIN}{}", noise.replace("rms, peak", "rms, rms")),
        GAIN.replace("rms:", "typo:"),
        format!(
            "{GAIN}{}",
            curve.replace("frequency_hz: 10000", "frequency_hz: 9999")
        ),
        format!("{GAIN}{}", curve.replace("100, 1000,", "100, 100,")),
        format!("{GAIN}{}", curve.replace("gain_db:", "typo:")),
        format!(
            "{GAIN}{}",
            curve.replace("max: -12.6", "min: -12, max: -13")
        ),
    ] {
        std::fs::write(&path, source).unwrap();
        let doc: Value = serde_json::from_str(&run(&mut cmd, 2)).unwrap();
        REPORT.validate(&doc).unwrap();
        assert_eq!(doc["error"]["kind"], "invalid_suite");
        assert!(!sentinel.exists());
    }
    for (plugin, code, status) in [
        (
            "target/fixtures/infinity/plughost-test-delay.vst3",
            1,
            "invalid_audio",
        ),
        (
            "target/fixtures/plughost-test-start-failure.vst3",
            3,
            "execution_error",
        ),
    ] {
        let doc = suite(
            Command::new(DSPR).args(["test", "examples/gain.yaml", "--plugin", plugin]),
            code,
        );
        for i in 0..2 {
            assert_eq!(doc["results"][i]["status"], status);
        }
    }
}
