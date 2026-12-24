use super::*;

fn fixture(name: &str) -> String {
    format!("target/fixtures/{name}/plughost-test-delay.vst3")
}

#[test]
#[ignore = "requires native fixtures"]
fn explicit_gate_does_not_short_circuit_the_other_excitation_or_change_feedback() {
    for (gate, exit) in [("left:left:11990:12010", 0), ("left:left:12001:12010", 2)] {
        let mut cmd = Command::new(DSPR);
        cmd.args([
            "measure",
            &fixture("ping-pong"),
            "delay",
            "--measure-ms",
            "800",
            "--gate",
            gate,
            "--json",
        ]);
        let doc: Value = serde_json::from_str(&run(&mut cmd, exit)).unwrap();
        measure::MEASURE.validate(&doc).unwrap();
        assert_eq!(doc["captures"][1]["delay"]["fit"]["spacing_frames"], 12000.);
        let d = &doc["captures"][0]["delay"];
        assert_eq!(d["fit"]["spacing_frames"], 12000.);
        let reading = &d["details"]["gates"][0];
        if exit == 0 {
            assert_eq!(reading["energy"], 0.0625);
        } else {
            assert_eq!(doc["error"]["kind"], "unavailable_gate");
            assert_eq!(reading["unavailable"], "no_return");
            assert!(reading["energy"].is_null());
            assert_eq!(reading.get("support"), Some(&Value::Null));
            let mut bad = doc.clone();
            bad["captures"][0]["delay"]["details"]["gates"][0]["support"] = json!({
                "floor": 0.1, "floor_source": "threshold",
                "low": {"frequency_hz": 750, "magnitude": 1},
                "high": {"frequency_hz": 12000, "magnitude": 1}
            });
            assert!(!measure::MEASURE.is_valid(&bad));
        }
    }
}

pub(super) fn assert_support_text(text: &str, support: &Value) {
    let floor = support["floor"].as_f64().unwrap();
    let source = support["floor_source"].as_str().unwrap();
    assert!(
        text.contains(&format!("linear floor {floor:.6e} ({source})")),
        "{text}"
    );
    for band in ["low", "high"] {
        let magnitude = support[band]["magnitude"].as_f64().unwrap();
        let hz = support[band]["frequency_hz"].as_f64().unwrap();
        assert!(
            text.contains(&format!("{band} min {magnitude:.6e} at {hz} Hz")),
            "{text}"
        );
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn wider_gate_explains_a_weak_high_band_without_changing_detection_or_fit() {
    let mut previous = None;
    for (end, exit, source, floor, minimum) in [
        (144008, 0, "threshold", 4e-6, 4.170935e-6),
        (144020, 2, "subthreshold_sum", 4.311038e-6, 3.282250e-6),
    ] {
        let mut cmd = Command::new(DSPR);
        cmd.args([
            "measure",
            &fixture("ping-pong"),
            "delay",
            "--measure-ms",
            "3100",
            "--threshold",
            "0.000001",
            "--preview-thresholds",
            "0.001",
            "--gate",
            &format!("left:right:144000:{end}"),
        ]);
        let text = run(&mut cmd, exit);
        let doc: Value = serde_json::from_str(&run(cmd.arg("--json"), exit)).unwrap();
        measure::MEASURE.validate(&doc).unwrap();
        let d = &doc["captures"][0]["delay"];
        let gate = &d["details"]["gates"][0];
        assert_eq!(d["returns"].as_array().unwrap().len(), 12);
        assert_eq!(
            d["details"]["previews"][0]["returns"]
                .as_array()
                .unwrap()
                .len(),
            9
        );
        let timeline = (&d["returns"], &d["fit"]);
        if let Some((returns, fit)) = previous {
            assert_eq!(timeline, (&returns, &fit));
        }
        previous = Some((d["returns"].clone(), d["fit"].clone()));
        assert!(gate["energy"].is_number() && gate["low_db"].is_number());
        assert_eq!(gate["high_db"].is_null(), exit == 2);
        let s = &gate["support"];
        assert_eq!(s["floor_source"], source);
        assert!((s["floor"].as_f64().unwrap() - floor).abs() < 1e-12);
        assert_eq!(s["high"]["frequency_hz"], 18000.);
        assert!((s["high"]["magnitude"].as_f64().unwrap() - minimum).abs() < 1e-12);
        assert_support_text(&text, s);
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn stereo_delay_records_one_timeline_and_plot_per_excitation() {
    for (name, alternating, low, high) in [
        ("ping-pong", true, -4.45545671, -7.63939524),
        ("independent", false, -4.45545671, -7.63939524),
        ("output-eq", true, -4.43697499, -4.43697499),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = Command::new(DSPR);
        cmd.args([
            "measure",
            &fixture(name),
            "delay",
            "--offset-frames",
            "511",
            "--settle-ms",
            "0",
            "--measure-ms",
            "1600",
            "--block-frames",
            "127",
        ]);
        let text = run(&mut cmd, 0);
        assert_eq!(text.contains("consistent with ping-pong"), alternating);
        let (doc, settings) = artifacts::capture(&mut cmd, dir.path(), 0, measure::MEASURE_SCHEMA);
        let sides = ["left", "right"];
        for (index, input) in sides.into_iter().enumerate() {
            let c = &doc["captures"][index];
            let d = &c["delay"];
            assert_eq!(c["probe"]["input"], input);
            assert_eq!(c["channels"][index]["input"]["silent"], false);
            assert_eq!(c["channels"][1 - index]["input"]["silent"], true);
            let point = &settings["points"][index];
            for field in [
                "probe",
                "settings",
                "measurement",
                "parameters",
                "plugin",
                "latency_frames",
            ] {
                assert_eq!(point[field], c[field]);
            }
            assert_eq!(point["point_index"], index + 1);
            assert_eq!(d["removed_frames"], 37);
            assert_eq!(d["stimulus_frame"], 511);
            assert_eq!(d["fit"]["spacing_frames"], 12000.);
            assert_eq!(d["fit"]["alternating"], alternating);
            assert_eq!(d["fit"]["first_crossed"], false);
            assert_eq!(
                d["outputs"][1 - index]["status"],
                if alternating { "detected" } else { "absent" }
            );
            let file = format!("case-1-delay-{input}.svg");
            assert_eq!(doc["artifacts"]["plots"][index]["svg"], file);
            let svg = std::fs::read_to_string(dir.path().join(file)).unwrap();
            let plot = roxmltree::Document::parse(&svg).unwrap();
            assert_eq!(plot.root_element().attribute("data-input"), Some(input));
            for series in ["return", "peak", "low", "high"] {
                assert_eq!(
                    plot.descendants()
                        .filter(|n| n.attribute("class") == Some(series))
                        .count(),
                    6
                );
            }
            assert_eq!(d["returns"].as_array().unwrap().len(), 6);
            for n in 0..6 {
                let r = &d["returns"][n];
                let output = sides[index ^ if alternating { n % 2 } else { 0 }];
                assert_eq!(r["channel"], output);
                let frame = 511 + 12000 * (n + 1);
                assert_eq!(r["onset_frame"], frame);
                assert!(
                    plot.descendants()
                        .any(|node| node.attribute("data-onset-frame")
                            == Some(frame.to_string().as_str())
                            && node.parent().unwrap().attribute("data-channel") == Some(output))
                );
                for (band, expected) in [("low", low), ("high", high)] {
                    let delta = &r[format!("{band}_change_db")];
                    if n == 0 {
                        assert!(delta.is_null());
                    } else {
                        assert!(
                            (delta.as_f64().unwrap() - expected).abs() < 1e-5,
                            "{delta} vs {expected}"
                        );
                    }
                }
            }
        }
        for (pointer, value) in [
            ("/captures/1/probe/input", json!("left")),
            ("/captures/0/channels/1/input/silent", json!(false)),
            ("/captures/0/delay/returns/0/gate", Value::Null),
            ("/captures/0/delay/returns/0/low_change_db", json!(-6.)),
            ("/captures/0/delay/returns/1/high_db", Value::Null),
            ("/captures/1/delay/returns/3/low_change_db", Value::Null),
            ("/captures/0/delay/fit/alternating", json!(!alternating)),
            ("/captures/0/delay/fit/max_error_frames", json!(0.51)),
            ("/artifacts/plots/1/svg", json!("case-1-delay-left.svg")),
        ] {
            let mut bad = doc.clone();
            *bad.pointer_mut(pointer).unwrap() = value;
            assert!(!measure::MEASURE.is_valid(&bad), "{pointer}");
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn threshold_previews_reuse_two_captures_and_do_not_change_the_fit() {
    let mut cmd = Command::new(DSPR);
    cmd.args([
        "measure",
        &fixture("ping-pong"),
        "delay",
        "--measure-ms",
        "1600",
        "--preview-thresholds",
        "0.001,1",
    ]);
    let dir = tempfile::tempdir().unwrap();
    let (doc, settings) = artifacts::capture(&mut cmd, dir.path(), 0, measure::MEASURE_SCHEMA);
    assert_eq!(settings["points"].as_array().unwrap().len(), 2);
    for i in 0..2 {
        assert_eq!(
            settings["points"][i]["delay_options"]["preview_thresholds"],
            json!([0.001, 1.0])
        );
        let d = &doc["captures"][i]["delay"];
        assert_eq!(d["fit"]["spacing_frames"], 12000.);
        assert_eq!(d["details"]["usable"], 6);
        assert_eq!(d["details"]["previews"][1]["returns"], json!([]));
        assert!(d["returns"][0]["cluster"]["strength"].is_number());
    }
    let svg = std::fs::read_to_string(dir.path().join("case-1-delay-left.svg")).unwrap();
    let plot = roxmltree::Document::parse(&svg).unwrap();
    assert!(
        plot.descendants()
            .any(|n| n.attribute("data-prompt-gain").is_some())
    );
}

#[test]
#[ignore = "requires native fixtures"]
fn alternating_delay_keeps_output_eq_in_adjacent_changes_but_not_feedback_loss() {
    let mut cmd = Command::new(DSPR);
    cmd.args([
        "measure",
        &fixture("output-eq-right"),
        "delay",
        "--sample-rate-hz",
        "48000",
        "--measure-ms",
        "1100",
        "--json",
    ]);
    let doc: Value = serde_json::from_str(&run(&mut cmd, 0)).unwrap();
    measure::MEASURE.validate(&doc).unwrap();
    let feedback_db = 20. * 0.6_f64.log10();
    let sides = ["left", "right"];
    for (i, input) in sides.into_iter().enumerate() {
        let capture = &doc["captures"][i];
        assert_eq!(capture["probe"]["input"], input);
        let delay = &capture["delay"];
        assert_eq!(delay["fit"]["alternating"], true);
        let returns = delay["returns"].as_array().unwrap();
        assert_eq!(returns.len(), 4);
        assert_eq!(returns[0]["channel"], input);
        // The right wet FIR [0.99, 0.01] cuts these band means in dB on entry
        // and restores them on exit. Three changes weight one direction twice.
        for (band, cut) in [("low", 0.00097354), ("high", 0.11952622)] {
            for (n, event) in returns.iter().enumerate().skip(1) {
                let output = sides[(i + n) % 2];
                assert_eq!(event["channel"], output);
                let expected = feedback_db + if output == "right" { -cut } else { cut };
                let change = &event[format!("{band}_change_db")];
                assert!(
                    (change.as_f64().unwrap() - expected).abs() < 1e-5,
                    "{input} {band} change {n}: {change} vs {expected}"
                );
            }
            let loss = &delay["fit"][format!("{band}_db_per_repeat")];
            assert!(
                (loss.as_f64().unwrap() - feedback_db).abs() < 1e-5,
                "{input} {band} fit: {loss} vs {feedback_db}"
            );
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn delay_suite_detects_a_route_or_loss_change_and_never_passes_missing_evidence() {
    for (name, exit, failures) in [
        ("ping-pong", 0, vec![]),
        ("independent", 1, vec!["alternating"]),
        (
            "output-eq",
            1,
            vec!["low_db_per_repeat", "high_db_per_repeat"],
        ),
        ("zero", 2, vec![]),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = Command::new(DSPR);
        cmd.args(["test", "examples/delay.yaml", "--plugin", &fixture(name)]);
        let (doc, settings) = artifacts::capture(&mut cmd, dir.path(), exit, artifacts::TEST);
        assert_eq!(doc["exit_code"], exit);
        assert_eq!(settings["points"].as_array().unwrap().len(), 2);
        assert_eq!(doc["artifacts"]["plots"].as_array().unwrap().len(), 2);
        if exit == 1 {
            assert_eq!(doc["artifacts"]["audio"].as_array().unwrap().len(), 2);
        }
        for (i, side) in ["left", "right"].into_iter().enumerate() {
            let checks = doc["results"][0]["captures"][i]["assertions"]
                .as_array()
                .unwrap();
            assert_eq!(checks.len(), 5);
            for check in checks {
                assert_eq!(check["channel"], side);
                if exit == 2 {
                    assert_eq!(check["status"], "unavailable");
                    assert!(check["actual"].is_null());
                } else if failures.contains(&check["metric"].as_str().unwrap()) {
                    assert_eq!(check["status"], "fail");
                } else {
                    assert_eq!(check["status"], "pass");
                }
            }
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn delay_keeps_missing_and_non_finite_observations_distinct_from_host_errors() {
    for (name, exit) in [("ping-pong", 0), ("nonfinite", 1), ("no-such-plugin", 2)] {
        let mut cmd = Command::new(DSPR);
        cmd.args([
            "measure",
            &fixture(name),
            "delay",
            "--measure-ms",
            "600",
            "--json",
        ]);
        let doc: Value = serde_json::from_str(&run(&mut cmd, exit)).unwrap();
        measure::MEASURE.validate(&doc).unwrap();
        assert!(doc.get("artifacts").is_none());
        if exit == 2 {
            assert!(doc["error"].is_object());
        } else {
            for capture in doc["captures"].as_array().unwrap() {
                assert_eq!(capture["first_non_finite"].is_object(), exit == 1);
                assert!(capture["delay"]["fit"].is_null());
                assert_eq!(
                    capture["delay"]["unavailable"],
                    if exit == 1 {
                        "invalid_audio"
                    } else {
                        "insufficient_repeats"
                    }
                );
            }
        }
    }
}
