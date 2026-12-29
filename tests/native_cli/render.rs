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

#[test]
#[ignore = "requires native fixtures"]
fn scheduled_gain_keeps_delayed_samples_across_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("dry.wav");
    wav::pcm(&input, 2, &[8192; 2 * 151]);
    for (name, latency) in [("zero", 0), ("pre-gain37", 37)] {
        let output = dir.path().join(format!("{name}.wav"));
        let doc = report(
            fixture(name, &input, &output).args([
                "--block-frames",
                "64",
                "--set-normalized",
                "Gain=0",
                "--at",
                "128",
                "normalized:Gain=0",
                "--at",
                "64",
                "Gain=100 units",
            ]),
            0,
        );
        let mut expected = [0.; 2 * 151];
        expected[128..256].fill(0.25);
        check_file(&doc, &output, 48000, &expected);
        assert_eq!(doc["latency_frames"], latency);
        let first = &doc["schedule"][0];
        assert_eq!(first["requested_frame"], 64);
        assert_eq!(first["dispatched_frame"], 64);
        assert_eq!(first["id"], 0);
        assert_eq!(first["setting"]["resolved_normalized"], 1.);
        assert_eq!(first["readback"]["effective_normalized"], 1.);
        assert_eq!(doc["schedule"][1]["dispatched_frame"], 128);
        assert_eq!(doc["schedule"][1]["readback"]["effective_normalized"], 0.);
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn frame_zero_follows_initial_edits_on_au_and_vst3() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("dry.wav");
    wav::pcm(&input, 2, &[8192; 2 * 151]);
    for (plugin, level) in [(AU, 0.25), (VST37, 0.125)] {
        let output = dir.path().join(format!("{level}.wav"));
        let doc = report(
            Command::new(DSPR)
                .args(["render", plugin])
                .arg(&input)
                .arg("--output")
                .arg(&output)
                .args([
                    "--block-frames",
                    "64",
                    "--set-normalized",
                    "Gain=0",
                    "--at",
                    "0",
                    "normalized:Gain=0.5",
                    "--at",
                    "64",
                    "normalized:Gain=0",
                ]),
            0,
        );
        let mut expected = [0.; 2 * 151];
        // These fixtures multiply after the delay. Dispatch at 64 is not a claim about input frame 64.
        expected[..2 * (64 - if plugin == AU { 0 } else { 37 })].fill(level);
        assert_eq!(doc["schedule"][0]["readback"]["processed_frames"], 64);
        assert_eq!(doc["schedule"][0]["readback"]["effective_normalized"], 0.5);
        check_file(&doc, &output, 48000, &expected);
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn schedule_rejects_late_invalid_changes_before_any_audio() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("dry.wav");
    let output = dir.path().join("wet.wav");
    wav::pcm(&input, 2, &[8192; 2 * 128]);
    for (frame, change, kind) in [
        ("0", "normalized:id:0=1", "invalid_schedule"),
        (
            "64",
            "normalized:Gain Controller=0",
            "unsupported_automation",
        ),
        ("64", "normalized:Project State=0", "invalid_parameter"),
        ("64", "Gain=nonsense", "invalid_parameter"),
        ("64", "normalized:Gain=1.1", "invalid_parameter"),
        ("63", "normalized:Gain=1", "invalid_schedule"),
        ("128", "normalized:Gain=1", "invalid_schedule"),
    ] {
        let doc = report(
            Command::new(DSPR)
                .args([
                    "render",
                    "target/fixtures/plughost-test-crash-in-process.vst3",
                ])
                .arg(&input)
                .arg("--output")
                .arg(&output)
                .args([
                    "--block-frames",
                    "64",
                    "--at",
                    "0",
                    "normalized:Gain=0",
                    "--at",
                    frame,
                    change,
                ]),
            2,
        );
        assert_eq!(doc["error"]["kind"], kind, "{change}: {doc}");
        if matches!(frame, "63" | "128") || change == "normalized:Gain=1.1" {
            assert!(doc.get("schedule").is_none());
        } else {
            assert_eq!(
                doc.pointer("/schedule/0/dispatched_frame"),
                Some(&Value::Null)
            );
        }
        assert!(!output.exists());
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn scheduled_readback_tracks_drift_and_keeps_unrelated_controls_strict() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("dry.wav");
    let output = dir.path().join("wet.wav");
    wav::pcm(&input, 2, &[8192; 2 * 5000]);
    for (name, target) in [
        ("level-drift", "Level"),
        ("level-drift", "Output Trim"),
        ("drift", "Gain"),
    ] {
        let change = format!("normalized:{target}=1");
        let doc = report(
            fixture(name, &input, &output).args(["--at", "0", &change, "--at", "4608", &change]),
            2,
        );
        assert_eq!(doc["error"]["kind"], "readback_mismatch");
        let first = &doc["schedule"][0];
        assert_eq!(first["readback"]["effective_normalized"], 1.);
        if target == "Output Trim" {
            assert!(first.get("first_mismatch").is_none());
            assert!(doc["error"]["message"].as_str().unwrap().contains("Level"));
        } else {
            assert_eq!(first["first_mismatch"]["effective_normalized"], 0.25);
            assert_eq!(first["first_mismatch"]["processed_frames"], 1024);
        }
        assert_eq!(doc["schedule"][1]["dispatched_frame"], 4608);
        assert_eq!(doc.get("first_non_finite").is_some(), name == "drift");
        assert!(!output.exists());
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn simultaneous_steps_cannot_change_the_units_of_a_bare_reading() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("dry.wav");
    let output = dir.path().join("wet.wav");
    wav::pcm(&input, 2, &[8192; 2 * 128]);
    let doc = report(
        fixture("level-units", &input, &output).args([
            "--at",
            "0",
            "normalized:Level=0.25",
            "--at",
            "0",
            "normalized:Output Trim=0.5",
        ]),
        2,
    );
    assert_eq!(doc["error"]["kind"], "readback_mismatch");
    assert!(
        doc["error"]["message"]
            .as_str()
            .unwrap()
            .contains("units changed")
    );
    assert_eq!(doc["schedule"][0]["id"], 1);
    assert_eq!(doc["schedule"][1]["id"], 0);
    assert!(!output.exists());
}

#[test]
#[ignore = "requires native fixtures"]
fn crash_in_dispatched_block_preserves_attempt_without_inventing_a_readback() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("dry.wav");
    let output = dir.path().join("wet.wav");
    wav::pcm(&input, 2, &[8192; 2 * 128]);
    let doc = report(
        Command::new(DSPR)
            .args([
                "render",
                "target/fixtures/plughost-test-crash-in-process.vst3",
            ])
            .arg(&input)
            .arg("--output")
            .arg(&output)
            .args([
                "--block-frames",
                "64",
                "--at",
                "0",
                "normalized:Gain=0",
                "--at",
                "64",
                "normalized:Gain=1",
            ]),
        3,
    );
    assert_eq!(doc["error"]["kind"], "helper_crashed");
    assert_eq!(doc["schedule"][0]["dispatched_frame"], 0);
    assert_eq!(doc.pointer("/schedule/0/readback"), Some(&Value::Null));
    assert_eq!(
        doc.pointer("/schedule/1/dispatched_frame"),
        Some(&Value::Null)
    );
    assert!(!output.exists());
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
