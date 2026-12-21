use super::*;

#[test]
#[ignore = "requires native fixtures"]
fn plot_preserves_the_measurement_order_and_gaps() {
    for (gain, exit, markers) in [("Gain=1", 0, 12), ("Gain=0", 2, 0)] {
        let dir = tempfile::tempdir().unwrap();
        let (doc, saved) = artifacts::capture(
            measure_steps(VST37).args(["--set-normalized", gain]),
            dir.path(),
            exit,
            measure::MEASURE_SCHEMA,
        );
        assert_eq!(saved["points"].as_array().unwrap().len(), 1);
        assert_eq!(saved["points"][0]["steps_plan"], doc["steps_plan"]);
        if exit == 2 {
            assert_eq!(doc["error"]["kind"], "unavailable_fundamental");
        }
        assert_eq!(doc["artifacts"]["plots"][0]["svg"], "case-1-steps.svg");
        let svg = std::fs::read_to_string(dir.path().join("case-1-steps.svg")).unwrap();
        let plot = roxmltree::Document::parse(&svg).unwrap();
        let tags: Vec<_> = plot
            .descendants()
            .filter(|n| n.has_attribute("data-gain-db"))
            .collect();
        assert_eq!(tags.len(), markers);
        for marker in tags {
            let step: usize = marker.attribute("data-step").unwrap().parse().unwrap();
            let row = &doc["steps"]["rows"][step - 1];
            assert_eq!(
                marker.attribute("data-start").unwrap(),
                row["measurement"]["start"].to_string()
            );
            assert_eq!(
                marker
                    .attribute("data-gain-db")
                    .unwrap()
                    .parse::<f64>()
                    .unwrap(),
                0.
            );
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn yaml_selects_visits_without_rounding_or_scoring_missing_evidence() {
    let source = include_str!("../../examples/steps.yaml");
    for (yaml, exit, status) in [
        (source.to_string(), 0, "pass"),
        (source.replace("tolerance: 0.01", "tolerance: 0"), 1, "fail"),
        (
            source.replace("normalized: 0.5", "normalized: 0"),
            2,
            "unavailable",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let case = dir.path().join("steps.yaml");
        std::fs::write(&case, yaml).unwrap();
        let (doc, saved) = artifacts::capture(
            Command::new(DSPR)
                .arg("test")
                .arg(case)
                .args(["--plugin", VST37]),
            &dir.path().join("out"),
            exit,
            artifacts::TEST,
        );
        assert_eq!(saved["points"].as_array().unwrap().len(), 1);
        assert_eq!(doc["artifacts"]["plots"].as_array().unwrap().len(), 1);
        let result = &doc["results"][0];
        assert_eq!(result["status"], status);
        let checks = result["assertions"].as_array().unwrap();
        assert_eq!(checks.len(), 5);
        for check in checks {
            assert_eq!(check["status"], status);
            let step = check["step"].as_u64().unwrap() as usize;
            assert!(matches!(step, 1 | 3));
            let row = &result["observation"]["steps"]["rows"][step - 1];
            let output = &row["outputs"][usize::from(check["channel"] == "right")];
            assert_eq!(check["actual"], output[check["metric"].as_str().unwrap()]);
            assert_eq!(check["actual"].is_null(), exit == 2);
        }
        if exit == 2 {
            let mut forged = doc.clone();
            for check in forged["results"][0]["assertions"].as_array_mut().unwrap() {
                check["actual"] = json!(-6.0206);
                check["signed_error"] = json!(0);
                check["status"] = json!("pass");
            }
            forged["results"][0]["status"] = json!("pass");
            forged["exit_code"] = json!(0);
            assert!(!contract::validator(artifacts::TEST).is_valid(&forged));
        }
        let mut bad = doc.clone();
        bad["results"][0]["observation"]["analyze"] = json!(["peak"]);
        assert!(!contract::validator(artifacts::TEST).is_valid(&bad));
    }
}

fn measure_steps(plugin: &str) -> Command {
    let mut cmd = Command::new(DSPR);
    cmd.args([
        "measure",
        plugin,
        "steps",
        "--frequencies-hz",
        "500,1000,500",
        "--settle-ms",
        "0",
        "--measure-ms",
        "300",
        "--discard-frames",
        "480",
        "--block-frames",
        "127",
    ]);
    cmd
}

#[test]
#[ignore = "requires native fixtures"]
fn sequence_reads_each_visit_and_removes_declared_latency_once() {
    let mut cmd = measure_steps(VST37);
    cmd.args(["--set", "Gain=25 units"]);
    let text = run(&mut cmd, 0);
    assert!(text.contains("RMS gain -6.021 dB"));
    assert!(text.contains("fundamental gain -6.021 dB"));
    let doc: Value = serde_json::from_str(&run(cmd.arg("--json"), 0)).unwrap();
    assert!(doc.get("artifacts").is_none());
    assert_eq!(doc["steps"]["removed_frames"], 37);
    assert_eq!(doc["steps"]["rows"].as_array().unwrap().len(), 3);
    for (i, hz) in [500., 1000., 500.].into_iter().enumerate() {
        let row = &doc["steps"]["rows"][i];
        assert_eq!(row["frequency_hz"], hz);
        assert_eq!(
            row["measurement"],
            json!({"start": i * 4800 + 480, "end": (i + 1) * 4800})
        );
        for channel in row["outputs"].as_array().unwrap() {
            for key in ["rms_gain_db", "fundamental_gain_db"] {
                assert!((channel[key].as_f64().unwrap() + 6.020599913).abs() < 1e-8);
            }
        }
    }
}
