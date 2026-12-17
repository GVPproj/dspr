use super::*;

const CUBIC: &str = include_str!("../../../examples/distortion.yaml");

#[test]
fn distortion_selectors_require_exact_drive_order_and_units_before_render() {
    let schema = jsonschema::validator_for(&serde_json::from_str(SUITE_SCHEMA).unwrap()).unwrap();
    schema
        .validate(&yaml_serde::from_str(CUBIC).unwrap())
        .unwrap();
    for bad in [
        CUBIC.replace("        order: 3\n", ""),
        CUBIC.replace("order: 3", "order: 1"),
        CUBIC.replace("harmonic_dbc:", "harmonic_db:"),
        CUBIC.replace("thd_percent:", "order: 2\n        thd_percent:"),
        CUBIC.replace(
            "thd_percent:",
            "thdn_percent: {min: 0}\n        thd_percent:",
        ),
        CUBIC.replace("    frequency_hz: 1000\n", ""),
        CUBIC.replace("    band_to_hz: 20000\n", ""),
        CUBIC.replace("max: 5.42", "max: 5.42, tolerance: 0.1"),
    ] {
        assert!(
            !schema.is_valid(&yaml_serde::from_str(&bad).unwrap()),
            "{bad}"
        );
        assert!(Suite::parse(&bad, Path::new("."), None).is_err(), "{bad}");
    }
    for bad in [
        CUBIC.replace("level_dbfs_peak: -6.0206", "level_dbfs_peak: -6.0206001"),
        CUBIC.replace("[-18,", "[-12.0412,"),
        CUBIC.replace("order: 3", "order: 6"),
        CUBIC.replace("band_to_hz: 20000", "band_to_hz: 2999"),
        CUBIC.replace("band_from_hz: 20", "band_from_hz: 1100"),
        CUBIC.replace("max: 5.42", "max: 5.42, min: 6"),
        CUBIC.replace("thd_percent:", "thdn_percent:"),
        CUBIC.replace("harmonic_dbc:", "harmonic_dbfs_peak:"),
    ] {
        assert!(Suite::parse(&bad, Path::new("."), None).is_err(), "{bad}");
    }
}

#[test]
fn score_each_channel_and_order_once_per_drive() {
    for (right, exit) in [(1., 0), (2., 1)] {
        let mut renders = 0;
        let report = parse(CUBIC).simulate(|plan| {
            renders += 1;
            Ok(synthetic_with(plan, |channels| {
                for (samples, k) in channels.iter_mut().zip([1., right]) {
                    for x in samples {
                        *x += k * x.powi(3);
                    }
                }
            }))
        });
        assert_eq!(renders, 3);
        let mut doc = document(report, exit);
        let case = &doc["results"][0];
        assert!(case["worst_error"].is_null());
        assert_eq!(case["points"][0]["assertions"], json!([]));
        let loud = &case["points"][2];
        assert_eq!(loud["level_dbfs_peak"], -6.0206);
        let checks = loud["assertions"].as_array().unwrap();
        assert_eq!(checks.len(), 8);
        for pair in checks.chunks_exact(2) {
            assert_eq!(pair[0]["status"], "pass");
            assert_eq!(pair[1]["status"], if exit == 0 { "pass" } else { "fail" });
        }
        assert_eq!(checks[3]["metric"], "harmonic_dbc");
        assert_eq!(checks[3]["channel"], "right");
        assert_eq!(checks[3]["order"], 3);
        assert_eq!(
            checks[3]["actual"],
            loud["observation"]["distortion"][1]["harmonics"][1]["dbc"]
        );
        doc["results"][0]["points"][2]["assertions"][3]
            .as_object_mut()
            .unwrap()
            .remove("order");
        assert!(!REPORT.is_valid(&doc));
    }
}

#[test]
fn neither_unresolved_lines_nor_a_missing_reference_can_pass() {
    for only_third in [false, true] {
        let doc = document(
            parse(CUBIC).simulate(|plan| {
                Ok(synthetic_with(plan, |channels| {
                    if only_third {
                        for samples in channels {
                            for (i, x) in samples.iter_mut().enumerate() {
                                *x = (0.03125 * (std::f64::consts::TAU * i as f64 / 16.).sin())
                                    as f32;
                            }
                        }
                    }
                }))
            }),
            2,
        );
        let point = &doc["results"][0]["points"][2];
        let h3 = &point["observation"]["distortion"][0]["harmonics"][1];
        assert_eq!(h3["dbfs_peak"].is_number(), only_third);
        for check in point["assertions"].as_array().unwrap() {
            assert_eq!(check["status"], "unavailable");
            assert!(check["actual"].is_null());
        }
    }
}
