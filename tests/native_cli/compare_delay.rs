use super::*;

fn delay(a: &str, b: &str) -> Command {
    let mut cmd = builds(a, b);
    cmd.args([
        "delay",
        "--measure-ms",
        "800",
        "--offset-frames",
        "511",
        "--lag-tolerance-frames",
        "3",
    ]);
    cmd
}

#[test]
#[ignore = "requires native fixtures"]
fn stereo_delay_self_comparison_preserves_both_timelines_and_all_paths() {
    let mut cmd = delay("ping-pong", "ping-pong");
    cmd.args(["--gate", "left:right:23990:24010"]);
    let text = run(&mut cmd, 0);
    for snippet in [
        "left → right",
        "right → left",
        "Δ +0 frames",
        "gate [23990, 24010)",
    ] {
        assert!(text.contains(snippet), "{text}");
    }
    let report = series(&mut cmd, 0);
    assert_eq!(report["comparison"], "delay");
    assert_eq!(report["lag_tolerance_frames"], 3);
    assert!(report.get("artifacts").is_none());
    let points = &report["points"];
    assert_ne!(
        points[0]["reference"]["sample_sha256"],
        points[1]["reference"]["sample_sha256"]
    );
    for (i, input) in ["left", "right"].into_iter().enumerate() {
        let p = &points[i];
        assert_eq!(
            p["reference"]["sample_sha256"],
            p["candidate"]["sample_sha256"]
        );
        assert_eq!(p["delay"]["input"], input);
        assert_eq!(p["delay"]["complete"], true);
        assert_eq!(
            p["reference"]["delay"]["returns"].as_array().unwrap().len(),
            3
        );
        for (j, path) in p["delay"]["paths"].as_array().unwrap().iter().enumerate() {
            assert_eq!(path["matched"], if j == i { 2 } else { 1 });
            for row in path["events"].as_array().unwrap() {
                assert_eq!(row["status"], "matched");
                assert_eq!(row["delta"]["polarity_changed"], false);
                for key in ["lag_frames", "peak", "peak_gain_db", "low_db", "high_db"] {
                    assert_eq!(row["delta"][key].as_f64(), Some(0.));
                }
            }
        }
    }
    assert_eq!(points[0]["delay"]["gates"][0]["energy"]["delta"], 0.);
    assert_eq!(points[1]["delay"]["gates"], json!([]));
    for (pointer, value) in [
        ("/points/1/delay/input", json!("left")),
        ("/points/1/reference/probe/input", json!("left")),
        ("/points/0/delay/paths/0/events/0/delta", Value::Null),
        (
            "/points/0/delay/paths/0/events/0/reference/low_db",
            Value::Null,
        ),
        (
            "/points/0/delay/paths/0/events/0/candidate/high_db",
            Value::Null,
        ),
        (
            "/points/0/delay/paths/0/events/0/status",
            json!("unmatched"),
        ),
        ("/points/0/delay/complete", json!(false)),
        ("/points/0/delay/gates", json!([])),
        ("/points/0/delay/gates/0/energy/delta", Value::Null),
        (
            "/points/0/reference/delay/details/gates/0/unavailable",
            json!("weak"),
        ),
    ] {
        let mut bad = report.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        assert!(!COMPARE.is_valid(&bad), "{pointer}");
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn weak_candidate_band_keeps_both_sides_evidence_and_other_deltas() {
    let mut cmd = delay("output-eq-right", "ping-pong");
    // The high minimum and floor round to the same seven significant digits.
    cmd.args([
        "--threshold",
        "0.008096287",
        "--gate",
        "left:left:36000:36010",
    ]);
    let text = run(&mut cmd, 2);
    let doc = series(&mut cmd, 2);
    let point = &doc["points"][0];
    let (reference, candidate) = text.split_once("candidate:").unwrap();
    for (side, output, hz, min) in [
        ("reference", reference, 12000., 0.09),
        ("candidate", candidate, 18000., 0.03238515),
    ] {
        let s = &point[side]["delay"]["details"]["gates"][0]["support"];
        assert_eq!(s["floor_source"], "threshold");
        close(&s["floor"], 0.032385148, 1e-9);
        assert_eq!(s["high"]["frequency_hz"], hz);
        close(&s["high"]["magnitude"], min, 1e-8);
        crate::delay::assert_support_text(output, s);
    }
    let s = &point["candidate"]["delay"]["details"]["gates"][0]["support"];
    assert!(s["high"]["magnitude"].as_f64().unwrap() < s["floor"].as_f64().unwrap());
    assert!(candidate.contains("high min 3.238515e-2 at 18000 Hz (below floor)"));
    assert!(!reference.contains("below floor"));
    let gate = &point["delay"]["gates"][0];
    assert!(gate["energy"]["delta"].is_number() && gate["low_db"]["delta"].is_number());
    assert!(gate["high_db"]["reference"].is_number());
    assert_eq!(gate["high_db"]["candidate_unavailable"], "weak_band");
    assert!(gate["high_db"]["candidate"].is_null() && gate["high_db"]["delta"].is_null());
}

#[test]
#[ignore = "requires native fixtures"]
fn setup_failures_save_diagnostics_without_inventing_delay_plots() {
    let dir = tempfile::tempdir().unwrap();
    let (doc, _) = artifacts::capture(&mut delay("missing-a", "missing-b"), dir.path(), 2, SCHEMA);
    assert!(doc["artifacts"].get("plots").is_none());
    for point in doc["points"].as_array().unwrap() {
        assert!(point["error"].is_object());
        assert!(point.get("delay").is_none());
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn missing_taps_leave_gaps_after_compensating_each_build_once() {
    let dir = tempfile::tempdir().unwrap();
    let cmd = &mut builds("echo", "multitap");
    cmd.args([
        "delay",
        "--measure-ms",
        "600",
        "--amplitude=-0.5",
        "--lag-tolerance-frames",
        "960",
        "--gate",
        "left:left:11990:12010",
    ]);
    let (doc, settings) = artifacts::capture(cmd, dir.path(), 2, SCHEMA);
    assert_eq!(settings["points"].as_array().unwrap().len(), 4);
    let mut missing_plot = doc.clone();
    let plots = missing_plot["artifacts"]["plots"].as_array_mut().unwrap();
    assert_eq!(plots.len(), 4);
    plots.pop();
    assert!(!COMPARE.is_valid(&missing_plot));
    missing_plot["artifacts"]["plots"] = json!([]);
    assert!(!COMPARE.is_valid(&missing_plot));
    let svg = std::fs::read_to_string(dir.path().join("case-1-reference-delay-left.svg")).unwrap();
    assert_eq!(
        doc["points"][0]["delay"]["paths"][0]["events"][1]["reference"]["peak"],
        -0.25
    );
    assert!(svg.contains("signed peak -0.25000"));
    for i in 0..2 {
        let p = &doc["points"][i];
        assert_eq!(p["reference"]["delay"]["removed_frames"], 37);
        assert_eq!(p["candidate"]["delay"]["removed_frames"], 0);
        assert_eq!(p["error"]["kind"], "low_coverage");
        let events = &p["delay"]["paths"][i]["events"];
        assert_eq!(events[0]["status"], "unmatched");
        assert_eq!(events[1]["delta"]["lag_frames"], -960);
        close(&events[1]["delta"]["peak_gain_db"], -6.0206, 0.0001);
        assert_eq!(events[2]["status"], "unmatched");
        assert_eq!(events[3]["status"], "unmatched");
    }
    let energy = &doc["points"][0]["delay"]["gates"][0]["energy"];
    assert_eq!(energy["reference"], 0.0625);
    assert_eq!(energy["candidate_unavailable"], "no_return");
    assert!(energy["delta"].is_null());
}

#[test]
#[ignore = "requires native fixtures"]
fn strict_and_mapped_controls_require_verified_readbacks_on_both_inputs() {
    let mut mapped = delay("hidden37", "hidden37");
    mapped.args(["--map", "Gain=100 units", "Gain=100 units"]);
    // The fixture's diagnostic controls lack comparable displays. Pin them.
    for id in [2, 4, 6, 7, 8, 9] {
        let edit = format!("normalized:id:{id}=0");
        mapped.args(["--map", &edit, "-", "--map", "-", &edit]);
    }
    let doc = series(&mut mapped, 0);
    for i in 0..2 {
        let p = &doc["points"][i];
        assert_eq!(p["control_map"].as_array().unwrap().len(), 13);
        assert_eq!(
            p["delay"]["paths"][i]["events"][0]["candidate"]["lag_frames"],
            37
        );
    }
    let strict = series(&mut delay("gain", "level"), 2);
    let mut cmd = delay("gain", "level-drift");
    cmd.args(PAIR)
        .args(UNITY)
        .args(["--gate", "left:left:100:200"]);
    let text = run(&mut cmd, 2);
    let candidate = text.split_once("candidate:").unwrap().1;
    assert!(candidate.contains("rejected capture"));
    assert!(candidate.contains("left → left gate [100, 200)"));
    assert!(!text.contains("Δ"));
    let drift = series(&mut cmd, 2);
    assert_eq!(
        drift["points"][0]["candidate"]["delay"]["details"]["gates"][0]["unavailable"],
        "no_return"
    );
    for doc in [&strict, &drift] {
        for p in doc["points"].as_array().unwrap() {
            assert_eq!(p["error"]["kind"], "readback_mismatch");
            assert!(p.get("delay").is_none());
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn unavailable_gate_cannot_be_hidden_by_dropping_comparison_rows() {
    let mut doc = series(
        delay("echo", "echo").args([
            "--gate",
            "left:left:100:200",
            "--gate",
            "left:left:11990:12010",
        ]),
        2,
    );
    let point = &mut doc["points"][0];
    assert_eq!(
        point["delay"]["gates"][0]["energy"]["reference_unavailable"],
        "no_return"
    );
    point.as_object_mut().unwrap().remove("error");
    point["delay"]["complete"] = json!(true);
    point["delay"]["gates"].as_array_mut().unwrap().remove(0);
    assert!(!COMPARE.is_valid(&doc));
    doc["points"][0]["delay"]["gates"] = json!([]);
    assert!(!COMPARE.is_valid(&doc));
}

#[test]
#[ignore = "requires native fixtures"]
fn independent_missing_gate_outranks_invalid_audio() {
    for (a, b) in [("zero", "nonfinite"), ("nonfinite", "zero")] {
        let doc = series(delay(a, b).args(["--gate", "left:left:100:200"]), 2);
        let first = &doc["points"][0];
        assert_eq!(first["error"]["kind"], "unavailable_gate");
        let message = first["error"]["message"].as_str().unwrap();
        assert!(message.contains("non-finite") && message.contains("no_return"));
        assert!(first.get("delay").is_none());
        assert_eq!(doc["points"][1]["error"]["kind"], "invalid_audio");
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn invalid_audio_and_execution_failures_leave_no_deltas() {
    for (name, exit) in [("nonfinite", 1), (CRASH, 3)] {
        let doc = series(
            delay("hidden37", name).args(["--gate", "left:left:30:40"]),
            exit,
        );
        assert_eq!(
            doc["points"][0]["reference"]["delay"]["details"]["gates"][0]["energy"],
            0.25
        );
        for p in doc["points"].as_array().unwrap() {
            assert!(p.get("delay").is_none());
            assert!(p["reference"]["delay"].is_object());
            if exit == 1 {
                assert_eq!(p["candidate"]["delay"]["unavailable"], "invalid_audio");
            }
        }
    }
}
