use super::*;

const RAMP: &str = "target/fixtures/ramp/plughost-test-delay.vst3";
const LEAD: &str = "target/fixtures/lead17/plughost-test-delay.vst3";

pub(super) const SIGNED_GATE: [&str; 4] = ["--min-lag-frames", "-64", "--max-lag-frames", "96"];

fn signed_measure(plugin: &str, channel: &str) -> Command {
    let mut cmd = Command::new(DSPR);
    cmd.args([
        "measure",
        plugin,
        "trajectory",
        "--input",
        channel,
        "--output",
        channel,
        "--settle-ms",
        "50",
        "--measure-ms",
        "100",
    ])
    .args(SIGNED_GATE);
    cmd
}

#[test]
#[ignore = "requires native fixtures"]
fn signed_trajectory_removes_declared_latency_on_each_isolated_channel() {
    let trail = "target/fixtures/trail52/plughost-test-delay.vst3";
    for (plugin, latency, lag) in [(LEAD, 92, -17.), (trail, 37, 52.)] {
        for channel in ["left", "right"] {
            let doc = measure::json_report(&mut signed_measure(plugin, channel), 0);
            assert_eq!(doc["settings"]["sample_rate_hz"], 48000);
            assert_eq!(doc["latency_frames"], latency);
            for c in doc["channels"].as_array().unwrap() {
                let silent = c["channel"] != channel;
                assert_eq!(c["input"]["silent"], silent);
                assert_eq!(c["output"]["silent"], silent);
            }
            let t = &doc["trajectory"];
            assert_eq!(t["input"], channel);
            assert_eq!(t["output"], channel);
            assert_eq!(t["removed_frames"], latency);
            assert_eq!(t["supported"], 15);
            assert_eq!(t["rows"][0]["frame"], 2912);
            for row in t["rows"].as_array().unwrap() {
                assert_eq!(row["status"], "supported");
                assert!(
                    (row["lag_frames"].as_f64().unwrap() - lag).abs() < 0.01,
                    "{row}"
                );
            }
        }
    }
    let text = run(&mut signed_measure(LEAD, "left"), 0);
    assert!(text.contains("-17.00 → -17.00 frames"), "{text}");
}

#[test]
#[ignore = "requires native fixtures"]
fn signed_lags_require_an_explicit_gate_and_version_and_zero_stays_prompt_only() {
    let mut default = measure::json_report(
        Command::new(DSPR).args(["measure", LEAD, "trajectory", "--measure-ms", "100"]),
        0,
    );
    assert_eq!(default["trajectory_plan"]["min_lag_frames"], 1);
    assert_eq!(default["trajectory_plan"]["max_lag_frames"], 2048);
    assert!(default["trajectory"].get("lag_version").is_none());
    assert_eq!(default["trajectory"]["supported"], 0);
    let status = &mut default["trajectory"]["rows"][0]["status"];
    assert_ne!(*status, "supported");
    *status = "insufficient_lookahead".into();
    assert!(!measure::MEASURE.is_valid(&default));

    let doc = measure::json_report(&mut signed_measure(LEAD, "left"), 0);
    assert_eq!(doc["trajectory"]["lag_version"], 2);
    for (pointer, value) in [
        ("/trajectory/lag_version", 1),
        ("/trajectory_plan/min_lag_frames", 1),
        ("/trajectory_plan/min_lag_frames", -32769),
        ("/trajectory/rows/0/lag_frames", 0),
        ("/trajectory/rows/0/candidates/0/lag_frames", 0),
    ] {
        let mut bad = doc.clone();
        *bad.pointer_mut(pointer).unwrap() = value.into();
        assert!(!measure::MEASURE.is_valid(&bad), "{pointer}");
    }
}

fn single_signed_window() -> Command {
    let mut cmd = Command::new(DSPR);
    cmd.args([
        "measure",
        LEAD,
        "trajectory",
        "--settle-ms",
        "50",
        "--measure-ms",
        "25",
    ])
    .args(SIGNED_GATE);
    cmd
}

#[test]
#[ignore = "requires native fixtures"]
fn a_single_signed_window_prints_the_measured_center_even_without_a_fit() {
    let text = run(&mut single_signed_window(), 0);
    assert!(text.contains("frame 2912: -17.00 frames"), "{text}");
}

fn assert_compact_lead(t: &Value, frames: &[u64]) {
    assert_eq!(t["compact"], true);
    assert_eq!(t["rows"], json!([]));
    let readings = t["readings"].as_array().unwrap();
    assert_eq!(readings.len(), frames.len());
    for (reading, &frame) in readings.iter().zip(frames) {
        assert_eq!(reading["frame"], frame);
        assert!(
            (reading["lag_frames"].as_f64().unwrap() + 17.).abs() < 0.01,
            "{reading}"
        );
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn a_single_signed_window_keeps_one_compact_reading_without_a_fit() {
    let doc = measure::json_report(single_signed_window().arg("--compact"), 0);
    let t = &doc["trajectory"];
    assert_eq!(t["supported"], 1);
    assert_compact_lead(t, &[2912]);
}

#[test]
#[ignore = "requires native fixtures"]
fn signed_trajectory_keeps_the_lead_in_compact_fits_and_plot_points() {
    let dir = tempfile::tempdir().unwrap();
    let (doc, settings) = artifacts::capture(
        signed_measure(LEAD, "left").arg("--compact"),
        dir.path(),
        0,
        measure::MEASURE_SCHEMA,
    );
    let plan = &doc["trajectory_plan"];
    assert_eq!(plan["min_lag_frames"], -64);
    assert_eq!(plan["max_lag_frames"], 96);
    assert_eq!(settings["points"][0]["trajectory_plan"], *plan);
    let t = &doc["trajectory"];
    assert_compact_lead(t, &[2912, 6496]);
    let ramp = &t["ramps"][0];
    assert_eq!(ramp["observations"], 15);
    for key in ["first_lag_frames", "last_lag_frames"] {
        assert!((ramp[key].as_f64().unwrap() + 17.).abs() < 0.01, "{ramp}");
    }
    let svg = std::fs::read_to_string(dir.path().join("case-1-trajectory.svg")).unwrap();
    let plot = roxmltree::Document::parse(&svg).unwrap();
    assert!(
        plot.descendants()
            .filter(|n| n.has_tag_name("text"))
            .filter_map(|n| n.text()?.parse::<f64>().ok())
            .any(|tick| tick < 0.),
        "missing negative lag tick"
    );
    for frame in [2912, 6496] {
        artifacts::assert_title(&plot, &format!("Frame {frame}: -17.00 frames"));
    }
}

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
fn signed_suite_checks_a_covered_ratio_and_rejects_an_unbounded_gate() {
    let path = "examples/trajectory-lead.yaml";
    let mut suite: Value = yaml_serde::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let schema = contract::validator(include_str!("../../docs/src/suite-v1.schema.json"));
    schema.validate(&suite).unwrap();
    let doc: Value =
        serde_json::from_str(&run(Command::new(DSPR).args(["test", path, "--json"]), 0)).unwrap();
    contract::validator(include_str!("../../docs/src/test-v1.schema.json"))
        .validate(&doc)
        .unwrap();
    let capture = &doc["results"][0]["observation"]["trajectory"];
    assert_eq!(capture["lag_version"], 2);
    assert_eq!(capture["supported"], 71);
    assert!((capture["ramps"][0]["first_lag_frames"].as_f64().unwrap() + 17.).abs() < 0.01);
    suite["tests"][0]["trajectory"]["min_lag_frames"] = (-32769).into();
    assert!(!schema.is_valid(&suite));
    let dir = tempfile::tempdir().unwrap();
    let bad = dir.path().join("bad.yaml");
    std::fs::write(&bad, suite.to_string()).unwrap();
    let failure = run(
        Command::new(DSPR)
            .arg("test")
            .arg(bad)
            .args(["--plugin", LEAD, "--json"]),
        2,
    );
    assert!(failure.contains("invalid_trajectory"), "{failure}");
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
