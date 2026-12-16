//! Check the published evidence without executing a plugin.
#[path = "support/contract.rs"]
mod contract;
#[path = "support/plot.rs"]
mod plot;

use serde_json::Value;
use std::fs;
use std::path::Path;

#[test]
fn recipe_plots_and_settings_match_the_passing_suites() {
    let guide = include_str!("../docs/site/src/content/docs/guides/curve-recipes.md");
    let reports = contract::validator(include_str!("../docs/site/public/test-v1.schema.json"));
    let settings = contract::validator(include_str!("../docs/site/public/settings-v1.schema.json"));
    for (curve, suite, fixture) in [
        (
            "response",
            include_str!("../examples/response.yaml"),
            "lowpass",
        ),
        (
            "transfer",
            include_str!("../examples/transfer.yaml"),
            "compressor",
        ),
    ] {
        assert!(guide.contains(suite.trim_end()));
        let dir = Path::new("docs/site/public/recipes").join(curve);
        let read = |file: &str| {
            assert!(guide.contains(&format!("/recipes/{curve}/{file}")));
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
