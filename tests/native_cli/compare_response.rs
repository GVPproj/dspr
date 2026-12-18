use super::*;

fn series(command: &mut Command, exit: i32) -> Value {
    let doc: Value = serde_json::from_str(&run(command.arg("--json"), exit)).unwrap();
    COMPARE.validate(&doc).unwrap();
    let points = doc["points"].as_array().unwrap();
    assert_eq!(points.iter().any(|p| p.get("error").is_some()), exit != 0);
    doc
}

#[test]
#[ignore = "requires native fixtures"]
fn stepped_filter_comparison_scores_requested_frequencies_and_saves_pairs() {
    let dir = tempfile::tempdir().unwrap();
    let doc = series(
        builds("gain", "lowpass")
            .args([
                "response",
                "--frequencies-hz",
                "100,1000,2200,10000",
                "--artifacts",
            ])
            .arg(dir.path()),
        0,
    );
    assert_eq!(doc["comparison"], "response");
    // H(z) = .25 / (1 - .75 z^-1); 48 kHz, steady-state fit on [24000,48000).
    let mut power = 0.;
    for (i, hz) in [100., 1000., 2200., 10000.].into_iter().enumerate() {
        let point = &doc["points"][i];
        let (sin, cos) = (2. * PI * hz / 48000.).sin_cos();
        let expected = 20. * (0.25 / (1. - 0.75 * cos).hypot(0.75 * sin)).log10();
        power += expected * expected;
        assert_eq!(point["frequency_hz"], hz);
        assert_eq!(
            point["reference"]["sample_sha256"],
            point["candidate"]["sample_sha256"]
        );
        assert_eq!(
            point["reference"]["measurement"],
            json!({"start":24000,"end":48000})
        );
        for row in point["response"].as_array().unwrap() {
            assert_eq!(row["gain_db"]["reference"], 0.);
            close(&row["gain_db"]["delta"], expected, 0.001);
            assert!(row.get("bin").is_none());
        }
    }
    for channel in doc["summary"].as_array().unwrap() {
        assert_eq!(channel["total"], 4);
        assert_eq!(channel["included"], 4);
        assert_eq!(channel["band_hz"], json!([100., 10000.]));
        assert_eq!(channel["max_abs_error_hz"], 10000.);
        close(&channel["max_abs_error_db"], 12.73888, 0.001);
        close(&channel["rms_error_db"], (power / 4.).sqrt(), 0.001);
    }
    let svg = std::fs::read_to_string(dir.path().join("case-1-compare-response.svg")).unwrap();
    roxmltree::Document::parse(&svg).unwrap();
    for class in ["reference", "candidate", "delta"] {
        assert!(svg.contains(&format!("class=\"{class}\"")));
    }
    let settings: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("settings.json")).unwrap()).unwrap();
    contract::validator(include_str!("../../docs/src/settings-v1.schema.json"))
        .validate(&settings)
        .unwrap();
    assert_eq!(settings["points"].as_array().unwrap().len(), 8);
    assert_eq!(settings["points"][7]["point_index"], 8);
}

#[test]
#[ignore = "requires native fixtures"]
fn declared_latency_cancels_but_residual_delay_survives_phase_wrapping() {
    for (name, lag) in [("delay37", 0.), ("hidden37", 37.)] {
        let doc = series(
            pair(name).args([
                "noise",
                "--window",
                "hann",
                "--overlap-frames",
                "2400",
                "--measure-ms",
                "10000",
                "--band-from-hz",
                "600",
                "--band-to-hz",
                "1020",
            ]),
            0,
        );
        let point = &doc["points"][0];
        assert_eq!(doc["comparison"], "noise");
        assert_eq!(
            point["reference"]["stimulus"]["sample_sha256"],
            point["candidate"]["sample_sha256"]
        );
        for i in 0..2 {
            let row = &point["response"][43 * i + 40];
            assert_eq!(row["bin"], 100);
            assert_eq!(row["frequency_hz"], 1000.);
            let phase = -2. * PI * lag / 48.;
            close(
                &row["phase_delta_rad"],
                phase.sin().atan2(phase.cos()),
                0.01,
            );
            close(&row["group_delay_delta_seconds"], lag / 48000., 50e-6);
            assert!(point["response"][43 * i]["group_delay_delta_seconds"].is_null());
            for side in ["reference", "candidate"] {
                let bin = &point[side]["spectrum"]["outputs"][i]["response"][40];
                assert!(bin["coherence"].as_f64().unwrap() > 0.99);
                assert!(bin["unavailable"].is_null());
            }
            if lag == 0. {
                assert_eq!(doc["summary"][i]["rms_error_db"], 0.);
                assert_eq!(row["phase_delta_rad"], 0.);
            }
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn h1_excludes_unexcited_bins_and_never_scores_an_empty_band() {
    for (end, count) in [("40", 3), ("10", 0)] {
        let doc = series(
            pair("right-half").args(["noise", "--band-from-hz", "0", "--band-to-hz", end]),
            2,
        );
        let point = &doc["points"][0];
        let gap = &point["response"][0];
        assert_eq!(point["error"]["kind"], "unavailable_gain");
        assert_eq!(
            gap["gain_db"]["reference_unavailable"],
            "outside_source_band"
        );
        assert!(gap["gain_db"]["delta"].is_null());
        assert!(gap["phase_delta_rad"].is_null());
        let right = &doc["summary"][1];
        assert_eq!(right["total"], count + 2);
        assert_eq!(right["included"], count);
        if count == 0 {
            for key in ["rms_error_db", "max_abs_error_db", "max_abs_error_hz"] {
                assert!(right[key].is_null());
            }
        } else {
            assert_eq!(doc["summary"][0]["rms_error_db"], 0.);
            close(&right["rms_error_db"], 6.0206, 0.0001);
            close(&point["response"][7]["gain_db"]["delta"], -6.0206, 0.0001);
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn response_uses_each_map_and_retains_failed_pairs_without_scoring_them() {
    let grid = [
        "response",
        "--from-hz",
        "100",
        "--to-hz",
        "10000",
        "--points",
        "3",
    ];
    let mapped = series(builds("gain", "level").args(PAIR).args(grid).args(HALF), 0);
    for point in mapped["points"].as_array().unwrap() {
        assert_eq!(point["control_map"][0]["candidate"]["id"], 1);
        close(&point["response"][0]["gain_db"]["delta"], -6.0206, 0.0001);
    }
    for (variant, exit) in [("drift", 2), (CRASH, 3), ("infinity", 1)] {
        let dir = tempfile::tempdir().unwrap();
        let doc = series(
            pair(variant).args(grid).arg("--artifacts").arg(dir.path()),
            exit,
        );
        for point in doc["points"].as_array().unwrap() {
            assert!(point["error"].is_object());
            assert!(point.get("response").is_none());
        }
        assert_eq!(doc["summary"][0]["total"], 3);
        assert_eq!(doc["summary"][0]["included"], 0);
        if exit == 1 {
            assert_eq!(doc["artifacts"]["audio"][2]["point_index"], 6);
        }
    }
}
