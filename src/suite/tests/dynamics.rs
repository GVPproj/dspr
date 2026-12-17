use super::*;

const STEP: &str = include_str!("../../../examples/step.yaml");
const TIMING: &str = include_str!("../../../examples/timing.yaml");

#[test]
fn signal_rules_require_analyzer_and_unique_explicit_edges_before_the_first_render() {
    let schema = jsonschema::validator_for(&serde_json::from_str(SUITE_SCHEMA).unwrap()).unwrap();
    // Bursts can supply level checks but not timing across a silent gap.
    let burst = SECOND
        .split_once("    expect_transitions:")
        .unwrap()
        .0
        .replace("burst: false", "burst: true")
        .replace("[envelope]", "[envelope, peak]")
        + "    expect: {peak: {max: 1}}\n";
    for source in [STEP, TIMING, &burst] {
        schema
            .validate(&yaml_serde::from_str(source).unwrap())
            .unwrap();
        parse(source);
    }
    for bad in [
        STEP.replace("[step]", "[peak]"),
        STEP.replace("[step]", "[envelope]"),
        STEP.replace("band: 0.0001", "band: 0"),
        STEP.replace("from: 0.25", "from: 1.00000001"),
        STEP.replace("to: -0.25", "to: -1.00000001"),
        GAIN.replace("gain_db:", "settling_frames:"),
        TIMING.replace("[envelope]", "[peak]"),
        TIMING.replace("burst: false", "burst: true"),
        TIMING.replace("transition: attack", "transition: both"),
        TIMING.replace("repetition: 1", "repetition: 0"),
        TIMING.replace("repetition: 1", ""),
        TIMING.replace("duration_ms:", "attack_ms:"),
    ] {
        assert!(
            !schema.is_valid(&yaml_serde::from_str(&bad).unwrap()),
            "{bad}"
        );
        assert!(Suite::parse(&bad, Path::new("."), None).is_err(), "{bad}");
    }
    for bad in [
        TIMING.replace("transition: release", "transition: attack"),
        TIMING.replace("repetition: 1", "repetition: 2"),
        TIMING.replace("target: 40", "channel: mono, target: 40"),
    ] {
        let Err(e) = Suite::parse(&bad, Path::new("."), None) else {
            panic!("{bad}")
        };
        assert!(e.message.contains("expect_transitions["), "{}", e.message);
    }
}

#[test]
fn step_limits_are_inclusive_and_signed() {
    let doc = document(parse(STEP).simulate(|plan| Ok(synthetic(plan, 0.5))), 1);
    let checks = &doc["results"][0]["assertions"];
    assert_eq!(checks[0]["actual"], -0.25);
    assert_eq!(checks[3]["metric"], "change");
    assert_eq!(checks[3]["channel"], "right");
    assert_eq!(checks[3]["status"], "fail");
    assert_eq!(checks[3]["signed_error"], 0.25);
    assert_eq!(checks[6]["metric"], "settling_frames");
    assert_eq!(checks[6]["actual"], 0.0);
    assert_eq!(checks[6]["status"], "pass");
}

const SECOND: &str = r#"version: 1
plugin: unused.vst3
tests:
  - id: second-attack
    settle_ms: 0
    measure_ms: 750
    signal: {type: envelope, frequency_hz: 1000, low_dbfs_peak: -36, high_dbfs_peak: -12, repetitions: 2, burst: false, window_frames: 48}
    analyze: [envelope]
    expect_transitions:
      - repetition: 2
        transition: attack
        duration_ms: {channel: right, target: 40, tolerance: 1}
"#;

#[test]
fn exactly_one_channel_and_repetition_supply_the_timing_not_a_neighbor() {
    // The truncated 450 ms ramp moves just 0.089 dB over the last five
    // windows. Treating that as settled would pass the 40 ± 1 ms check.
    for (ramp_ms, segment_ms, exit) in [(50, 150, 0), (100, 150, 1), (300, 150, 2), (450, 53, 2)] {
        let mut calls = 0;
        let yaml = SECOND.replace("750", &(5 * segment_ms).to_string());
        let report = parse(&yaml).simulate(|plan| {
            calls += 1;
            Ok(synthetic_with(plan, |output| {
                let frames = 48 * segment_ms;
                for (i, sample) in output[1][3 * frames..4 * frames].iter_mut().enumerate() {
                    let progress = (i as f64 / f64::from(ramp_ms * 48)).min(1.0);
                    *sample *= 10.0_f32.powf(-0.5 * progress as f32);
                }
            }))
        });
        assert_eq!(calls, 1);
        let mut doc = document(report, exit);
        let checks = &doc["results"][0]["assertions"];
        assert_eq!(checks.as_array().unwrap().len(), 1);
        let check = &checks[0];
        assert_eq!(check["repetition"], 2);
        assert_eq!(check["transition"], "attack");
        assert_eq!(check["channel"], "right");
        if exit == 2 {
            assert_eq!(check["status"], "unavailable");
            assert!(check["actual"].is_null());
            let right = &doc["results"][0]["observation"]["envelope"]["outputs"][1];
            assert_eq!(right["transitions"][2]["unavailable"], "unstable_plateau");
        } else {
            let expected = f64::from(ramp_ms) * 0.8;
            assert!((check["actual"].as_f64().unwrap() - expected).abs() <= 1.0);
        }
        doc["results"][0]["assertions"][0]
            .as_object_mut()
            .unwrap()
            .remove("transition");
        assert!(!REPORT.is_valid(&doc));
    }
}

#[test]
fn release_overshoot_exactly_at_the_limit_passes() {
    let yaml = SECOND
        .replace("transition: attack", "transition: release")
        .replace(
            "duration_ms: {channel: right, target: 40, tolerance: 1}",
            "overshoot_db: {channel: right, max: 0}",
        );
    let report = parse(&yaml).simulate(|plan| {
        Ok(synthetic_with(plan, |output| {
            // Release from half gain over 100 ms. Every output magnitude is
            // at most the input magnitude and the final gain is exactly 0 dB.
            for (i, sample) in output[1][450 * 48..700 * 48].iter_mut().enumerate() {
                let elapsed = i.saturating_sub(150 * 48);
                *sample *= 0.5 + 0.5 * elapsed as f32 / 4800.;
            }
        }))
    });
    let doc = document(report, 0);
    let check = &doc["results"][0]["assertions"][0];
    assert_eq!(check["status"], "pass");
    assert_eq!(check["actual"], 0.0);
    assert_eq!(check["signed_error"], 0.0);
}

#[test]
fn rejected_render_never_passes_a_timing_check() {
    let doc = document(
        parse(SECOND).simulate(|_| Err(Diagnostic::invalid("no_host", "unavailable"))),
        2,
    );
    assert_eq!(doc["results"][0]["assertions"][0]["status"], "not_run");
}
