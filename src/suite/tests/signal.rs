use super::*;

const IMPULSE: &str = include_str!("../../../examples/impulse.yaml");

#[test]
fn analyzer_reference_matches_accepted_suite_keys_and_signals() {
    use clap::ValueEnum;
    let schema = jsonschema::validator_for(&serde_json::from_str(SUITE_SCHEMA).unwrap()).unwrap();
    let mut signals = vec![
        json!({"type":"silence"}),
        json!({"type":"tone","frequency_hz":1000,"level_dbfs_peak":-18}),
    ];
    for source in [
        IMPULSE,
        include_str!("../../../examples/modulation.yaml"),
        include_str!("../../../examples/chorus.yaml"),
        include_str!("../../../examples/step.yaml"),
        include_str!("../../../examples/steps.yaml"),
        include_str!("../../../examples/timing.yaml"),
        include_str!("../../../examples/noise.yaml"),
    ] {
        let suite: Value = yaml_serde::from_str(source).unwrap();
        signals.push(suite["tests"].as_array().unwrap().last().unwrap()["signal"].clone());
    }
    for analyzer in probe::Analyzer::value_variants() {
        let required = json!(analyzer.required_signal());
        let (section, keys) = analyzer.assertions();
        assert!(!keys.is_empty());
        for signal in &signals {
            let mut case = json!({"id":"example", "signal":signal, "analyze":[analyzer]});
            if section == "expect_bins" {
                case["fft"] = json!({"fft_length":4800, "window":"hann", "overlap_frames":0});
                case[section] = json!([{"frequency_hz":1000}]);
            } else if section == "expect_steps" {
                case[section] = json!([{"step":1}]);
            } else if section == "expect_transitions" {
                case[section] = json!([{"repetition":1, "transition":"attack"}]);
            }
            if *analyzer == probe::Analyzer::Trajectory {
                case["trajectory"] = json!({"input":"left","output":"left"});
            }
            let checks = if section == "expect" {
                &mut case[section]
            } else {
                &mut case[section][0]
            };
            for key in &keys {
                checks[*key] = json!({"max":1});
                if *analyzer == probe::Analyzer::Trajectory {
                    checks[*key]["channel"] = json!("left");
                }
            }
            let suite = json!({"version":1,"plugin":"unused.vst3","tests":[case]});
            let allowed = required.is_null() || required == signal["type"];
            assert_eq!(schema.is_valid(&suite), allowed, "{suite}");
            assert_eq!(
                Suite::parse(&suite.to_string(), Path::new("."), None).is_ok(),
                allowed,
                "{suite}"
            );
        }
    }
}

#[test]
fn trajectory_ratio_requires_a_covered_ramp_on_the_selected_output() {
    // A fixed, undeclared 37-frame lag gives slope zero, ratio one.
    let source = "version: 1
plugin: delay.vst3
tests:
  - id: ratio
    settle_ms: 5
    measure_ms: 80
    signal: {type: noise, color: white, seed: 42, from_hz: 20, to_hz: 23040, level_dbfs_rms: -18}
    analyze: [trajectory]
    trajectory: {input: left, output: right, window_frames: 512, hop_frames: 256, max_lag_frames: 96}
    expect:
      trajectory_ratio: {channel: right, target: 1, tolerance: 0.0001}
";
    for (target, exit) in [(1., 0), (1.01, 1), (1., 2)] {
        let suite = parse(&source.replace("target: 1", &format!("target: {target}")));
        let report = suite.simulate(|plan| {
            let end = plan.measurement.end;
            Ok(synthetic_with(plan, |y| {
                let [x, output] = y else { unreachable!() };
                output[37..].copy_from_slice(&x[..end - 37]);
                if exit == 2 {
                    output[end - 1024..].fill(0.);
                }
            }))
        });
        let mut doc = document(report, exit);
        let result = &mut doc["results"][0];
        let trace = &result["observation"]["trajectory"];
        assert_eq!(trace["ramps"].as_array().unwrap().len(), 1);
        let check = &mut result["assertions"][0];
        assert_eq!(check["actual"].is_null(), exit == 2);
        if exit == 0 {
            check["channel"] = json!("left");
            assert!(
                !REPORT.is_valid(&doc),
                "a right-output fit cannot support a left assertion"
            );
        }
    }
}

#[test]
fn routing_example_requires_usable_rows_on_the_scored_output() {
    let source = include_str!("../../../examples/routing.yaml");
    let report = parse(source).simulate(|plan| {
        Ok(synthetic_with(plan, |y| {
            for i in (0..y[1].len() - 100).rev() {
                let v = y[1][i];
                if v != 0. {
                    y[1][i] = v * 0.5;
                    y[1][i + 100] = v * 0.5;
                }
            }
        }))
    });
    let doc = document(report, 0);
    for (field, value) in [("ok", 0), ("delayed_unresolved", 1)] {
        let mut forged = doc.clone();
        forged["results"][0]["observation"]["motion"]["outputs"][1]["coverage"][field] =
            json!(value);
        assert!(!REPORT.is_valid(&forged), "{field}");
    }
}

#[test]
fn isolated_motion_scores_signed_prompts_and_presence_only_on_complete_evidence() {
    let source = "version: 1
plugin: Chorus.vst3
tests:
  - id: signed
    measure_ms: 130
    signal: {type: motion, input: right, window_frames: 2048, level_dbfs_peak: -12}
    analyze: [motion]
    expect:
      motion_prompt_gain: {channel: left, target: -0.5, tolerance: 0}
      motion_return_fraction: {channel: left, min: 1}
";
    for (sign, exit) in [(-0.5, 0), (0.5, 1), (0., 2)] {
        let report = parse(source).simulate(|plan| {
            Ok(synthetic_with(plan, |y| {
                for i in 0..y[1].len() {
                    if y[1][i] != 0. {
                        y[0][i] = sign * y[1][i];
                        y[0][i + 100] = y[1][i];
                        if sign == 0. {
                            y[0][i + 110] = y[1][i];
                        }
                    }
                }
            }))
        });
        let doc = document(report, exit);
        let checks = &doc["results"][0]["assertions"];
        assert_eq!(checks[0]["actual"], sign);
        if exit == 2 {
            assert!(checks[1]["actual"].is_null());
        }
    }
}

#[test]
fn motion_requires_one_supported_cycle_per_selected_output() {
    for yaml in [
        include_str!("../../../examples/chorus.yaml"),
        include_str!("../../../examples/phaser.yaml"),
    ] {
        let mut calls = 0;
        let report = parse(yaml).simulate(|plan| {
            calls += 1;
            // A flat, fixed path and a silent output are both finite, neither has a cycle.
            Ok(synthetic(plan, 0.))
        });
        assert_eq!(calls, 1);
        let doc = document(report, 2);
        let checks = doc["results"][0]["assertions"].as_array().unwrap();
        for check in checks {
            assert_eq!(check["status"], "unavailable");
            assert!(check["actual"].is_null() && check["signed_error"].is_null());
        }
    }
}

#[test]
fn motion_scorer_uses_one_complete_return_not_another_channels_fit() {
    let yaml = include_str!("../../../examples/chorus.yaml");
    for multiple in [false, true] {
        let report = parse(yaml).simulate(|plan| {
            Ok(synthetic_with(plan, |channels| {
                for (side, y) in channels.iter_mut().enumerate() {
                    let pulses: Vec<_> = y
                        .iter()
                        .enumerate()
                        .filter_map(|(i, &v)| (v != 0.).then_some((i, v)))
                        .collect();
                    for (k, (i, v)) in pulses.into_iter().enumerate() {
                        let lfo = (std::f64::consts::PI * i as f64 / 48000.).sin();
                        if side == 1 && !multiple && k == 0 {
                            continue;
                        }
                        y[i + (576. + 144. * lfo).round() as usize] = v;
                        if side == 1 && multiple {
                            y[i + (1000. + 100. * lfo).round() as usize] = v;
                        }
                    }
                }
            }))
        });
        let doc = document(report, 2);
        let case = &doc["results"][0];
        let right = &case["observation"]["motion"]["outputs"][1]["delays"];
        assert_eq!(
            right.as_array().unwrap().len(),
            if multiple { 2 } else { 1 }
        );
        assert_eq!(right[0]["complete"], multiple);
        for check in case["assertions"].as_array().unwrap() {
            if check["channel"] == "right" {
                assert_eq!(check["status"], "unavailable");
                assert!(check["actual"].is_null());
            } else {
                assert_eq!(check["status"], "pass");
            }
        }
    }
}

#[test]
fn tremolo_assertions_and_plot_share_one_render_and_require_a_stable_cycle() {
    let yaml = include_str!("../../../examples/modulation.yaml");
    for (hz, depth, exit) in [(0.5, 0.5, 0), (0.52, 0.5, 1), (0.5, 0.45, 1), (0.5, 0.0, 2)] {
        let dir = tempfile::tempdir().unwrap();
        let mut calls = 0;
        let report = parse(yaml).execute(
            |_, _, plan, _| {
                calls += 1;
                Ok(synthetic_with(plan, |channels| {
                    for y in channels {
                        for (i, v) in y.iter_mut().enumerate() {
                            let phase = std::f64::consts::TAU * hz * i as f64 / 48000.;
                            *v *= (0.5 * (1. + depth * phase.sin())) as f32;
                        }
                    }
                }))
            },
            &mut Artifacts::new(dir.path().into()),
        );
        assert_eq!(calls, 1);
        let doc = document(report, exit);
        let assertions = doc["results"][0]["assertions"].as_array().unwrap();
        assert_eq!(assertions.len(), 4);
        for check in assertions {
            if exit == 2 {
                assert!(check["actual"].is_null());
                assert_eq!(check["status"], "unavailable");
            } else {
                let target = if check["metric"] == "amplitude_rate_hz" {
                    hz
                } else {
                    100. * depth
                };
                assert!((check["actual"].as_f64().unwrap() - target).abs() < 0.001);
            }
        }
        assert!(dir.path().join("case-1-modulation.svg").is_file());
    }
}

#[test]
fn one_impulse_drives_timing_assertions_and_the_plot_even_when_a_channel_is_silent() {
    let dir = tempfile::tempdir().unwrap();
    let mut artifacts = Artifacts::new(dir.path().into());
    let mut calls = 0;
    let report = parse(IMPULSE).execute(
        |_, _, plan, _| {
            calls += 1;
            Ok(synthetic(plan, 0.0))
        },
        &mut artifacts,
    );
    assert_eq!(calls, 1);
    let doc = document(report, 2);
    let case = &doc["results"][0];
    let checks = case["assertions"].as_array().unwrap();
    assert_eq!(checks.len(), 4);
    assert_eq!(checks[0]["actual"], 0.0);
    assert_eq!(checks[2]["actual"], 1.0);
    for check in [&checks[1], &checks[3]] {
        assert_eq!(check["channel"], "right");
        assert_eq!(check["status"], "unavailable");
        assert!(check["actual"].is_null());
    }
    let svg = std::fs::read_to_string(dir.path().join("case-1-impulse.svg")).unwrap();
    assert!(svg.contains("tail complete: 1 frame"));
    assert!(svg.contains("No detection"));
}

#[test]
fn repeat_assertions_and_signed_plot_share_one_render_and_require_channel_evidence() {
    let source = include_str!("../../../examples/echo.yaml");
    let schema = jsonschema::validator_for(&serde_json::from_str(SUITE_SCHEMA).unwrap()).unwrap();
    schema
        .validate(&yaml_serde::from_str(source).unwrap())
        .unwrap();
    let wrong = source.replace("[impulse]", "[peak]");
    assert!(!schema.is_valid(&yaml_serde::from_str(&wrong).unwrap()));
    assert!(Suite::parse(&wrong, Path::new("."), None).is_err());
    for layout in ["mono", "stereo"] {
        let yaml = format!("layout: {layout}\n{source}");
        let dir = tempfile::tempdir().unwrap();
        let mut calls = 0;
        let report = parse(&yaml).execute(
            |_, _, plan, _| {
                calls += 1;
                Ok(synthetic_with(plan, |channels| {
                    for y in channels {
                        y[512] = -0.4; // prompt ringing is not a delayed return
                        for (i, amplitude) in [-0.25, -0.15, -0.09, -0.054, -0.0324, -0.01944]
                            .into_iter()
                            .enumerate()
                        {
                            y[511 + (i + 1) * 12000] = amplitude;
                        }
                    }
                }))
            },
            &mut Artifacts::new(dir.path().into()),
        );
        assert_eq!(calls, 1);
        let doc = document(report, 0);
        let channels = if layout == "mono" { 1 } else { 2 };
        let svg = std::fs::read_to_string(dir.path().join("case-1-impulse.svg")).unwrap();
        roxmltree::Document::parse(&svg).unwrap();
        assert_eq!(svg.matches("class=\"tap\"").count(), 7 * channels);
        assert_eq!(svg.matches("class=\"decay-fit\"").count(), channels);
        assert_eq!(svg.matches("class=\"return-db\"").count(), 6 * channels);
        assert!(svg.contains("M241.2906 80V120.00")); // negative first return
        let dry = document(parse(&yaml).simulate(|plan| Ok(synthetic(plan, 1.0))), 2);
        for check in dry["results"][0]["assertions"].as_array().unwrap() {
            assert_eq!(check["status"], "unavailable");
            assert!(check["actual"].is_null());
        }
        let mut legacy = doc.clone();
        strip_tap_fields(&mut legacy);
        assert!(!REPORT.is_valid(&legacy), "scored a fit without tap data");
        for i in 0..channels {
            let path = format!("/results/0/observation/impulse/outputs/{i}/echoes");
            let one = &doc.pointer(&path).unwrap()["events"][1];
            for (field, value) in [
                ("", dry.pointer(&path).unwrap().clone()),
                ("/events", json!([one, one, one])),
                ("/fit/observations", json!(2)),
                ("/fit/max_error_db", json!(0.26)),
                ("/events/1/ambiguous", json!(true)),
                ("/fit/repeat_gain", Value::Null),
            ] {
                let mut bad = doc.clone();
                *bad.pointer_mut(&format!("{path}{field}")).unwrap() = value;
                assert!(!REPORT.is_valid(&bad), "accepted {path}{field}");
            }
        }
    }
}

fn strip_tap_fields(doc: &mut Value) {
    let capture = &mut doc["results"][0]["observation"]["impulse"];
    capture
        .as_object_mut()
        .unwrap()
        .remove("tap_separation_frames");
    for output in capture["outputs"].as_array_mut().unwrap() {
        output.as_object_mut().unwrap().remove("echoes");
    }
}

#[test]
fn v1_readers_accept_legacy_impulses_but_not_partial_tap_data() {
    let mut doc = document(parse(IMPULSE).simulate(|plan| Ok(synthetic(plan, 1.0))), 0);
    let capture = &mut doc["results"][0]["observation"]["impulse"];
    capture["outputs"][0]
        .as_object_mut()
        .unwrap()
        .remove("echoes");
    assert!(!REPORT.is_valid(&doc));
    strip_tap_fields(&mut doc);
    assert!(REPORT.is_valid(&doc));
}

#[test]
fn a_quiet_hold_between_returns_cannot_establish_a_tail_upper_bound() {
    for (rule, exit) in [
        ("max: 25000", 2),
        ("target: 24001, tolerance: 0", 2),
        ("min: 25000", 2),
        ("min: 24001", 0),
        ("max: 24000", 1),
    ] {
        let source = IMPULSE
            .replace("measure_ms: 12", "measure_ms: 600")
            .replace("max: 1", rule);
        let report = parse(&source).simulate(|plan| {
            Ok(synthetic_with(plan, |channels| {
                for y in channels {
                    y[511 + 12000] = 0.25;
                    y[511 + 24000] = 0.15;
                }
            }))
        });
        let doc = document(report, exit);
        let case = &doc["results"][0];
        let left = &case["observation"]["impulse"]["outputs"][0];
        assert_eq!(left["tail"]["duration_frames"], 24001);
        assert_eq!(left["echoes"]["capture_limited"], true);
        let check = &case["assertions"][2];
        if exit == 2 {
            assert_eq!(check["status"], "unavailable");
            assert!(check["actual"].is_null());
        } else {
            assert_eq!(check["actual"], 24001.0);
        }
        if exit == 0 {
            // A valid minimum-only pass is not evidence for a maximum.
            for i in [2, 3] {
                let mut bad = doc.clone();
                bad["results"][0]["assertions"][i]["expected"] = json!({"max": 25000});
                assert!(!REPORT.is_valid(&bad));
            }
        }
    }
}

#[test]
fn lower_bound_cannot_pass_an_exact_or_maximum_tail_duration() {
    // The impulse is the last active sample, but 64/65 quiet frames cannot confirm it.
    let short = IMPULSE.replace("hold_frames: 16", "hold_frames: 65");
    for limit in ["max: 1", "target: 1, tolerance: 0"] {
        let source = short.replace("max: 1", limit);
        let report = parse(&source).simulate(|plan| Ok(synthetic(plan, 1.0)));
        let doc = document(report, 2);
        let case = &doc["results"][0];
        for check in &case["assertions"].as_array().unwrap()[2..] {
            assert_eq!(check["status"], "unavailable");
            assert!(check["actual"].is_null());
        }
        let tail = &case["observation"]["impulse"]["outputs"][0]["tail"];
        assert_eq!(tail["lower_bound_frames"], 1);
        assert!(tail.get("duration_frames").is_none());
        let mut bad = doc.clone();
        bad["results"][0]["observation"]["impulse"]["outputs"][0]["tail"]["duration_frames"] =
            json!(1);
        assert!(!REPORT.is_valid(&bad));
    }
}

#[test]
fn scored_timing_checks_require_evidence_on_the_same_channel() {
    for layout in ["mono", "stereo"] {
        let source = format!("layout: {layout}\n{IMPULSE}");
        let complete = document(parse(&source).simulate(|plan| Ok(synthetic(plan, 1.0))), 0);
        let short = source.replace("hold_frames: 16", "hold_frames: 65");
        let truncated = document(parse(&short).simulate(|plan| Ok(synthetic(plan, 1.0))), 2);
        let outputs = &truncated["results"][0]["observation"]["impulse"]["outputs"];
        for (i, output) in outputs.as_array().unwrap().iter().enumerate() {
            let mut bad = complete.clone();
            bad["results"][0]["observation"]["impulse"]["outputs"][i] = output.clone();
            assert!(
                !REPORT.is_valid(&bad),
                "accepted truncated {}",
                output["channel"]
            );

            // Only delay is scored in the short capture. Remove its arrival too.
            let mut missing = truncated.clone();
            missing["results"][0]["observation"]["impulse"]["outputs"][i] = json!({
                "channel": output["channel"], "status": "below_threshold",
                "arrival": null, "peak": null, "tail": null, "echoes": null
            });
            assert!(
                !REPORT.is_valid(&missing),
                "accepted missing {}",
                output["channel"]
            );
        }
    }
}

#[test]
fn impulse_amplitude_must_be_in_range_and_nonzero_as_a_sample() {
    for amplitude in ["1.00000001", "-1.00000001", "1e-50"] {
        let yaml = IMPULSE.replace("amplitude: 0.5", &format!("amplitude: {amplitude}"));
        let Err(error) = Suite::parse(&yaml, Path::new("."), None) else {
            panic!("accepted impulse amplitude {amplitude}");
        };
        assert_eq!(error.kind, "invalid_level");
        assert!(error.message.contains("amplitude"), "{}", error.message);
    }
}

#[test]
fn timing_checks_require_the_impulse_signal_and_analyzer() {
    let schema = jsonschema::validator_for(&serde_json::from_str(SUITE_SCHEMA).unwrap()).unwrap();
    schema
        .validate(&yaml_serde::from_str(IMPULSE).unwrap())
        .unwrap();
    let signal = IMPULSE.lines().find(|l| l.contains("signal:")).unwrap();
    for bad in [
        IMPULSE.replace("[impulse]", "[peak]"),
        IMPULSE.replace(signal, "    signal: {type: silence}"),
        IMPULSE.replace("hold_frames: 16", "hold_frames: 0"),
        IMPULSE.replace("threshold: 0.001", "threshold: -0.1"),
        IMPULSE.replace("offset_frames: 511", "at: 511"),
        GAIN.replace("gain_db:", "tail_duration_frames:"),
    ] {
        assert!(
            !schema.is_valid(&yaml_serde::from_str(&bad).unwrap()),
            "{bad}"
        );
        assert!(Suite::parse(&bad, Path::new("."), None).is_err(), "{bad}");
    }
}

// A cropped FFT deliberately makes the selected bin number (100) different
// from the array index (5). The fixture below is exact unity on the left.
const SIGNAL: &str = r#"version: 1
plugin: not-loaded.vst3
tests:
  - id: shared
    settle_ms: 0
    measure_ms: 100
    signal: {type: noise, color: pink, seed: 42, from_hz: 20, to_hz: 20000, level_dbfs_rms: -18}
    analyze: [rms, peak, dc, response]
    fft: {fft_length: 480, window: hann, overlap_frames: 240, band_from_hz: 9500, band_to_hz: 10500}
    expect: {rms_dbfs: {max: -17}, peak: {max: 1}, dc_offset: {max: 0.001}}
    expect_bins:
      - frequency_hz: 10000
        response_gain_db: {min: 0}
        coherence: {min: 0.99}
"#;

#[test]
fn one_render_drives_levels_exact_response_verdict_svg_and_failure_wavs() {
    let dir = tempfile::tempdir().unwrap();
    let mut artifacts = Artifacts::new(dir.path().into());
    let mut calls = 0;
    let report = parse(SIGNAL).execute(
        |_, _, plan, _| {
            calls += 1;
            Ok(synthetic(plan, 0.99999994))
        },
        &mut artifacts,
    );
    assert_eq!(calls, 1);
    let files = serde_json::to_value(&artifacts).unwrap();
    assert_eq!(
        files["plots"],
        json!([{"case_index":1,"svg":"case-1-spectrum.svg"}])
    );
    assert_eq!(files["audio"].as_array().unwrap().len(), 1);
    let doc = document(report, 1);
    let result = &doc["results"][0];
    let checks = result["assertions"].as_array().unwrap();
    assert_eq!(checks.len(), 10);
    assert_eq!(checks.iter().filter(|c| c["status"] == "fail").count(), 1);
    for (i, name) in ["left", "right"].iter().enumerate() {
        let check = &checks[6 + i];
        assert_eq!(check["channel"], *name);
        assert_eq!(check["metric"], "response_gain_db");
        assert_eq!(check["bin"], 100);
        assert_eq!(check["frequency_hz"], 10000.0);
        assert_eq!(check["expected"], json!({"min":0.0}));
        let bin = &result["observation"]["spectrum"]["outputs"][i]["response"][5];
        assert_eq!(check["actual"], bin["gain_db"]);
    }
    assert_eq!(checks[6]["actual"], 0.0);
    assert_eq!(checks[6]["status"], "pass");
    assert!((-0.000001..0.0).contains(&checks[7]["actual"].as_f64().unwrap()));
    assert_eq!(checks[7]["status"], "fail");
}

#[test]
fn one_segment_cannot_pass_either_response_or_coherence_checks() {
    let yaml = SIGNAL.replace("measure_ms: 100", "measure_ms: 10");
    let report = parse(&yaml).simulate(|plan| Ok(synthetic(plan, 1.0)));
    let doc = document(report, 2);
    let result = &doc["results"][0];
    assert_eq!(result["status"], "unavailable");
    for check in &result["assertions"].as_array().unwrap()[6..] {
        assert_eq!(check["status"], "unavailable");
        assert!(check["actual"].is_null());
    }
    assert_eq!(
        result["observation"]["spectrum"]["outputs"][0]["response"][5]["unavailable"],
        "too_few_segments"
    );
}

#[test]
fn invalid_signal_cases_identify_the_test_and_field_during_preflight() {
    let signal = SIGNAL.lines().find(|l| l.contains("signal:")).unwrap();
    for (old, new, path) in [
        (
            "signal:",
            "probe: tone\n    signal:",
            "either probe or signal",
        ),
        ("    analyze: [rms, peak, dc, response]", "", "analyze"),
        ("[rms, peak, dc, response]", "[]", "analyze"),
        ("rms, peak", "rms, rms, peak", "analyze[1]"),
        ("rms, peak", "peak", "expect.rms_dbfs"),
        (signal, "    signal: {type: silence}", "analyze"),
        ("window: hann", "window: hann, smooth: true", "smooth"),
        ("rms_dbfs:", "gain_db:", "expect.gain_db"),
        ("response_gain_db:", "gain_db:", "gain_db"),
        (
            "frequency_hz: 10000",
            "frequency_hz: 10000.000000001",
            "expect_bins[0].frequency_hz",
        ),
        (
            "frequency_hz: 10000",
            "frequency_hz: 11000",
            "expect_bins[0].frequency_hz",
        ),
        ("to_hz: 20000", "to_hz: 9900", "expect_bins[0].frequency_hz"),
        ("min: 0.99", "min: 1, max: 0", "expect_bins[0].coherence"),
        (
            "response_gain_db: {min: 0}",
            "response_gain_db: {min: 0}\n      - frequency_hz: 10000",
            "duplicate bin",
        ),
    ] {
        let yaml = SIGNAL.replace(old, new);
        let error = Suite::parse(&yaml, Path::new("."), None)
            .err()
            .expect("accepted invalid suite");
        assert_eq!(error.kind, "invalid_suite");
        assert!(
            error.message.contains("tests[0] shared") && error.message.contains(path),
            "{yaml}: {}",
            error.message
        );
    }
    let empty = SIGNAL.split_once("    expect:").unwrap().0;
    for checks in ["", "    expect: {}\n", "    expect_bins: []\n"] {
        assert!(Suite::parse(&format!("{empty}{checks}"), Path::new("."), None).is_err());
    }
}
