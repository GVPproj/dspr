use super::*;
use hound::{SampleFormat, WavSpec};
use sha2::{Digest, Sha256};
use std::fs;
use wav_fixture as wav;

use render_contract::{SCHEMA, report};

fn fixture(name: &str, input: &Path, output: &Path) -> Command {
    let plugin = format!("target/fixtures/{name}/plughost-test-delay.vst3");
    let mut cmd = Command::new(DSPR);
    cmd.arg("render").arg(plugin).arg(input);
    cmd.arg("--output").arg(output);
    cmd
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn check_file(doc: &Value, path: &Path, rate: u32, samples: &[f32]) {
    let reader = hound::WavReader::open(path).unwrap();
    assert_eq!(
        reader.spec(),
        WavSpec {
            channels: 2,
            sample_rate: rate,
            bits_per_sample: 32,
            sample_format: SampleFormat::Float,
        }
    );
    assert_eq!(reader.duration() as usize, samples.len() / 2);
    let actual = reader
        .into_samples::<f32>()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(actual, samples);
    let bytes: Vec<_> = samples.iter().flat_map(|x| x.to_le_bytes()).collect();
    assert_eq!(doc["output"]["sample_sha256"], sha256(&bytes));
    assert_eq!(
        doc["output"]["file_sha256"],
        sha256(&fs::read(path).unwrap())
    );
    assert_eq!(doc["destination"], json!(path));
    assert_eq!(doc["output"]["frames"], samples.len() / 2);
    assert_eq!(doc["settings"]["layout"], "stereo");
    assert_eq!(doc["settings"]["sample_rate_hz"], rate);
}

#[test]
#[ignore = "requires native fixtures"]
fn declared_delay_longer_than_input_preserves_both_endpoints_and_gain() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("pulses.wav");
    wav::pcm(&input, 2, &wav::PULSES);
    let original = fs::read(&input).unwrap();
    let output = dir.path().join("wet.wav");
    let doc = report(
        fixture("multi", &input, &output).args([
            "--class-id",
            DELAY37_ID,
            "--block-frames",
            "3",
            "--set-normalized",
            "Gain=0.5",
        ]),
        0,
    );
    assert_eq!(doc["plugin"]["class_id"], DELAY37_ID);
    assert_eq!(doc["source"]["sample_sha256"], wav::HASH);
    assert_eq!(doc["source"]["file_sha256"], sha256(&original));
    assert_eq!(doc["source"]["frames"], 4);
    assert_eq!(doc["latency_frames"], 37);
    assert_eq!(doc["measurement"], json!({"start": 0, "end": 4}));
    let gain = parameter(&doc["parameters"], 0);
    assert_eq!(gain["effective_normalized"], 0.5);
    assert_eq!(gain["setting"]["request"], "Gain=0.5");
    check_file(
        &doc,
        &output,
        48_000,
        &[0.25, 0., 0., 0., 0., 0., 0., -0.125],
    );
    assert_eq!(fs::read(&input).unwrap(), original);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    for pointer in [
        "/version",
        "/plugin/binary_sha256",
        "/source/sample_sha256",
        "/output/frames",
        "/output/file_sha256",
        "/output/sample_sha256",
        "/latency_frames",
    ] {
        let mut bad = doc.clone();
        *bad.pointer_mut(pointer).unwrap() = Value::Null;
        assert!(!SCHEMA.is_valid(&bad), "{pointer}");
    }
    let mut bad = doc.clone();
    let gain = bad["parameters"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|p| p["id"] == 0)
        .unwrap();
    gain["effective_normalized"] = Value::Null;
    assert!(!SCHEMA.is_valid(&bad));
    let mut bad = doc.clone();
    bad["output"]["format"] = json!("pcm16");
    assert!(!SCHEMA.is_valid(&bad));
    let mut bad = doc;
    bad["error"] = json!({"kind":"output_io", "message":"failed"});
    assert!(!SCHEMA.is_valid(&bad));

    let human = fixture("delay37", &input, &dir.path().join("listen.wav"))
        .args(["--set", "Gain=25 units"])
        .output()
        .unwrap();
    assert!(human.status.success(), "{human:?}");
    let text = String::from_utf8(human.stdout).unwrap();
    for expected in [
        "listen.wav",
        "4 frames",
        "37 frames removed",
        "effective 0.5",
    ] {
        assert!(text.contains(expected), "{text}");
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn float_headroom_survives_and_undeclared_delay_is_not_trimmed() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("dry.wav");
    let mut samples = [0.0; 80];
    samples[..4].copy_from_slice(&[1.25, -1.5, -0.25, 0.125]);
    samples[79] = 2.0;
    wav::float(&input, 2, &samples);
    for (name, delay) in [("zero", 0), ("hidden37", 37)] {
        let output = dir.path().join(format!("{name}.wav"));
        let doc = report(
            fixture(name, &input, &output).args([
                "--layout",
                "stereo",
                "--sample-rate-hz",
                "44100",
            ]),
            0,
        );
        assert_eq!(doc["latency_frames"], 0);
        let mut expected = [0.0; 80];
        expected[delay * 2..].copy_from_slice(&samples[..80 - delay * 2]);
        check_file(&doc, &output, 44_100, &expected);
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn no_publication_when_gain_halves_inside_the_initial_request_tolerance() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("dry.wav");
    let output = dir.path().join("wet.wav");
    wav::pcm(&input, 2, &[16384; 10_000]);
    let doc = report(
        fixture("level-drift", &input, &output).args(["--set-normalized", "Level=0.000001"]),
        2,
    );
    assert_eq!(doc["error"]["kind"], "readback_mismatch");
    assert!(
        doc["error"]["message"]
            .as_str()
            .unwrap()
            .contains("512 processed frames")
    );
    assert!(!output.exists());
}

#[test]
#[ignore = "requires native fixtures"]
fn no_publication_on_invalid_raw_prefix_drift_helper_or_write_failure() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("dry.wav");
    let output = dir.path().join("wet.wav");
    wav::pcm(&input, 2, &[0; 10_000]);
    for (name, exit, kind) in [
        ("nonfinite", 1, "non_finite_output"),
        ("infinity", 1, "non_finite_output"),
        ("drift", 2, "readback_mismatch"),
        ("level-display-drift", 2, "readback_mismatch"),
    ] {
        let doc = report(&mut fixture(name, &input, &output), exit);
        assert_eq!(doc["error"]["kind"], kind, "{doc}");
        assert!(!output.exists());
    }
    let drift = report(
        fixture("drift", &input, &output).args(["--set-normalized", "Gain=1"]),
        2,
    );
    assert_eq!(drift["error"]["kind"], "readback_mismatch");
    assert_eq!(
        drift["first_non_finite"],
        json!({"channel":"right", "raw_frame":487, "frame":7})
    );
    assert!(!output.exists());
    let crash = "target/fixtures/plughost-test-crash-in-process.vst3";
    let doc = report(
        Command::new(DSPR)
            .args(["render", crash])
            .arg(&input)
            .arg("--output")
            .arg(&output),
        3,
    );
    assert_eq!(doc["error"]["kind"], "helper_crashed");
    // The fixture supports stereo only. Do not silently upmix a mono file.
    wav::pcm(&input, 1, &[123]);
    report(&mut fixture("zero", &input, &output), 2);
    assert!(!output.exists());
    wav::pcm(&input, 2, &wav::PULSES);
    let doc = report(
        &mut fixture("zero", &input, &dir.path().join("missing/wet.wav")),
        3,
    );
    assert_eq!(doc["error"]["kind"], "output_io");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}
