//! Check the published suite and its gain mapping without building or loading a plugin.
use dspr::measurement::measure;
use dspr::signal::{apply_gain, reference_tone};
use serde_json::{Value, json};

#[test]
fn regression_setting_matches_the_target_before_but_not_after_one_db_of_trim() {
    let suite: Value = yaml_serde::from_str(include_str!("../examples/regression.yaml")).unwrap();
    let schema = include_str!("../docs/site/public/suite-v1.schema.json");
    jsonschema::validator_for(&serde_json::from_str(schema).unwrap())
        .unwrap()
        .validate(&suite)
        .unwrap();
    let rule = &suite["tests"][0]["expect"]["gain_db"];
    assert_eq!(rule, &json!({"target": -6, "tolerance": 0.01}));
    let gain = suite["parameters"]["Gain"]["normalized"].as_f64().unwrap() as f32;
    let tone = reference_tone();
    let window = &tone[24000..48000];
    let input = measure(window).unwrap();
    let configured: Vec<_> = window.iter().map(|sample| sample * gain).collect();
    for trim in [0.0, 1.0] {
        let output = measure(&apply_gain(&configured, trim)).unwrap();
        let actual = output.rms_gain_db_from(&input).unwrap();
        let error = actual - rule["target"].as_f64().unwrap();
        assert!((error - trim).abs() <= 0.01, "error {error} dB");
    }
}
