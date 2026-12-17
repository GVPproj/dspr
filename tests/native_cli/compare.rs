use super::*;
use std::f64::consts::{PI, SQRT_2};
use wav_fixture::{HASH, PULSES, pcm};

const SCHEMA: &str = include_str!("../../docs/src/compare-v1.schema.json");
static COMPARE: LazyLock<Validator> = LazyLock::new(|| contract::validator(SCHEMA));
const CRASH: &str = "target/fixtures/plughost-test-crash-in-process.vst3";

fn pair(candidate: &str) -> Command {
    let mut cmd = Command::new(DSPR);
    let fixture = |name: &str| {
        Path::new(env!("CARGO_MANIFEST_DIR")).join(if name.ends_with(".vst3") {
            name.to_owned()
        } else {
            format!("target/fixtures/{name}/plughost-test-delay.vst3")
        })
    };
    cmd.arg("compare")
        .arg(fixture("zero"))
        .arg(fixture(candidate));
    cmd
}

fn read(cmd: &mut Command, exit: i32) -> Value {
    let doc: Value = serde_json::from_str(&run(cmd.arg("--json"), exit)).unwrap();
    COMPARE.validate(&doc).unwrap();
    assert_eq!(doc.get("channels").is_some(), exit == 0);
    doc
}

fn close(actual: &Value, expected: f64, tolerance: f64) {
    assert!(
        (actual.as_f64().unwrap() - expected).abs() <= tolerance,
        "{actual} != {expected}"
    );
}

#[test]
#[ignore = "requires native fixtures"]
fn one_tone_distinguishes_gain_and_undeclared_delay_from_declared_latency() {
    // SHA-256 of 528 stereo frames, phase zero, 0.5*sin(2πi/48), packed as <ff.
    const TONE: &str = "b48d1c0f699a5f0611f15747aeda757cf838df042aee211fb469f30f36142c74";
    let tone = |variant| {
        read(
            pair(variant).args([
                "tone",
                "--level-dbfs-peak",
                "-6.020599913279624",
                "--settle-ms",
                "1",
                "--measure-ms",
                "10",
            ]),
            0,
        )
    };
    for (variant, latency) in [("zero", 0), ("delay37", 37)] {
        let doc = tone(variant);
        assert_eq!(doc["candidate"]["latency_frames"], latency);
        for name in ["reference", "candidate"] {
            assert_eq!(doc[name]["sample_sha256"], TONE);
            assert_eq!(doc[name]["frames"], 528);
            assert_eq!(doc[name]["measurement"], json!({"start":48,"end":528}));
        }
        assert_eq!(
            doc["reference"]["plugin"]["binary_sha256"]
                == doc["candidate"]["plugin"]["binary_sha256"],
            variant == "zero"
        );
        for row in doc["channels"].as_array().unwrap() {
            assert_eq!(row["residual"]["peak"], 0.0);
            assert!(row["residual"]["rms_dbfs"].is_null());
        }
    }
    let changed = tone("right-half");
    assert_eq!(changed["channels"][0]["residual"]["silent"], true);
    let right = &changed["channels"][1];
    assert_eq!(right["residual"]["peak"], 0.25);
    close(&right["residual"]["rms"], 0.25 / SQRT_2, 1e-7);
    close(&right["deltas"][5]["value"], -6.0206, 0.01);
    let delayed = tone("hidden37");
    assert_eq!(delayed["candidate"]["latency_frames"], 0);
    for row in delayed["channels"].as_array().unwrap() {
        close(&row["deltas"][3]["value"], 0., 1e-7);
        close(
            &row["residual"]["rms"],
            (PI * 37. / 48.).sin() / SQRT_2,
            1e-7,
        );
    }
    let human = run(pair("right-half").arg("tone"), 0);
    for text in [
        "reference:",
        "candidate:",
        "right: residual peak",
        "RMS",
        "Δgain_db",
    ] {
        assert!(human.contains(text), "{human}");
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn explicit_classes_and_shared_controls_are_visible_on_both_sides() {
    let mut cmd = Command::new(DSPR);
    let doc = read(
        cmd.args([
            "compare",
            MULTI,
            MULTI,
            "--reference-class-id",
            DELAY37_ID,
            "--set-normalized",
            "Gain=0.5",
            "tone",
            "--candidate-class-id",
            DELAY37_ID,
        ]),
        0,
    );
    for name in ["reference", "candidate"] {
        assert_eq!(doc[name]["plugin"]["class_id"], DELAY37_ID);
        let editable = doc[name]["editable_ids"].as_array().unwrap();
        assert!(editable.contains(&json!(0))); // Gain
        assert!(!editable.contains(&json!(5))); // Processed frames
        let gain = &doc[name]["parameters"][0];
        assert_eq!(gain["setting"]["request"], "Gain=0.5");
        assert_eq!(gain["effective_normalized"], 0.5);
        close(&doc[name]["channels"][0]["gain_db"], -6.0206, 0.01);
    }
    let drift = read(
        pair("drift").args(["tone", "--set-normalized", "Gain=1"]),
        2,
    );
    assert_eq!(drift["candidate"]["error"]["kind"], "readback_mismatch");
    assert!(drift["candidate"]["parameters"][0]["first_mismatch"].is_object());
    // Drift is transient, and must outrank the infinity even without a request.
    let unedited = read(pair("drift").arg("tone"), 2);
    let candidate = &unedited["candidate"];
    assert_eq!(candidate["parameters"][0]["effective_normalized"], 1.0);
    assert!(candidate["parameters"][0].get("setting").is_none());
    assert_eq!(candidate["error"]["kind"], "readback_mismatch");
    assert!(
        candidate["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Gain")
    );
    assert!(candidate["first_non_finite"].is_object());
    let mismatch = read(pair("lowpass").arg("tone"), 2);
    assert_eq!(mismatch["error"]["kind"], "readback_mismatch");
    let failure = read(
        Command::new(DSPR).args(["compare", CRASH, MULTI, "tone"]),
        3,
    );
    assert_eq!(failure["reference"]["error"]["kind"], "helper_crashed");
    assert_eq!(failure["candidate"]["error"]["kind"], "ambiguous_class");
}

#[test]
#[ignore = "requires native fixtures"]
fn wav_is_read_once_even_if_the_first_plugin_replaces_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input.wav");
    for block in ["3", "512"] {
        for variant in ["delay37", "right-half"] {
            pcm(&path, 2, &PULSES);
            // bundleEntry overwrites this path before the first render begins.
            let doc = read(
                pair(variant)
                    .current_dir(dir.path())
                    .env("DSPR_LOAD_SENTINEL", &path)
                    .arg("wav")
                    .arg(&path)
                    .args(["--block-frames", block]),
                0,
            );
            assert_eq!(std::fs::read(&path).unwrap(), b"loaded\n");
            assert_eq!(doc["reference"]["source"], doc["candidate"]["source"]);
            for name in ["reference", "candidate"] {
                assert_eq!(doc[name]["sample_sha256"], HASH);
                assert_eq!(doc[name]["source"]["sample_sha256"], HASH);
                assert_eq!(doc[name]["channels"][0]["input"]["peak"], 0.5);
                assert_eq!(doc[name]["channels"][1]["input"]["dc_offset"], -0.0625);
            }
            assert_eq!(doc["channels"][0]["residual"]["silent"], true);
            let residual = &doc["channels"][1]["residual"];
            if variant == "delay37" {
                assert_eq!(residual["silent"], true);
            } else {
                assert_eq!(residual["peak"], 0.125);
                assert_eq!(residual["rms"], 0.0625);
                assert_eq!(residual["dc_offset"], 0.03125);
            }
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn evidence_preserves_the_window_and_only_records_nonfinite_audio() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input.wav");
    pcm(&path, 2, &PULSES);
    let (doc, settings) = artifacts::capture(
        pair("right-half")
            .arg("wav")
            .arg(&path)
            .args(["--measure-ms", "0.0625"]),
        &dir.path().join("window"),
        0,
        SCHEMA,
    );
    assert_eq!(doc["channels"][1]["residual"]["silent"], true);
    assert!(doc["channels"][1]["deltas"][5]["value"].is_null());
    assert_eq!(doc["artifacts"]["audio"], json!([]));
    for (i, side) in ["reference", "candidate"].into_iter().enumerate() {
        let point = &settings["points"][i];
        assert_eq!(point["plugin"], doc[side]["plugin"]);
        assert_eq!(point["source"]["sample_sha256"], HASH);
        assert_eq!(point["source"]["frames"], 4);
        assert_eq!(point["measurement"], json!({"start":0,"end":3}));
    }
    let (bad, _) = artifacts::capture(
        pair("nonfinite").arg("wav").arg(&path),
        &dir.path().join("bad"),
        1,
        SCHEMA,
    );
    assert_eq!(bad["artifacts"]["audio"][0]["point_index"], 2);
    assert_eq!(bad["error"]["kind"], "invalid_audio");
    assert!(bad.get("channels").is_none());
    let (failed, settings) = artifacts::capture(
        pair(CRASH)
            .arg("wav")
            .arg(&path)
            .args(["--set-normalized", "Gain=0.5"]),
        &dir.path().join("crash"),
        3,
        SCHEMA,
    );
    assert!(failed.get("channels").is_none());
    let crashed = &failed["candidate"];
    assert_eq!(crashed["sample_sha256"], HASH);
    assert_eq!(
        crashed["plugin"]["bundle"],
        std::fs::canonicalize(CRASH).unwrap().to_str().unwrap()
    );
    assert_ne!(
        crashed["plugin"]["binary_sha256"],
        failed["reference"]["plugin"]["binary_sha256"]
    );
    assert_eq!(crashed["parameters"][0]["effective_normalized"], 0.5);
    assert!(crashed.get("channels").is_none());
    let point = &settings["points"][1];
    assert_eq!(point["plugin"], crashed["plugin"]);
    assert_eq!(point["rendered"], false);
    assert_eq!(point["parameters"], crashed["parameters"]);
    assert_eq!(failed["reference"]["sample_sha256"], HASH);
    assert_eq!(failed["candidate"]["error"]["kind"], "helper_crashed");
}
