//! Check the published v1 contracts without rendering or loading a plugin.
#[path = "support/contract.rs"]
mod contract;

use serde_json::{Value, json};
use std::sync::LazyLock;

static SUITE: LazyLock<jsonschema::Validator> = LazyLock::new(|| {
    let schema = include_str!("../docs/src/suite-v1.schema.json");
    jsonschema::validator_for(&serde_json::from_str(schema).unwrap()).unwrap()
});

fn noise_suite() -> Value {
    let suite = yaml_serde::from_str(include_str!("../examples/noise.yaml")).unwrap();
    SUITE.validate(&suite).unwrap();
    suite
}

fn remove(object: &mut Value, key: &str) -> Value {
    object.as_object_mut().unwrap().remove(key).unwrap()
}

#[test]
fn standalone_suite_and_measure_schemas_agree_on_timing_settings() {
    let suite: Value =
        serde_json::from_str(include_str!("../docs/src/suite-v1.schema.json")).unwrap();
    let measure: Value =
        serde_json::from_str(include_str!("../docs/src/measure-v1.schema.json")).unwrap();
    let signals = suite["$defs"]["signal"]["oneOf"].as_array().unwrap();
    for name in ["impulse", "step", "envelope", "modulation"] {
        let signal = signals
            .iter()
            .find(|s| s["properties"]["type"]["const"] == name)
            .unwrap();
        assert_eq!(signal, &measure["$defs"][name]);
    }
}

#[test]
fn modulation_uses_a_fixed_carrier_and_requires_the_matching_analyzer_for_each_metric() {
    let suite: Value = yaml_serde::from_str(include_str!("../examples/modulation.yaml")).unwrap();
    SUITE.validate(&suite).unwrap();
    for (key, value) in [
        ("type", json!("tone")),
        ("frequency_hz", json!(799)),
        ("frequency_hz", json!(191201)),
        ("level_dbfs_peak", json!(-100)),
        ("level_dbfs_peak", json!(1)),
        ("window_frames", json!(481)),
        ("hop_frames", json!(96)),
    ] {
        let mut bad = suite.clone();
        bad["tests"][0]["signal"][key] = value;
        assert!(!SUITE.is_valid(&bad), "accepted {}", bad["tests"][0]);
    }
    for metric in [
        "amplitude_rate_hz",
        "amplitude_depth_percent",
        "frequency_rate_hz",
        "frequency_depth_hz",
        "phase_rate_hz",
        "phase_depth_rad",
        "pitch_hz",
        "pitch_cents",
    ] {
        let mut case = suite.clone();
        case["tests"][0]["expect"] = json!({metric: {"channel": "left", "min": 0}});
        SUITE.validate(&case).unwrap();
        case["tests"][0]["analyze"] = json!(["peak"]);
        assert!(
            !SUITE.is_valid(&case),
            "accepted {metric} without modulation"
        );
        remove(&mut case["tests"][0], "analyze");
        remove(&mut case["tests"][0], "signal");
        case["tests"][0]["probe"] = json!("tone");
        assert!(!SUITE.is_valid(&case), "accepted {metric} on a named tone");
    }
}

#[test]
fn modulation_settings_save_the_carrier_not_the_derived_window() {
    let settings = contract::validator(include_str!("../docs/src/settings-v1.schema.json"));
    let mut saved: Value =
        serde_json::from_str(include_str!("../docs/src/recipes/response/settings.json")).unwrap();
    let suite: Value = yaml_serde::from_str(include_str!("../examples/modulation.yaml")).unwrap();
    saved["points"][0]["probe"] = suite["tests"][0]["signal"].clone();
    settings.validate(&saved).unwrap();
    saved["points"][0]["analyze"] = json!(["modulation", "peak"]);
    settings.validate(&saved).unwrap();
    for key in ["window_frames", "hop_frames"] {
        let mut bad = saved.clone();
        bad["points"][0]["probe"][key] = json!(96);
        assert!(!settings.is_valid(&bad), "accepted {key} in the probe");
    }
    saved["points"][0]["analyze"] = json!(["envelope"]);
    assert!(!settings.is_valid(&saved));
}

#[test]
fn noise_requires_an_explicit_source_and_response_plan() {
    let suite = noise_suite();
    let required = |path: &str, fields: &[&str]| {
        for field in fields {
            let mut bad = suite.clone();
            remove(bad["tests"][0].pointer_mut(path).unwrap(), field);
            assert!(!SUITE.is_valid(&bad), "accepted missing {path}/{field}");
        }
    };
    required("", &["id", "signal", "analyze", "fft"]);
    for key in suite["tests"][0]["signal"].as_object().unwrap().keys() {
        required("/signal", &[key]);
    }
    required("/fft", &["fft_length", "window", "overlap_frames"]);
}

#[test]
fn only_response_allows_fft_and_bin_checks() {
    let mut suite = noise_suite();
    let bins = remove(&mut suite["tests"][0], "expect_bins");
    SUITE.validate(&suite).unwrap();
    suite["tests"][0]["analyze"] = json!(["rms", "peak", "dc"]);
    assert!(!SUITE.is_valid(&suite));
    remove(&mut suite["tests"][0], "fft");
    SUITE.validate(&suite).unwrap();
    suite["tests"][0]["expect_bins"] = bins;
    assert!(!SUITE.is_valid(&suite));
}

#[test]
fn bin_rules_can_stand_alone_but_need_a_frequency_and_a_response_metric() {
    let mut suite = noise_suite();
    remove(&mut suite["tests"][0], "expect");
    suite["tests"][0]["analyze"] = json!(["response"]);
    suite["tests"][0]["fft"]["band_from_hz"] = json!(50);
    suite["tests"][0]["fft"]["band_to_hz"] = json!(12000);
    suite["tests"][0]["expect_bins"] =
        json!([{"frequency_hz": 100, "coherence": {"channel": "left", "min": 0.99}}]);
    SUITE.validate(&suite).unwrap();
    for bins in [
        json!([]),
        json!([{"frequency_hz": 100}]),
        json!([{"frequency_hz": 0, "coherence": {"min": 0.99}}]),
        json!([{"response_gain_db": {"max": -12}}]),
        json!([{"frequency_hz": 100, "coherence": {"target": 1}}]),
        json!([{"frequency_hz": 100, "coherence": {"min": 0.9}, "gain_db": {"max": 0}}]),
    ] {
        suite["tests"][0]["expect_bins"] = bins;
        assert!(!SUITE.is_valid(&suite), "accepted {}", suite["tests"][0]);
    }
    remove(&mut suite["tests"][0], "expect_bins");
    assert!(!SUITE.is_valid(&suite));
}

#[test]
fn time_metrics_require_the_corresponding_analysis() {
    let mut suite = json!({"version": 1, "plugin": "test.vst3", "tests": [{
        "id": "level", "signal": {"type": "tone", "frequency_hz": 1000, "level_dbfs_peak": -18}
    }]});
    for (metric, analysis, other) in [
        ("rms", "rms", "peak"),
        ("rms_dbfs", "rms", "dc"),
        ("peak", "peak", "dc"),
        ("peak_dbfs", "peak", "rms"),
        ("dc_offset", "dc", "rms"),
    ] {
        suite["tests"][0]["expect"] = json!({metric: {"max": 1}});
        suite["tests"][0]["analyze"] = json!([analysis]);
        SUITE.validate(&suite).unwrap();
        suite["tests"][0]["analyze"] = json!([other]);
        assert!(!SUITE.is_valid(&suite), "accepted {metric} with {other}");
    }
    suite["tests"][0] = json!({
        "id": "quiet", "signal": {"type": "silence"}, "analyze": ["dc"], "expect": {"dc_offset": {"max": 0}}
    });
    SUITE.validate(&suite).unwrap();
}

#[test]
fn named_probes_and_signals_do_not_mix() {
    let suite = noise_suite();
    for (key, value) in [
        ("probe", json!("tone")),
        ("frequency_hz", json!(1000)),
        ("signal", json!({"type": "silence"})),
        (
            "signal",
            json!({"type": "tone", "frequency_hz": 1000, "level_dbfs_peak": -18}),
        ),
        ("analyze", json!([])),
        ("analyze", json!(["rms", "peak", "dc", "response", "dc"])),
        ("analyze", json!(["rms", "peak", "dc", "response", "gain"])),
        ("expect", json!({})),
        ("expect", json!({"gain_db": {"max": 0}})),
    ] {
        let mut bad = suite.clone();
        bad["tests"][0][key] = value;
        assert!(!SUITE.is_valid(&bad), "accepted {}", bad["tests"][0]);
    }
    let mut named: Value = yaml_serde::from_str(include_str!("../examples/gain.yaml")).unwrap();
    SUITE.validate(&named).unwrap();
    for metric in ["response_gain_db", "coherence"] {
        named["tests"][0]["expect"] = json!({metric: {"min": 0}});
        assert!(!SUITE.is_valid(&named), "accepted {metric} on a named tone");
    }
}

#[test]
fn only_response_assertions_carry_bin_coordinates_even_when_not_run() {
    let schema = contract::validator(include_str!("../docs/src/test-v1.schema.json"));
    let mut report = json!({
        "version": 1, "exit_code": 2, "plugin": "test.vst3", "class_id": null,
        "results": [{"test_id": "noise", "status": "environment_error", "window_frames": null,
            "observation": {"version": 1, "error": {"kind": "no_host", "message": "not rendered"}},
            "assertions": [{"channel": "left", "expected": {"min": 0}, "status": "not_run",
                "actual": null, "signed_error": null}]
        }]
    });
    for metric in ["response_gain_db", "coherence"] {
        let check = &mut report["results"][0]["assertions"][0];
        check["metric"] = json!(metric);
        check["frequency_hz"] = json!(10000);
        check["bin"] = json!(1000);
        schema.validate(&report).unwrap();
        for (field, invalid) in [("frequency_hz", json!("10000")), ("bin", json!(1000.5))] {
            let mut bad = report.clone();
            remove(&mut bad["results"][0]["assertions"][0], field);
            assert!(!schema.is_valid(&bad), "accepted {metric} without {field}");
            bad["results"][0]["assertions"][0][field] = invalid;
            assert!(!schema.is_valid(&bad), "accepted invalid {field}");
        }
    }
    report["results"][0]["assertions"][0]["metric"] = json!("rms");
    assert!(!schema.is_valid(&report));
}

#[test]
fn tone_observation_and_settings_allow_the_same_optional_time_analyses() {
    let measure = contract::validator(include_str!("../docs/src/measure-v1.schema.json"));
    let settings = contract::validator(include_str!("../docs/src/settings-v1.schema.json"));
    let mut report: Value =
        serde_json::from_str(include_str!("../docs/src/recipes/response/report.json")).unwrap();
    let mut saved: Value =
        serde_json::from_str(include_str!("../docs/src/recipes/response/settings.json")).unwrap();
    let mut observation = report["results"][0]["points"][0]["observation"].take();
    measure.validate(&observation).unwrap();
    settings.validate(&saved).unwrap();
    for (analyze, valid) in [
        (json!(["dc", "peak", "rms"]), true),
        (json!([]), false),
        (json!(["peak", "peak"]), false),
        (json!(["rms_dbfs"]), false),
        (json!(["response"]), false),
        (json!(["modulation"]), false),
    ] {
        observation["analyze"] = analyze.clone();
        saved["points"][0]["analyze"] = analyze.clone();
        assert_eq!(
            measure.is_valid(&observation),
            valid,
            "observation: {analyze}"
        );
        assert_eq!(settings.is_valid(&saved), valid, "settings: {analyze}");
    }
}
