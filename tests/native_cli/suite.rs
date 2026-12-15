use super::*;

const GAIN: &str = include_str!("../../examples/gain.yaml");

static REPORT: LazyLock<Validator> = LazyLock::new(|| {
    contract::validator(include_str!("../../docs/site/public/test-v1.schema.json"))
});

fn suite(cmd: &mut Command, exit: i32) -> Value {
    let doc: Value = serde_json::from_str(&run(cmd.arg("--json"), exit)).unwrap();
    REPORT.validate(&doc).unwrap();
    assert_eq!(doc["exit_code"], exit);
    doc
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
    std::fs::write(&path, GAIN.replace("rms:", "typo:")).unwrap();
    let mut cmd = Command::new(DSPR);
    cmd.env("DSPR_LOAD_SENTINEL", &sentinel)
        .arg("test")
        .arg(path)
        .args(["--plugin", VST, "--json"]);
    let doc: Value = serde_json::from_str(&run(&mut cmd, 2)).unwrap();
    REPORT.validate(&doc).unwrap();
    assert_eq!(doc["error"]["kind"], "invalid_suite");
    assert!(!sentinel.exists());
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
