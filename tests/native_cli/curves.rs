use super::*;
use std::f64::consts::TAU;

const LOWPASS: &str = "target/fixtures/lowpass/plughost-test-delay.vst3";
const COMPRESSOR: &str = "target/fixtures/compressor/plughost-test-delay.vst3";
const DRIFT: &str = "target/fixtures/drift/plughost-test-delay.vst3";

static CURVE: LazyLock<Validator> =
    LazyLock::new(|| contract::validator(include_str!("../../docs/src/curve-v1.schema.json")));

fn curve(plugin: &str, args: &[&str], exit: i32) -> Value {
    let mut cmd = Command::new(DSPR);
    cmd.args(["measure", plugin]).args(args).arg("--json");
    let doc: Value = serde_json::from_str(&run(&mut cmd, exit)).unwrap();
    CURVE.validate(&doc).unwrap();
    assert_eq!(doc.get("error").is_some(), exit >= 2);
    doc
}

fn close(value: &Value, expected: f64, tolerance: f64) {
    assert!(
        (value.as_f64().unwrap() - expected).abs() <= tolerance,
        "{value} vs {expected} ± {tolerance}"
    );
}

fn lowpass_db(hz: f64) -> f64 {
    // H(z) = 0.25 / (1 - 0.75 z^-1), independent of the sample recurrence.
    let w = TAU * hz / 48000.0;
    20.0 * (0.25 / (1.0 - 0.75 * w.cos()).hypot(0.75 * w.sin())).log10()
}

#[test]
#[ignore = "requires native fixtures"]
fn lowpass_fixture_h1_matches_stepped_sines_and_the_digital_prediction() {
    let stepped = curve(
        LOWPASS,
        &["response", "--frequencies-hz", "100,1000,2200,10000"],
        0,
    );
    // The analytic gain varies by <0.039 dB within ±20 Hz (first Hann nulls).
    for color in ["pink", "white", "brown"] {
        let noise = measure::json_report(
            Command::new(DSPR).args(["measure", LOWPASS]).args([
                "noise",
                "--color",
                color,
                "--seed",
                "42",
                "--level-dbfs-rms",
                "-18",
                "--settle-ms",
                "0",
                "--measure-ms",
                "10000",
                "--fft-length",
                "4800",
                "--window",
                "hann",
                "--overlap-frames",
                "2400",
            ]),
            0,
        );
        for (i, hz) in [100, 1000, 2200, 10000].into_iter().enumerate() {
            let point = &stepped["points"][i];
            assert_eq!(point["probe"]["frequency_hz"], hz as f64);
            let db = lowpass_db(hz as f64);
            for channel in 0..2 {
                let b = &noise["spectrum"]["outputs"][channel]["response"][hz / 10];
                assert_eq!(b["frequency_hz"], hz as f64);
                assert!(
                    b["unavailable"].is_null() && b["coherence"].as_f64().unwrap() >= 0.9,
                    "{color} {b}"
                );
                let h1 = b["gain_db"].as_f64().unwrap();
                let sine = point["fundamental"][channel]["fundamental_gain_db"]
                    .as_f64()
                    .unwrap();
                assert!((sine - db).abs() <= 0.01, "{hz} Hz: sine {sine} vs {db} dB");
                assert!(
                    (h1 - db).abs() <= 0.05 && (h1 - sine).abs() <= 0.05,
                    "{color} {b} vs {db} dB, sine {sine} dB"
                );
            }
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn response_matches_the_digital_one_pole_on_both_channels() {
    let mut doc = curve(
        LOWPASS,
        &[
            "response",
            "--from-hz",
            "20",
            "--to-hz",
            "20000",
            "--points",
            "13",
            "--set-normalized",
            "Gain=1",
        ],
        0,
    );
    assert_eq!(doc["curve"], "response");
    assert_eq!(doc["floor_dbfs_peak"], -120.0);
    let points = doc["points"].as_array().unwrap();
    assert_eq!(points.len(), 13);
    for (i, point) in points.iter().enumerate() {
        let hz = 20.0 * 10_f64.powf(i as f64 / 4.0);
        close(&point["probe"]["frequency_hz"], hz, 1e-9);
        assert_eq!(point["probe"]["level_dbfs_peak"], -18.0);
        assert_eq!(point["parameters"][0]["effective_normalized"], 1.0);
        assert_eq!(point["measurement"], json!({"start":24000,"end":48000}));
        let gain = lowpass_db(hz);
        for (i, channel) in ["left", "right"].iter().enumerate() {
            let fit = &point["fundamental"][i];
            assert_eq!(fit["channel"], *channel);
            assert!(fit["unavailable"].is_null());
            close(&fit["fundamental_gain_db"], gain, 0.1);
        }
    }
    doc["points"][0]["fundamental"][0]["unavailable"] = json!("below_floor");
    assert!(!CURVE.is_valid(&doc));
    doc["points"][0]
        .as_object_mut()
        .unwrap()
        .remove("fundamental");
    assert!(!CURVE.is_valid(&doc));
}

#[test]
#[ignore = "requires native fixtures"]
fn response_keeps_the_requested_frequencies_windows_and_readbacks() {
    let args = [
        "response",
        "--frequencies-hz",
        "997.125,10,997.125",
        "--settle-ms",
        "0",
        "--measure-ms",
        "1",
        "--set",
        "Gain=25 units",
    ];
    let doc = curve(VST, &args, 0);
    for (i, hz) in [997.125, 10.0, 997.125].iter().enumerate() {
        let point = &doc["points"][i];
        assert_eq!(point["probe"]["frequency_hz"], *hz);
        assert_eq!(
            point["parameters"][0]["setting"]["resolved_normalized"],
            0.5
        );
        assert_eq!(point["latency_frames"], 480);
        assert_eq!(
            point["measurement"]["end"],
            if i == 1 { 48000 } else { 482 }
        );
        close(
            &point["fundamental"][0]["fundamental_gain_db"],
            -6.0206,
            0.001,
        );
    }
    let human = run(Command::new(DSPR).args(["measure", VST]).args(args), 0);
    for fragment in [
        "997.125 Hz",
        "-18 dBFS peak",
        "[0, 482)",
        "RMS gain",
        "fundamental gain -6.021 dB",
    ] {
        assert!(human.contains(fragment), "{human}");
    }
    let doc = curve(
        LOWPASS,
        &[
            "response",
            "--frequencies-hz",
            "20,20000,200",
            "--level-dbfs-peak",
            "-110",
        ],
        2,
    );
    assert_eq!(doc["error"]["kind"], "unavailable_gain");
    let points = &doc["points"];
    assert!(points[2]["fundamental"][0]["fundamental_gain_db"].is_number());
    assert!(points[0]["fundamental"][0]["fundamental_gain_db"].is_number());
    assert_eq!(points[1]["fundamental"][0]["unavailable"], "below_floor");
    assert!(points[1]["fundamental"][0]["fundamental_gain_db"].is_null());
}

#[test]
#[ignore = "requires native fixtures"]
fn settled_transfer_matches_peak_compression_independent_of_order_and_ratio() {
    let args = [
        "transfer",
        "--levels-dbfs-peak=-24,-18,-12,-6",
        "--settle-ms",
        "1500",
    ];
    let mut forward = curve(COMPRESSOR, &args, 0);
    let reverse = curve(
        COMPRESSOR,
        &[
            "transfer",
            "--levels-dbfs-peak=-6,-12,-18,-24",
            "--settle-ms",
            "1500",
        ],
        0,
    );
    let lower = curve(
        COMPRESSOR,
        &[
            "transfer",
            "--levels-dbfs-peak=-24,-18,-12,-6",
            "--set-normalized",
            "Ratio=0",
        ],
        0,
    );
    assert_eq!(forward["curve"], "transfer");
    assert_eq!(forward["points"].as_array().unwrap().len(), 4);
    for (i, (peak, gain)) in [(-24.0, 0.0), (-18.0, 0.0), (-12.0, -4.5), (-6.0, -9.0)]
        .iter()
        .enumerate()
    {
        let point = &forward["points"][i];
        // The detector never releases. Reusing the loudest point would compress every quieter one.
        assert_eq!(reverse["points"][3 - i], *point);
        assert_eq!(point["parameters"][0]["display"], "4:1");
        assert_eq!(point["probe"]["frequency_hz"], 1000.0);
        assert_eq!(point["probe"]["level_dbfs_peak"], *peak);
        assert_eq!(point["measurement"], json!({"start":72000,"end":96000}));
        let half = &lower["points"][i];
        assert_eq!(half["parameters"][0]["setting"]["resolved_normalized"], 0.0);
        assert_eq!(half["parameters"][0]["effective_normalized"], 0.0);
        assert_eq!(half["parameters"][0]["display"], "2:1");
        for j in 0..2 {
            let row = &point["channels"][j];
            close(&row["input"]["rms_dbfs"], peak - 3.0103, 0.01);
            close(&row["output"]["rms_dbfs"], peak - 3.0103 + gain, 0.2);
            close(&row["gain_db"], *gain, 0.2);
            close(
                &half["channels"][j]["gain_db"],
                [0.0, 0.0, -3.0, -6.0][i],
                0.2,
            );
        }
    }
    let human = run(
        Command::new(DSPR).args(["measure", COMPRESSOR]).args(args),
        0,
    );
    for fragment in [
        "input RMS -9.010",
        "output RMS -18.010",
        "RMS gain -9.000 dB",
    ] {
        assert!(human.contains(fragment), "{human}");
    }
    forward["points"][0]["fundamental"] =
        json!([{"channel":"left", "fundamental_gain_db":0, "unavailable":null}]);
    assert!(!CURVE.is_valid(&forward));
    forward["points"][0]
        .as_object_mut()
        .unwrap()
        .remove("fundamental");
    forward["points"][0]["channels"][0]["input"] = json!({});
    assert!(!CURVE.is_valid(&forward));
}

#[test]
#[ignore = "requires native fixtures"]
fn control_mismatch_does_not_hide_invalid_audio() {
    // The short point ends before the fixture restores Gain. No overrides:
    // comparison of all editable controls must still reject this curve.
    let mut drift = curve(
        DRIFT,
        &[
            "response",
            "--settle-ms",
            "0",
            "--measure-ms",
            "1",
            "--frequencies-hz",
            "20,1000",
        ],
        2,
    );
    assert_eq!(drift["error"]["kind"], "readback_mismatch");
    assert_eq!(
        drift["points"][0]["parameters"][0]["effective_normalized"],
        1.0
    );
    let bad = &drift["points"][1];
    assert_eq!(bad["parameters"][0]["effective_normalized"], 0.25);
    assert_eq!(bad["first_non_finite"]["raw_frame"], 487);
    assert_eq!(bad["fundamental"][1]["unavailable"], "invalid_audio");
    assert!(bad["fundamental"][1]["fundamental_gain_db"].is_null());
    drift.as_object_mut().unwrap().remove("error");
    assert!(!CURVE.is_valid(&drift));
    let doc = curve(
        DRIFT,
        &[
            "transfer",
            "--levels-dbfs-peak=-6",
            "--set-normalized",
            "Gain=0.5",
        ],
        2,
    );
    let point = &doc["points"][0];
    assert_eq!(
        point["parameters"][0]["first_mismatch"]["processed_frames"],
        512
    );
    assert_eq!(point["channels"][1]["non_finite_count"], 1);
    let rejected = curve(
        VST,
        &["response", "--frequencies-hz", "500", "--set", "missing=x"],
        2,
    );
    assert!(rejected["points"][0].get("channels").is_none());
    assert_eq!(rejected["error"]["kind"], "invalid_parameter");
}

#[test]
#[ignore = "requires native fixtures"]
fn curve_exit_codes_preserve_audio_and_host_errors() {
    let muted = curve(
        VST,
        &[
            "transfer",
            "--levels-dbfs-peak=-12,-6",
            "--set-normalized",
            "Gain=0",
        ],
        2,
    );
    assert_eq!(muted["error"]["kind"], "unavailable_gain");
    assert_eq!(muted["points"][1]["channels"][1]["output"]["silent"], true);
    assert!(muted["points"][1]["channels"][1]["gain_db"].is_null());
    for args in [
        ["transfer", "--levels-dbfs-peak=-6"],
        ["response", "--frequencies-hz=1000"],
    ] {
        let doc = curve(
            "target/fixtures/infinity/plughost-test-delay.vst3",
            &args,
            1,
        );
        let point = &doc["points"][0];
        assert_eq!(point["first_non_finite"]["channel"], "right");
        assert!(point["channels"][1]["output"].is_null());
        assert!(point["channels"][0]["gain_db"].is_number());
        let failure = curve("target/fixtures/plughost-test-start-failure.vst3", &args, 3);
        assert_eq!(failure["error"]["kind"], "host_failure");
    }
}
