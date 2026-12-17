use super::*;

const CUBIC: &str = "target/fixtures/cubic/plughost-test-delay.vst3";
const STRONG: &str = "target/fixtures/cubic-strong/plughost-test-delay.vst3";
const NOISY: &str = "target/fixtures/cubic-noise/plughost-test-delay.vst3";
const INFINITY: &str = "target/fixtures/infinity/plughost-test-delay.vst3";
const DRIFT: &str = "target/fixtures/drift/plughost-test-delay.vst3";

#[test]
#[ignore = "requires native fixtures"]
fn cubic_harmonics_and_ratios_share_the_tone_and_match_the_analytic_prediction() {
    let mut cmd = Command::new(DSPR);
    cmd.args([
        "measure",
        CUBIC,
        "distortion",
        "--levels-dbfs-peak=-6.0206,-12.0412",
        "--band-to-hz",
        "20000",
    ]);
    let text = run(&mut cmd, 0);
    for part in [
        "1000 Hz at -6.0206 dBFS peak",
        "20–20000 Hz",
        "H3 3000 Hz",
        "dBc",
        "THD 5.263",
        "THD+N 5.263",
        "output fundamental",
    ] {
        assert!(text.contains(part), "{text}");
    }
    let dir = tempfile::tempdir().unwrap();
    let schema = include_str!("../../docs/src/curve-v1.schema.json");
    let (mut doc, settings) = artifacts::capture(&mut cmd, dir.path(), 0, schema);
    assert_eq!(doc["curve"], "distortion");
    for (i, peak) in [0.5_f64, 0.25].into_iter().enumerate() {
        let point = &doc["points"][i];
        let plan = &point["distortion_plan"];
        assert_eq!(plan, &settings["points"][i]["distortion_plan"]);
        assert_eq!(plan["grid"]["frames"], json!({"start":24000,"end":48000}));
        assert_eq!(plan["reference"], "output_fundamental");
        assert_eq!(plan["last_order"], 5);
        let third = peak.powi(3) / 4.;
        let fundamental = peak + 3. * third;
        for out in point["distortion"].as_array().unwrap() {
            let h3 = out["harmonics"]
                .as_array()
                .unwrap()
                .iter()
                .find(|h| h["order"] == 3)
                .expect("H3");
            for (value, answer) in [
                (&out["fundamental_dbfs_peak"], 20. * fundamental.log10()),
                (&h3["dbfs_peak"], 20. * third.log10()),
                (&h3["dbc"], 20. * (third / fundamental).log10()),
                (&out["thd_percent"], 100. * third / fundamental),
                (&out["thdn_percent"], 100. * third / fundamental),
            ] {
                assert!(
                    (value.as_f64().unwrap() - answer).abs() < 0.01,
                    "{value} vs {answer}"
                );
            }
        }
    }
    doc["points"][0]
        .as_object_mut()
        .unwrap()
        .remove("distortion");
    assert!(!contract::validator(schema).is_valid(&doc));
}

#[test]
#[ignore = "requires native fixtures"]
fn missing_carrier_does_not_stop_the_grid_or_hide_invalid_audio() {
    let schema = contract::validator(include_str!("../../docs/src/curve-v1.schema.json"));
    for (plugin, code) in [(VST, 2), (INFINITY, 1)] {
        let mut cmd = Command::new(DSPR);
        cmd.args([
            "measure",
            plugin,
            "distortion",
            "--levels-dbfs-peak=-12,-6",
            "--json",
        ]);
        if code == 2 {
            cmd.args(["--set-normalized", "Gain=0"]);
        }
        let doc: Value = serde_json::from_str(&run(&mut cmd, code)).unwrap();
        schema.validate(&doc).unwrap();
        assert_eq!(doc["points"].as_array().unwrap().len(), 2);
        let second = &doc["points"][1];
        assert!(second["distortion"][1]["thdn_percent"].is_null());
        if code == 2 {
            assert_eq!(doc["error"]["kind"], "unavailable_fundamental");
            assert!(second["distortion"][0]["fundamental_dbfs_peak"].is_null());
        } else {
            assert_eq!(second["first_non_finite"]["channel"], "right");
            assert_eq!(second["distortion"][1]["harmonics"], json!([]));
            assert!(second["distortion"][0]["fundamental_dbfs_peak"].is_number());
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn svg_preserves_assertion_status_when_the_actual_is_missing() {
    let temp = tempfile::tempdir().unwrap();
    let suite = temp.path().join("distortion.yaml");
    std::fs::write(
        &suite,
        r#"version: 1
plugin: unused
parameters:
  Gain: {normalized: 1}
tests:
  - id: right-channel
    probe: distortion
    frequency_hz: 1000
    levels_dbfs_peak: [-12]
    band_from_hz: 20
    band_to_hz: 20000
    max_order: 5
    expect_points:
      - level_dbfs_peak: -12
        thdn_percent: {channel: right, max: 0.00000125}
"#,
    )
    .unwrap();
    for (plugin, exit, status) in [(INFINITY, 1, "invalid_audio"), (DRIFT, 2, "not_run")] {
        let dir = temp.path().join(status);
        let mut cmd = Command::new(DSPR);
        cmd.arg("test").arg(&suite).args(["--plugin", plugin]);
        let (doc, _) = artifacts::capture(&mut cmd, &dir, exit, artifacts::TEST);
        let check = &doc["results"][0]["points"][0]["assertions"][0];
        assert_eq!(check["status"], status);
        assert!(check["actual"].is_null());
        let svg = std::fs::read_to_string(dir.join("case-1-distortion.svg")).unwrap();
        let plot = roxmltree::Document::parse(&svg).unwrap();
        let row = plot
            .descendants()
            .find(|n| n.attribute("data-metric") == Some("thdn_percent"))
            .unwrap();
        assert_eq!(row.attribute("data-status"), check["status"].as_str());
        assert_eq!(row.attribute("data-actual"), None);
        assert_eq!(row.attribute("data-max"), Some("0.00000125"));
        assert_eq!(
            row.first_element_child().unwrap().text().unwrap(),
            status.to_uppercase()
        );
        assert!(svg.contains("expected max 1.25e-6"));
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn stronger_cubic_and_added_noise_break_different_limits() {
    let mut hashes = std::collections::HashSet::new();
    for (plugin, exit) in [(CUBIC, 0), (STRONG, 1), (NOISY, 1)] {
        let mut cmd = Command::new(DSPR);
        cmd.args(["test", "examples/distortion.yaml", "--plugin", plugin]);
        let dir = tempfile::tempdir().unwrap();
        let (doc, settings) = artifacts::capture(&mut cmd, dir.path(), exit, artifacts::TEST);
        let points = doc["results"][0]["points"].as_array().unwrap();
        let identity = &points[0]["observation"]["plugin"];
        assert!(hashes.insert(identity["binary_sha256"].as_str().unwrap().to_owned()));
        assert_eq!(points.len(), 3);
        assert_eq!(
            doc["artifacts"]["audio"].as_array().unwrap().len(),
            if exit == 0 { 0 } else { 2 }
        );
        for (i, point) in points.iter().enumerate() {
            assert_eq!(&settings["points"][i]["plugin"], identity);
            assert_eq!(
                point["observation"]["parameters"][0]["effective_normalized"],
                1.
            );
            for check in point["assertions"].as_array().unwrap() {
                let fail =
                    plugin == STRONG || (plugin == NOISY && check["metric"] == "thdn_percent");
                assert_eq!(
                    check["status"],
                    if fail { "fail" } else { "pass" },
                    "{plugin} {check}"
                );
            }
        }
        let svg = std::fs::read_to_string(dir.path().join("case-1-distortion.svg")).unwrap();
        let plot = roxmltree::Document::parse(&svg).unwrap();
        let left = plot
            .descendants()
            .find(|n| {
                n.attribute("data-channel") == Some("left")
                    && n.attribute("data-level-dbfs-peak") == Some("-6.0206")
            })
            .unwrap();
        let ratio = left
            .children()
            .find(|n| n.attribute("data-metric") == Some("thdn_percent"))
            .unwrap();
        assert_eq!(
            ratio.attribute("data-status"),
            Some(if exit == 0 { "pass" } else { "fail" })
        );
        assert_eq!(ratio.attribute("data-max"), Some("5.42"));
        let actual: f64 = ratio.attribute("data-actual").unwrap().parse().unwrap();
        let expected = match plugin {
            CUBIC => 5.263,
            STRONG => 9.091,
            _ => 5.708,
        };
        assert!((actual - expected).abs() < 0.01);
        for label in ["left", "right", "-6.0206", "H3", "3000", "THD+N", "5.42"] {
            assert!(svg.contains(label), "missing {label}");
        }
    }
}
