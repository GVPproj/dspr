use super::*;

const RAMP: &str = "target/fixtures/ramp/plughost-test-delay.vst3";

#[test]
#[ignore = "requires native fixtures"]
fn the_repeating_ramp_is_measured_in_input_time() {
    let doc = measure::json_report(
        Command::new(DSPR).args([
            "measure",
            RAMP,
            "trajectory",
            "--block-frames",
            "127",
            "--settle-ms",
            "3750",
            "--measure-ms",
            "500",
        ]),
        0,
    );
    let t = &doc["trajectory"];
    assert_eq!(t["removed_frames"], 37);
    let reset = &t["resets"][0];
    assert!(reset["frame"].as_u64().unwrap().abs_diff(192000) <= 256);
    assert!((reset["jump_frames"].as_f64().unwrap() + 960.).abs() <= 2.);
}

#[test]
#[ignore = "requires native fixtures"]
fn a_jump_requires_a_supported_reset_and_measured_sign() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trajectory.yaml");
    let suite = include_str!("../../examples/trajectory.yaml");
    let report = contract::validator(include_str!("../../docs/src/test-v1.schema.json"));
    for (plugin, expected, exit) in [(RAMP, "-960", 0), (RAMP, "960", 1), (VST37, "-960", 2)] {
        std::fs::write(&path, suite.replace("-960", expected)).unwrap();
        let doc: Value = serde_json::from_str(&run(
            Command::new(DSPR)
                .arg("test")
                .arg(&path)
                .args(["--plugin", plugin, "--json"]),
            exit,
        ))
        .unwrap();
        report.validate(&doc).unwrap();
        let check = &doc["results"][0]["assertions"][0];
        assert_eq!(check["actual"].is_null(), exit == 2);
        if exit == 0 {
            for (key, value) in [
                ("ramps", json!([])),
                ("resets", json!([])),
                ("supported", json!(0)),
                ("fit_fraction", json!(0.94)),
            ] {
                let mut forged = doc.clone();
                forged["results"][0]["observation"]["trajectory"][key] = value;
                assert!(!report.is_valid(&forged), "{key}");
            }
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn compact_reports_keep_summaries_and_plot_the_original_evidence() {
    let plugin = "target/fixtures/shift/plughost-test-delay.vst3";
    let default = measure::json_report(
        Command::new(DSPR).args(["measure", plugin, "modulation"]),
        0,
    );
    let out = &default["modulation"]["outputs"][0];
    assert!(out.get("pitch").is_none());
    let detailed = measure::json_report(
        Command::new(DSPR).args(["measure", plugin, "modulation", "--pitch"]),
        0,
    );
    assert_eq!(
        out["points"],
        detailed["modulation"]["outputs"][0]["points"]
    );
    assert!(
        (detailed["modulation"]["outputs"][0]["pitch"]["median_hz"]
            .as_f64()
            .unwrap()
            - 5.)
            .abs()
            < 0.01
    );
    for (plugin, kind, raw) in [
        ("shift", "modulation", "points"),
        ("chorus", "motion", "rows"),
        ("ramp", "trajectory", "rows"),
    ] {
        let path = format!("target/fixtures/{plugin}/plughost-test-delay.vst3");
        let dir = tempfile::tempdir().unwrap();
        let (doc, settings) = artifacts::capture(
            Command::new(DSPR).args(["measure", &path, kind, "--compact"]),
            dir.path(),
            0,
            measure::MEASURE_SCHEMA,
        );
        let trace = if kind == "trajectory" {
            &doc[kind]
        } else {
            &doc[kind]["outputs"][0]
        };
        assert_eq!(trace["compact"], true);
        assert_eq!(trace[raw], json!([]));
        match kind {
            "modulation" => {
                assert!((trace["pitch"]["stable"]["hz"].as_f64().unwrap() - 5.).abs() < 0.01)
            }
            "trajectory" => {
                assert_eq!(trace["ramps"].as_array().unwrap().len(), 1);
                assert_eq!(
                    settings["points"][0]["trajectory_plan"],
                    doc["trajectory_plan"]
                );
            }
            _ => assert!(trace["coverage"]["total"].as_u64().unwrap() > 1),
        }
        let svg = std::fs::read_to_string(dir.path().join(format!("case-1-{kind}.svg"))).unwrap();
        roxmltree::Document::parse(&svg).unwrap();
        assert!(!svg.contains("NaN"));
    }
}
