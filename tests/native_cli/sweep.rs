use super::measure::{MEASURE, MEASURE_SCHEMA};
use super::*;

fn sweep(fixture: &str, law: &str, tail: &str) -> Command {
    let mut cmd = Command::new(DSPR);
    cmd.args([
        "measure",
        &format!("target/fixtures/{fixture}/plughost-test-delay.vst3"),
        "sweep",
        "--law",
        law,
        "--measure-ms",
        "20",
        "--settle-ms",
        "0",
        "--from-hz",
        "375",
        "--to-hz",
        "18000",
        "--fade-frames",
        "8",
        "--tail-frames",
        tail,
        "--block-frames",
        "127",
    ]);
    cmd
}

#[test]
#[ignore = "requires native fixtures"]
fn declared_and_hidden_delays_have_different_peaks_and_phase_slopes() {
    for (fixture, declared, lag) in [("delay37", 37, 0usize), ("hidden37", 0, 37)] {
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = sweep(fixture, "log", "128");
        let text = run(&mut cmd, 0);
        for part in [
            "lag 0 at input frame 0",
            "375.0, 18000.0",
            &format!("at lag {lag} frames; trace"),
            "Lag (frames)",
            "phase",
            "ms",
        ] {
            assert!(text.contains(part), "{text}");
        }
        let (report, settings) = artifacts::capture(&mut cmd, dir.path(), 0, MEASURE_SCHEMA);
        assert_eq!(settings["points"][0]["probe"], report["probe"]);
        assert_eq!(report["latency_frames"], declared);
        let capture = &report["sweep"];
        assert_eq!(capture["phase"]["latency_removed_frames"], declared);
        assert_eq!(capture["sweep_frames"], 832);
        assert_eq!(capture["zero_padding_frames"], 1088);
        assert_eq!(capture["valid_bands_hz"], json!([[375., 18_000.]]));
        for row in capture["outputs"].as_array().unwrap() {
            assert_eq!(row["peak_frame"], lag);
            // Bins 16..=768 and their conjugates, inverse scaled by 1/2048.
            let peak = row["impulse"][lag].as_f64().unwrap();
            assert!((peak - 2. * 753. / 2048.).abs() < 2e-6);
            let b = &row["response"][80];
            assert_eq!(b["frequency_hz"], 2250.);
            let delay = lag as f64 / 48_000.;
            assert!(
                (b["phase_rad"].as_f64().unwrap() + std::f64::consts::TAU * 2250. * delay).abs()
                    < 1e-10
            );
            assert!((b["group_delay_seconds"].as_f64().unwrap() - delay).abs() < 1e-12);
            assert_eq!(row["response"][0]["timing_unavailable"], "derivative_edge");
        }
        let name = "case-1-sweep.svg";
        assert_eq!(report["artifacts"]["plots"][0]["svg"], name);
        let svg = std::fs::read_to_string(dir.path().join(name)).unwrap();
        let xml = roxmltree::Document::parse(&svg).unwrap();
        for class in ["waveform", "phase", "group-delay"] {
            assert_eq!(
                xml.descendants()
                    .filter(|n| n.attribute("class") == Some(class))
                    .count(),
                2
            );
        }
        for (pointer, value) in [
            ("/probe/regularization_db", json!(0)),
            ("/sweep/inverse_delay_frames", json!(37)),
            ("/sweep/outputs/0/impulse", json!([])),
            ("/sweep/outputs/0/response/0/group_delay_seconds", json!(0)),
            ("/sweep/outputs/0/response/80/phase_rad", Value::Null),
            ("/sweep/outputs/0/response/80/coherence", json!(1)),
            ("/artifacts/plots/0/svg", json!("case-1-impulse.svg")),
        ] {
            let mut bad = report.clone();
            *bad.pointer_mut(pointer).unwrap() = value;
            assert!(!MEASURE.is_valid(&bad), "{pointer}");
        }
        let mut bad = report;
        let bin = &mut bad["sweep"]["outputs"][0]["response"][80];
        bin["phase_rad"] = Value::Null;
        bin["group_delay_seconds"] = Value::Null;
        bin["timing_unavailable"] = json!("below_gain_floor");
        assert!(!MEASURE.is_valid(&bad));
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn linear_sweep_reproduces_filter_gain_and_withholds_truncated_or_invalid_channels() {
    let filter = measure::json_report(&mut sweep("lowpass", "linear", "128"), 0);
    let bin = &filter["sweep"]["outputs"][0]["response"][80];
    // 0.25 / (1 - 0.75 exp(-jθ)) at 2250 Hz, 48000 Hz sample rate.
    assert!((bin["gain_db"].as_f64().unwrap() + 3.082296).abs() < 0.001);
    assert!((bin["group_delay_seconds"].as_f64().unwrap() - 25.44e-6).abs() < 2e-7);
    for (fixture, exit, reason) in [
        ("hidden37", 2, "truncated_tail"),
        ("infinity", 1, "invalid_audio"),
    ] {
        let mut report = measure::json_report(&mut sweep(fixture, "linear", "32"), exit);
        if exit == 2 {
            assert_eq!(report["error"]["kind"], "unavailable_sweep");
            let mut bad = report.clone();
            bad.as_object_mut().unwrap().remove("error");
            assert!(!MEASURE.is_valid(&bad));
        }
        let row = &report["sweep"]["outputs"][1];
        assert_eq!(row["unavailable"], reason);
        assert_eq!(row["impulse"], json!([]));
        assert_eq!(row["response"], json!([]));
        assert!(row["peak_frame"].is_null());
        // Both states withhold the trace, but only one has non-finite audio.
        report["sweep"]["outputs"][1]["unavailable"] = if exit == 1 {
            json!("truncated_tail")
        } else {
            json!("invalid_audio")
        };
        assert!(!MEASURE.is_valid(&report));
    }
}
