use super::*;

static COMPARE: LazyLock<Validator> =
    LazyLock::new(|| contract::validator(include_str!("../../docs/src/compare-v1.schema.json")));

fn pair(reference: &str, candidate: &str, levels: &str) -> Command {
    let fixture = |name| format!("target/fixtures/{name}/plughost-test-delay.vst3");
    let mut cmd = Command::new(DSPR);
    cmd.arg("compare")
        .arg(fixture(reference))
        .arg(fixture(candidate))
        .arg("distortion")
        .arg(format!("--levels-dbfs-peak={levels}"))
        .args(["--band-to-hz", "20000", "--max-order", "3"]);
    cmd
}

fn read(cmd: &mut Command, exit: i32) -> Value {
    let doc: Value = serde_json::from_str(&run(cmd.arg("--json"), exit)).unwrap();
    COMPARE.validate(&doc).unwrap();
    assert_eq!(doc["version"], 1);
    assert_eq!(doc["comparison"], "distortion");
    doc
}

fn close(value: &Value, expected: f64) {
    assert!(
        (value.as_f64().unwrap() - expected).abs() < 0.01,
        "{value} vs {expected}"
    );
}

#[test]
#[ignore = "requires native fixtures"]
fn self_comparison_is_zero_only_for_resolved_readings() {
    let doc = read(&mut pair("cubic", "cubic", "-6.0206"), 0);
    let point = &doc["points"][0];
    assert!(point.get("error").is_none());
    assert_eq!(
        point["reference"]["sample_sha256"],
        point["candidate"]["sample_sha256"]
    );
    for (i, name) in ["left", "right"].into_iter().enumerate() {
        let row = &point["distortion"][i];
        assert_eq!(row["channel"], name);
        let harmonics = row["harmonics"].as_array().unwrap();
        assert_eq!(harmonics.len(), 2);
        assert_eq!(harmonics[0]["order"], 2);
        assert_eq!(harmonics[0]["frequency_hz"], 2000.);
        for unit in ["dbfs_peak", "dbc"] {
            assert_eq!(
                harmonics[0][unit],
                json!({
                    "reference": null, "candidate": null, "delta": null,
                    "reference_unavailable": "harmonic_unresolved_or_below_floor",
                    "candidate_unavailable": "harmonic_unresolved_or_below_floor"
                })
            );
        }
        for reading in [
            &row["fundamental_gain_db"],
            &row["thd_percent"],
            &row["thdn_percent"],
            &harmonics[1]["dbfs_peak"],
            &harmonics[1]["dbc"],
        ] {
            assert_eq!(reading["reference"], reading["candidate"]);
            assert_eq!(reading["delta"], 0.);
            assert!(reading["reference_unavailable"].is_null());
            assert!(reading["candidate_unavailable"].is_null());
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn doubling_the_cubic_term_changes_absolute_and_relative_h3_differently() {
    let mut cmd = pair("cubic", "cubic-strong", "-6.0206,-12.0412");
    let human = run(&mut cmd, 0);
    for text in [
        "fundamental gain (dB)",
        "THD (%)",
        "THD+N (%)",
        "percentage points",
        "H3 3000 Hz",
        "dBFS peak",
        "dBc",
        "Δ +6.0206",
        "harmonic unresolved or below floor",
    ] {
        assert!(human.contains(text), "{human}");
    }
    let dir = tempfile::tempdir().unwrap();
    let doc = read(cmd.arg("--artifacts").arg(dir.path()), 0);
    let svg = std::fs::read_to_string(dir.path().join("case-1-compare-distortion.svg")).unwrap();
    roxmltree::Document::parse(&svg).unwrap();
    assert!(svg.contains("percentage points"));
    assert_eq!(doc["points"].as_array().unwrap().len(), 2);
    for (i, drive) in [-6.0206_f64, -12.0412].into_iter().enumerate() {
        let point = &doc["points"][i];
        assert_eq!(point["frequency_hz"], 1000.);
        assert_eq!(point["level_dbfs_peak"], drive);
        for side in ["reference", "candidate"] {
            assert_eq!(
                point[side]["measurement"],
                json!({"start":24000,"end":48000})
            );
        }
        // 1 kHz, 24000-frame rectangular FFT. For x + k*x^3, H3 = k*A^3/4.
        let peak = 10_f64.powf(drive / 20.);
        let db = |amplitude: f64| 20. * amplitude.log10();
        let [a, b] = [1., 2.].map(|k| {
            let h3 = k * peak.powi(3) / 4.;
            let h1 = peak + 3. * h3;
            (db(h1 / peak), 100. * h3 / h1, db(h3), db(h3 / h1))
        });
        for row in point["distortion"].as_array().unwrap() {
            let h3 = &row["harmonics"][1];
            assert_eq!(h3["order"], 3);
            assert_eq!(h3["frequency_hz"], 3000.);
            for (reading, reference, candidate) in [
                (&row["fundamental_gain_db"], a.0, b.0),
                (&row["thd_percent"], a.1, b.1),
                (&row["thdn_percent"], a.1, b.1),
                (&h3["dbfs_peak"], a.2, b.2),
                (&h3["dbc"], a.3, b.3),
            ] {
                close(&reading["reference"], reference);
                close(&reading["candidate"], candidate);
                close(&reading["delta"], candidate - reference);
            }
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn clean_reference_does_not_supply_a_zero_for_missing_ratios_or_harmonics() {
    let doc = read(&mut pair("zero", "cubic", "-6.0206"), 0);
    let row = &doc["points"][0]["distortion"][0];
    assert_eq!(
        row["thd_percent"]["reference_unavailable"],
        "no_resolved_harmonics"
    );
    assert_eq!(
        row["thdn_percent"]["reference_unavailable"],
        "residual_below_floor"
    );
    let h3 = &row["harmonics"][1];
    for reading in [
        &row["thd_percent"],
        &row["thdn_percent"],
        &h3["dbfs_peak"],
        &h3["dbc"],
    ] {
        assert!(reading["reference"].is_null());
        assert!(reading["reference_unavailable"].is_string());
        assert!(reading["candidate"].is_number());
        assert!(reading["candidate_unavailable"].is_null());
        assert!(reading["delta"].is_null());
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn missing_candidate_fundamental_preserves_the_other_side_and_next_drive() {
    // At -110 dBFS peak, only the candidate (0.25x vs 0.5x) falls below -120.
    let doc = read(
        pair("gain", "level", "-110,-6.0206").args([
            "--map",
            "Gain=25 units",
            "Level=25 units",
            "--map",
            "-",
            "normalized:Output Trim=0.5",
        ]),
        2,
    );
    let first = &doc["points"][0];
    assert_eq!(first["error"]["kind"], "unavailable_fundamental");
    assert_eq!(first["control_map"].as_array().unwrap().len(), 2);
    let gain = &first["distortion"][0]["fundamental_gain_db"];
    close(&gain["reference"], -6.0206);
    assert!(gain["candidate"].is_null());
    assert_eq!(
        gain["candidate_unavailable"],
        "fundamental_unresolved_or_below_floor"
    );
    assert!(gain["delta"].is_null());
    let second = &doc["points"][1];
    assert!(second.get("error").is_none());
    close(
        &second["distortion"][0]["fundamental_gain_db"]["delta"],
        -6.0206,
    );
}

#[test]
#[ignore = "requires native fixtures"]
fn invalid_audio_and_readback_drift_never_produce_partial_deltas() {
    for (fixture, exit, kind) in [
        ("infinity", 1, "invalid_audio"),
        ("drift", 2, "readback_mismatch"),
    ] {
        let doc = read(&mut pair("cubic", fixture, "-6.0206"), exit);
        let point = &doc["points"][0];
        assert_eq!(point["error"]["kind"], kind);
        assert!(point.get("distortion").is_none());
        assert_eq!(point["candidate"]["first_non_finite"]["channel"], "right");
    }
}
