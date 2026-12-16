//! Exercise a real rebuild at fixed paths, never replacing the shared fixtures.
use super::*;
use sha2::{Digest, Sha256};
use std::fs;

const SUITE: &str = "examples/regression.yaml";
const DELAY: &str = "plughost-test-delay.vst3";
const UNIT: &str = "plughost-test-au.component";

fn check_db(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() <= 0.01,
        "{actual} vs {expected} dB"
    );
}

fn suite(bundle: &Path, dir: &Path, exit: i32) -> Value {
    let text = run(
        Command::new(DSPR)
            .args(["test", SUITE, "--plugin"])
            .arg(bundle)
            .arg("--artifacts")
            .arg(dir)
            .arg("--json"),
        exit,
    );
    let doc: Value = serde_json::from_str(&text).unwrap();
    contract::validator(include_str!("../../docs/site/public/test-v1.schema.json"))
        .validate(&doc)
        .unwrap();
    assert_eq!(doc["exit_code"], exit);
    let files = &doc["artifacts"];
    let read = |key: &str| fs::read_to_string(dir.join(files[key].as_str().unwrap())).unwrap();
    assert_eq!(read("report"), text);
    let settings: Value = serde_json::from_str(&read("settings")).unwrap();
    let results = doc["results"].as_array().unwrap();
    assert_eq!(results.len(), 2);
    let mut points = settings["points"].as_array().unwrap().iter();
    for (index, result) in results.iter().enumerate() {
        let observed = &result["observation"];
        if observed.get("plugin").is_some() {
            let point = points.next().unwrap();
            assert_eq!(point["case_index"], index + 1);
            assert_eq!(point["plugin"], observed["plugin"]);
            assert_eq!(point["parameters"], observed["parameters"]);
            assert_eq!(point["rendered"], true);
        }
    }
    assert!(points.next().is_none());
    assert_eq!(results[0]["test_id"], "minus-six");
    let quiet = &results[1];
    assert_eq!(quiet["test_id"], "silence");
    assert_eq!(quiet["status"], "pass");
    assert_eq!(quiet["observation"]["probe"]["type"], "silence");
    for (i, channel) in ["left", "right"].into_iter().enumerate() {
        let check = &quiet["assertions"][i];
        assert_eq!(check["channel"], channel);
        assert_eq!(check["metric"], "rms");
        assert_eq!(check["actual"], 0.0);
    }
    doc
}

fn check_recording(dir: &Path, pair: &Value, latency: usize) {
    assert_eq!(pair["case_index"], 1);
    assert_eq!(pair["point_index"], 1);
    assert_eq!(pair["channels"], json!(["left", "right"]));
    let tone = dspr::signal::reference_tone();
    for (key, delay, db) in [("input", 0, 0.0), ("output", latency, -5.0)] {
        let path = dir.join(pair[key].as_str().unwrap());
        let reader = hound::WavReader::open(path).unwrap();
        assert_eq!(reader.spec().channels, 2);
        assert_eq!(reader.spec().sample_rate, 48000);
        assert_eq!(reader.duration() as usize, tone.len() + delay);
        let mut samples = reader.into_samples::<f32>();
        let expected = dspr::signal::apply_gain(&tone, db);
        for sample in std::iter::repeat_n(0.0, delay).chain(expected) {
            for _ in 0..2 {
                let actual = samples.next().unwrap().unwrap();
                assert!((actual - sample).abs() <= f32::EPSILON);
            }
        }
    }
}

fn gain_control(data: &Value) -> &Value {
    data["parameters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["title"] == "Gain")
        .expect("missing Gain control")
}

struct Evidence {
    inspection: Value,
    gain: Value,
    sha256: String,
}

fn rebuild(root: &Path, phase: &str, variant: &str) -> [Evidence; 2] {
    Command::new("scripts/build-fixtures.sh")
        .args(["--regression", variant])
        .arg(root)
        .assert()
        .success();
    let faulty = variant == "faulty";
    [(DELAY, "vst3", 480), (UNIT, "audio-unit", 0)].map(|(name, format, latency)| {
        let bundle = root.join("regression").join(name).canonicalize().unwrap();
        let inspection = report(Command::new(DSPR).arg("inspect").arg(&bundle), 0);
        assert_eq!(inspection["bundle"], json!(bundle));
        assert_eq!(inspection["format"], format);
        let effect = &inspection["effects"][0];
        assert_eq!(effect["layout_probes"]["stereo"], "supported");
        let control = gain_control(effect);
        assert_eq!(control["editable"], true);
        assert_eq!(control["normalized"], 1.0);

        let binary = bundle
            .join("Contents/MacOS")
            .join(bundle.file_stem().unwrap());
        let sha256 = format!("{:x}", Sha256::digest(fs::read(binary).unwrap()));
        let dir = root.join(phase).join(format);
        let doc = suite(&bundle, &dir, i32::from(faulty));
        let tone = &doc["results"][0];
        let observed = &tone["observation"];
        let plugin = &observed["plugin"];
        assert_eq!(plugin["bundle"], inspection["bundle"]);
        assert_eq!(plugin["format"], format);
        assert_eq!(plugin["class_id"], effect["class_id"]);
        assert_eq!(plugin["binary_sha256"], sha256);
        assert_eq!(doc["results"][1]["observation"]["plugin"], *plugin);
        let gain = gain_control(observed);
        assert_eq!(gain_control(&doc["results"][1]["observation"]), gain);
        assert_eq!(gain["setting"]["request"], "Gain=0.5011872336272722");
        assert!(gain.get("first_mismatch").is_none());
        check_db(
            20.0 * gain["effective_normalized"].as_f64().unwrap().log10(),
            -6.0,
        );
        assert_eq!(tone["window_frames"], json!([24000, 48000]));
        assert_eq!(observed["settings"]["sample_rate_hz"], 48000);
        assert_eq!(observed["settings"]["block_frames"], 512);
        assert_eq!(observed["latency_frames"], latency);
        assert_eq!(observed["probe"]["frequency_hz"], 1000.0);
        assert_eq!(observed["probe"]["level_dbfs_peak"], -18.0);
        for (i, channel) in ["left", "right"].into_iter().enumerate() {
            let check = &tone["assertions"][i];
            assert_eq!(check["channel"], channel);
            assert_eq!(check["metric"], "gain_db");
            assert_eq!(check["status"], if faulty { "fail" } else { "pass" });
            assert_eq!(
                check["expected"],
                json!({"target": -6.0, "tolerance": 0.01})
            );
            let delta = if faulty { 1.0 } else { 0.0 };
            check_db(check["actual"].as_f64().unwrap(), -6.0 + delta);
            check_db(check["signed_error"].as_f64().unwrap(), delta);
        }
        let audio = doc["artifacts"]["audio"].as_array().unwrap();
        assert_eq!(audio.len(), usize::from(faulty));
        if faulty {
            check_recording(&dir, &audio[0], latency);
        }
        Evidence {
            inspection,
            gain: gain.clone(),
            sha256,
        }
    })
}

#[test]
#[ignore = "rebuilds isolated VST3 and AU fixtures on Apple Silicon macOS 15+"]
fn detect_and_repair_a_one_db_dsp_regression_in_place() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let baseline = rebuild(root, "baseline", "good");
    let faulty = rebuild(root, "faulty", "faulty");
    let fixed = rebuild(root, "restored", "good");
    for i in 0..2 {
        for good in [&baseline[i], &fixed[i]] {
            assert_eq!(good.inspection, faulty[i].inspection);
            assert_eq!(good.gain, faulty[i].gain);
            assert_ne!(good.sha256, faulty[i].sha256);
        }
    }

    let variant = |name: &str, exit| {
        let bundle = root.join("regression").join(name).join(DELAY);
        suite(&bundle, &root.join(name), exit)
    };
    let invalid = variant("invalid", 1);
    let tone = &invalid["results"][0];
    assert_eq!(tone["status"], "invalid_audio");
    assert_eq!(tone["assertions"][0]["status"], "pass");
    assert_eq!(tone["assertions"][1]["status"], "invalid_audio");
    assert!(tone["assertions"][1]["actual"].is_null());
    assert_eq!(tone["observation"]["channels"][1]["non_finite_count"], 1);
    assert_eq!(
        tone["observation"]["first_non_finite"],
        json!({"channel":"right", "raw_frame":481, "frame":1})
    );

    // `run` also enforces a wall-clock limit on the entire CLI process.
    let stalled = variant("stall", 3);
    let tone = &stalled["results"][0];
    assert_eq!(tone["status"], "execution_error");
    assert_eq!(tone["observation"]["error"]["kind"], "helper_timeout");
    assert_eq!(stalled["artifacts"]["audio"], json!([]));
}
