//! Check the published evidence without executing a plugin.
#[path = "support/contract.rs"]
mod contract;
#[path = "support/plot.rs"]
mod plot;

use serde_json::Value;
use std::fs;
use std::path::Path;

#[test]
fn timing_example_keeps_static_gains_and_crossing_evidence_together() {
    let guide = include_str!("../docs/src/dynamics.md");
    let read = |file: &str| {
        assert!(guide.contains(&format!("recipes/timing/{file}")));
        fs::read_to_string(Path::new("docs/src/recipes/timing").join(file)).unwrap()
    };
    let report: Value = serde_json::from_str(&read("report.json")).unwrap();
    let settings: Value = serde_json::from_str(&read("settings.json")).unwrap();
    contract::validator(include_str!("../docs/src/test-v1.schema.json"))
        .validate(&report)
        .unwrap();
    contract::validator(include_str!("../docs/src/settings-v1.schema.json"))
        .validate(&settings)
        .unwrap();
    assert_eq!(report["exit_code"], 0);
    let cases = &report["results"];
    let plots = &report["artifacts"]["plots"];
    plot::check(&cases[0], &read(plots[0]["svg"].as_str().unwrap()));
    let obs = &cases[1]["observation"];
    let bundle = "target/fixtures/timing/plughost-test-delay.vst3";
    assert_eq!(report["plugin"], format!("examples/../{bundle}"));
    assert_eq!(obs["plugin"]["bundle"], bundle);
    for (i, point) in [
        &cases[0]["points"][0]["observation"],
        &cases[0]["points"][1]["observation"],
        obs,
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(point["plugin"], obs["plugin"]);
        for key in [
            "plugin",
            "settings",
            "probe",
            "parameters",
            "settling",
            "measurement",
        ] {
            assert_eq!(settings["points"][i][key], point[key], "{i}: {key}");
        }
    }
    let svg = read(plots[1]["svg"].as_str().unwrap());
    let plot = roxmltree::Document::parse(&svg).unwrap();
    let env = &obs["envelope"];
    assert_eq!(env["detector"]["resolution_ms"], 1.0);
    for row in env["outputs"].as_array().unwrap() {
        let panel = plot
            .descendants()
            .find(|n| n.attribute("data-channel") == row["channel"].as_str())
            .unwrap();
        assert_eq!(
            panel
                .descendants()
                .filter(|n| n.attribute("class") == Some("plateau"))
                .count(),
            3
        );
        let mut markers = panel
            .descendants()
            .filter(|n| n.attribute("class") == Some("crossing"));
        for (i, expected) in [40., 80.].into_iter().enumerate() {
            let edge = &row["transitions"][i];
            assert_eq!(edge["attack"], i == 0);
            assert!((edge["duration_ms"].as_f64().unwrap() - expected).abs() <= 1.);
            for key in ["crossing_10_ms", "crossing_90_ms"] {
                let ms = edge[key].as_f64().unwrap();
                let title = markers
                    .next()
                    .unwrap()
                    .first_element_child()
                    .unwrap()
                    .text()
                    .unwrap();
                assert!(title.contains(&format!("{ms:.4} ms")));
            }
        }
        assert!(markers.next().is_none());
    }
}

#[test]
fn distortion_report_needs_resolved_harmonics_for_numeric_thd() {
    let schema = contract::validator(include_str!("../docs/src/test-v1.schema.json"));
    let mut report: Value =
        serde_json::from_str(include_str!("../docs/src/recipes/distortion/report.json")).unwrap();
    schema.validate(&report).unwrap();
    let point = &mut report["results"][0]["points"][2];
    let third = point["observation"]["distortion"][0]["harmonics"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|h| h["order"] == 3)
        .unwrap();
    third["dbfs_peak"] = Value::Null;
    third["dbc"] = Value::Null;
    assert!(!schema.is_valid(&report));

    // Null THD is now consistent with the lines, but the left checks
    // cannot borrow the right channel's H3 or score on residual power.
    report["results"][0]["points"][2]["observation"]["distortion"][0]["thd_percent"] = Value::Null;
    assert!(!schema.is_valid(&report));
    report["results"][0]["points"][2]["assertions"]
        .as_array_mut()
        .unwrap()
        .retain(|c| c["channel"] != "left" || c["metric"] == "thdn_percent");
    schema.validate(&report).unwrap();
    report["results"][0]["points"][2]["observation"]["distortion"][0]["thdn_percent"] = Value::Null;
    assert!(!schema.is_valid(&report));
}

fn check_distortion(case: &Value, svg: &str) {
    let plot = roxmltree::Document::parse(svg).unwrap();
    let mut panels = plot
        .descendants()
        .filter(|n| n.has_attribute("data-channel"));
    for point in case["points"].as_array().unwrap() {
        let drive = point["level_dbfs_peak"].as_f64().unwrap();
        let a = 10_f64.powf(drive / 20.);
        let third = a.powi(3) / 4.;
        let ratio = 100. * third / (a + 3. * third);
        for output in point["observation"]["distortion"].as_array().unwrap() {
            // JSON Schema cannot join assertions to a channel and order in
            // another array. Check the exact published values as a consumer.
            for check in point["assertions"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|c| c["channel"] == output["channel"])
            {
                let metric = check["metric"].as_str().unwrap();
                let reading = if let Some(unit) = metric.strip_prefix("harmonic_") {
                    let line = output["harmonics"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|h| h["order"] == check["order"])
                        .unwrap();
                    &line[unit]
                } else {
                    &output[metric]
                };
                assert!(reading.is_number());
                assert_eq!(check["actual"], *reading);
            }
            let panel = panels.next().unwrap();
            assert_eq!(panel.attribute("data-channel"), output["channel"].as_str());
            assert_eq!(
                panel
                    .attribute("data-level-dbfs-peak")
                    .unwrap()
                    .parse::<f64>()
                    .unwrap(),
                drive
            );
            let h3 = panel
                .children()
                .find(|n| n.attribute("data-order") == Some("3"))
                .unwrap();
            assert_eq!(h3.attribute("data-frequency-hz"), Some("3000"));
            let level: f64 = h3
                .descendants()
                .find_map(|n| n.attribute("data-dbfs-peak"))
                .unwrap()
                .parse()
                .unwrap();
            assert!((level - 20. * third.log10()).abs() < 0.01);
            for metric in ["thd_percent", "thdn_percent"] {
                assert!((output[metric].as_f64().unwrap() - ratio).abs() < 0.01);
            }
        }
    }
    assert!(panels.next().is_none());
}

#[test]
fn recipe_plots_and_settings_match_the_passing_suites() {
    let curves = include_str!("../docs/src/curves.md");
    let reports = contract::validator(include_str!("../docs/src/test-v1.schema.json"));
    let settings = contract::validator(include_str!("../docs/src/settings-v1.schema.json"));
    for (curve, fixture, guide) in [
        ("response", "lowpass", curves),
        ("transfer", "compressor", curves),
        (
            "distortion",
            "cubic",
            include_str!("../docs/src/distortion.md"),
        ),
    ] {
        let dir = Path::new("docs/src/recipes").join(curve);
        let read = |file: &str| {
            assert!(guide.contains(&format!("recipes/{curve}/{file}")));
            fs::read_to_string(dir.join(file)).unwrap()
        };
        let report: Value = serde_json::from_str(&read("report.json")).unwrap();
        reports.validate(&report).unwrap();
        assert_eq!(report["exit_code"], 0);
        let files = &report["artifacts"];
        let saved: Value =
            serde_json::from_str(&read(files["settings"].as_str().unwrap())).unwrap();
        settings.validate(&saved).unwrap();
        let case = &report["results"][0];
        assert_eq!(case["curve"], curve);
        assert_eq!(case["status"], "pass");
        let svg = read(files["plots"][0]["svg"].as_str().unwrap());
        if curve == "distortion" {
            check_distortion(case, &svg);
        } else {
            plot::check(case, &svg);
        }

        let points = case["points"].as_array().unwrap();
        assert_eq!(points.len(), saved["points"].as_array().unwrap().len());
        let bundle = format!("target/fixtures/{fixture}/plughost-test-delay.vst3");
        assert_eq!(report["plugin"], format!("examples/../{bundle}"));
        for (i, point) in points.iter().enumerate() {
            let obs = &point["observation"];
            assert_eq!(obs["plugin"]["bundle"], bundle);
            for field in [
                "plugin",
                "probe",
                "settings",
                "parameters",
                "distortion_plan",
                "settling",
                "measurement",
            ] {
                assert_eq!(
                    saved["points"][i][field], obs[field],
                    "{curve} #{i}: {field}"
                );
            }
        }
    }
}
