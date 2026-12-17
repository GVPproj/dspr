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
fn recipe_plots_and_settings_match_the_passing_suites() {
    let guide = include_str!("../docs/src/curves.md");
    let reports = contract::validator(include_str!("../docs/src/test-v1.schema.json"));
    let settings = contract::validator(include_str!("../docs/src/settings-v1.schema.json"));
    for (curve, fixture) in [("response", "lowpass"), ("transfer", "compressor")] {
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
        plot::check(case, &svg);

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
