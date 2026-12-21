use super::*;

const EXAMPLE: &str = include_str!("../../../examples/delay.yaml");
const ROUTE: &str = "version: 1
plugin: Delay.vst3
tests:
  - id: paths
    probe: delay
    expect_delay:
      alternating: { target: 1, tolerance: 0 }
      delay_spacing_frames: { channel: right, min: 300, max: 300 }
      high_db_per_repeat: { channel: left, max: -6 }
";

#[test]
fn validate_delay_selectors_and_examples_before_rendering() {
    let schema = jsonschema::validator_for(&serde_json::from_str(SUITE_SCHEMA).unwrap()).unwrap();
    for source in [ROUTE, EXAMPLE] {
        schema
            .validate(&yaml_serde::from_str(source).unwrap())
            .unwrap();
        assert_eq!(parse(source).cases.len(), 1);
    }
    for bad in [
        EXAMPLE.replace("stereo\n", "mono\n"),
        EXAMPLE.replace("threshold: 0.00001", "threshold: 0"),
        ROUTE.replace("channel: right", "channel: mono"),
        ROUTE.replace("expect_delay:", "expect:"),
        ROUTE.replace("probe: delay", "probe: silence"),
        ROUTE.replace("alternating:", "repeat_gain:"),
    ] {
        assert!(
            !schema.is_valid(&yaml_serde::from_str(&bad).unwrap()),
            "{bad}"
        );
        assert!(Suite::parse(&bad, Path::new(""), None).is_err(), "{bad}");
    }
}

fn flat(plan: Plan, alternating: bool, null_high: bool) -> Render {
    let Probe::Delay { input, .. } = plan.probe else {
        unreachable!()
    };
    let start = plan.measurement.start;
    Ok(synthetic_with(plan, |y| {
        for (i, value) in [0.25, 0.125, 0.0625].into_iter().enumerate() {
            let channel = input as usize ^ if alternating { i % 2 } else { 0 };
            let onset = start + 300 * (i + 1);
            let width = if null_high { 4 } else { 1 };
            y[channel][onset..onset + width].fill(value);
        }
    }))
}

#[test]
fn routing_counts_need_resolved_evidence_not_a_feedback_fit_or_preview() {
    let source = "version: 1
plugin: Delay.vst3
tests:
  - id: route
    probe: delay
    measure_ms: 100
    threshold: 0.001
    preview_thresholds: [0.00001]
    expect_delay:
      same_returns: {target: 1, tolerance: 0}
      cross_returns: {target: 0, tolerance: 0}
";
    for (level, exit) in [(0.5, 0), (0., 1), (0.002, 2)] {
        let report = parse(source).simulate(|plan| {
            let Probe::Delay { input, .. } = plan.probe else {
                unreachable!()
            };
            let start = plan.measurement.start;
            Ok(synthetic_with(plan, |y| {
                y[input as usize][start + 200] = level;
                y[1 - input as usize][start + 320] = 0.0005;
            }))
        });
        let doc = document(report, exit);
        let side = &doc["results"][0]["captures"][0];
        assert_eq!(
            side["observation"]["delay"]["details"]["previews"][0]["outputs"][1]["returns"],
            1
        );
        assert!(side["observation"]["delay"]["fit"].is_null());
    }
}

#[test]
fn two_renders_per_case_and_no_passing_band_without_evidence() {
    for (alternating, null_high, exit) in [(true, false, 0), (false, false, 1), (true, true, 2)] {
        let mut renders = 0;
        let report = parse(ROUTE).simulate(|plan| {
            renders += 1;
            flat(plan, alternating, null_high)
        });
        assert_eq!(renders, 2);
        let mut doc = document(report, exit);
        let pair = &doc["results"][0]["captures"];
        for (i, side) in ["left", "right"].into_iter().enumerate() {
            assert_eq!(pair[i]["observation"]["probe"]["input"], side);
            let checks = pair[i]["assertions"].as_array().unwrap();
            assert_eq!(checks.len(), 2);
            assert!(checks.iter().all(|c| c["channel"] == side));
            assert_eq!(checks[0]["actual"], f64::from(alternating));
        }
        assert_eq!(pair[1]["assertions"][1]["actual"], 300.);
        if null_high {
            assert_eq!(pair[0]["assertions"][1]["status"], "unavailable");
            assert!(pair[0]["assertions"][1]["actual"].is_null());
        } else {
            doc["results"][0]["captures"][0]["observation"]["delay"]["fit"]["high_db_per_repeat"] =
                Value::Null;
            assert!(!REPORT.is_valid(&doc));
        }
    }
}

#[test]
fn unavailable_capture_outranks_a_failed_route_in_the_report_and_schema() {
    for missing in [0, 1] {
        let report = parse(ROUTE).simulate(|plan| {
            let Probe::Delay { input, .. } = plan.probe else {
                unreachable!()
            };
            if input as usize == missing {
                Ok(synthetic_with(plan, |_| {}))
            } else {
                flat(plan, false, false)
            }
        });
        let mut doc = document(report, 2);
        let case = &mut doc["results"][0];
        assert_eq!(case["captures"][missing]["status"], "unavailable");
        assert_eq!(case["captures"][1 - missing]["status"], "fail");
        case["status"] = json!("fail");
        doc["exit_code"] = json!(1);
        assert!(!REPORT.is_valid(&doc));
    }
}

#[test]
fn rejected_render_keeps_observations_but_not_the_fit() {
    let report = parse(ROUTE).simulate(|plan| {
        let (mut report, audio) = flat(plan, true, false)?;
        report.rejection = Some(Diagnostic::invalid("readback_mismatch", "control drift"));
        Ok((report, audio))
    });
    let doc = document(report, 2);
    let capture = &doc["results"][0]["captures"][0];
    let delay = &capture["observation"]["delay"];
    assert_eq!(delay["returns"].as_array().unwrap().len(), 3);
    assert!(delay["returns"][1]["high_change_db"].is_number());
    assert!(delay["fit"].is_null());
    assert_eq!(delay["unavailable"], "rejected_capture");
    assert_eq!(capture["assertions"][0]["status"], "not_run");
}

#[test]
fn cross_output_audio_faults_and_changed_second_instance_cannot_pass() {
    let invalid = parse(ROUTE).simulate(|plan| {
        let start = plan.measurement.start;
        Ok(synthetic_with(plan, |y| {
            y[1][0] = f32::NAN;
            y[0][start + 300] = 0.25;
            y[0][start + 900] = 0.0625;
        }))
    });
    let mut doc = document(invalid, 1);
    assert_eq!(
        doc["results"][0]["captures"][0]["assertions"][0]["status"],
        "invalid_audio"
    );
    doc["results"][0]["captures"][0]["observation"]["delay"]["returns"][1]["low_change_db"] =
        json!(-12.04);
    assert!(!REPORT.is_valid(&doc));

    let mut attempt = 0;
    let changed = parse(ROUTE).simulate(|plan| {
        attempt += 1;
        let (mut report, audio) = flat(plan, true, false)?;
        if attempt == 2 {
            report.plugin.binary_sha256 = "b".repeat(64);
        }
        Ok((report, audio))
    });
    let doc = document(changed, 2);
    let second = &doc["results"][0]["captures"][1];
    assert_eq!(second["observation"]["error"]["kind"], "plugin_changed");
    assert_eq!(second["assertions"][0]["status"], "not_run");
    assert!(second["observation"]["delay"]["fit"].is_null());
    let mut bad = doc.clone();
    bad["results"][0]["captures"][1]["observation"]["delay"] =
        doc["results"][0]["captures"][0]["observation"]["delay"].clone();
    assert!(!REPORT.is_valid(&bad));
    let failed = parse(ROUTE).simulate(|_| {
        Err(Diagnostic {
            kind: "helper_crashed",
            message: "failed".into(),
            exit: 3,
        })
    });
    let doc = document(failed, 3);
    assert_eq!(doc["results"][0]["captures"].as_array().unwrap().len(), 1);
}
