use super::*;
use measure::{MEASURE, MEASURE_SCHEMA, json_report};

#[path = "../support/wav.rs"]
mod fixture;
use fixture::{HASH, PULSES, pcm};

fn measure_file(build: &str, path: &Path) -> Command {
    let mut cmd = Command::new(DSPR);
    let plugin = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("target/fixtures/{build}/plughost-test-delay.vst3"));
    cmd.current_dir(path.parent().unwrap())
        .arg("measure")
        .arg(plugin)
        .arg("wav")
        .arg(path);
    cmd
}

#[test]
#[ignore = "requires native fixtures"]
fn asymmetric_impulses_survive_partial_blocks_and_latency_flush() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pulses.wav");
    pcm(&path, 2, &PULSES);
    for (build, latency, block) in [("zero", 0, "512"), ("delay37", 37, "3")] {
        let doc = json_report(
            measure_file(build, &path).args(["--block-frames", block]),
            0,
        );
        assert_eq!(doc["source"]["sample_sha256"], HASH);
        assert_eq!(doc["source"]["frames"], 4);
        assert_eq!(doc["latency_frames"], latency);
        assert_eq!(doc["measurement"], json!({"start":0, "end":4}));
        for (i, pulse) in [(0, 0.5_f64), (1, -0.25)] {
            let row = &doc["channels"][i];
            assert_eq!(row["input"]["peak"], pulse.abs());
            assert_eq!(row["input"]["rms"], pulse.abs() / 2.0);
            assert_eq!(row["input"]["dc_offset"], pulse / 4.0);
            assert_eq!(row["output"], row["input"]);
            assert_eq!(row["gain_db"], 0.0);
        }
        for pointer in [
            "/source",
            "/source/sample_sha256",
            "/source/file_sha256",
            "/source/frames",
            "/channels/1/channel",
        ] {
            let mut bad = doc.clone();
            *bad.pointer_mut(pointer).unwrap() = Value::Null;
            assert!(!MEASURE.is_valid(&bad), "{pointer}");
        }
    }
    let text = run(&mut measure_file("zero", &path), 0);
    assert!(text.contains(HASH) && text.contains("4 frames"));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

    // Select only the final frame, without skipping the start of the render.
    let mut cmd = measure_file("delay37", &path);
    cmd.args(["--settle-ms", "0.0625"]);
    let (doc, settings) =
        artifacts::capture(&mut cmd, &dir.path().join("trace"), 0, MEASURE_SCHEMA);
    assert_eq!(doc["source"], settings["points"][0]["source"]);
    assert_eq!(doc["source"]["sample_sha256"], HASH);
    assert_eq!(doc["measurement"], json!({"start":3, "end":4}));
    assert_eq!(doc["channels"][0]["output"]["silent"], true);
    assert!(doc["channels"][0]["gain_db"].is_null());
    assert_eq!(doc["channels"][1]["output"]["dc_offset"], -0.25);
    assert_eq!(
        std::fs::read_dir(dir.path().join("trace")).unwrap().count(),
        2
    );
}

#[test]
#[ignore = "requires native fixtures"]
fn failure_evidence_keeps_the_full_source_without_flush() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pulses.wav");
    pcm(&path, 2, &PULSES);
    let evidence = dir.path().join("trace");
    let mut cmd = measure_file("nonfinite", &path);
    cmd.args(["--measure-ms", "0.02"]);
    let (doc, _) = artifacts::capture(&mut cmd, &evidence, 1, MEASURE_SCHEMA);
    let audio = &doc["artifacts"]["audio"][0];
    let reader = hound::WavReader::open(evidence.join(audio["input"].as_str().unwrap())).unwrap();
    assert_eq!(reader.duration(), 4);
    assert_eq!(
        reader
            .into_samples::<f32>()
            .collect::<Result<Vec<_>, _>>()
            .unwrap(),
        PULSES.map(|s| f32::from(s) / 32768.)
    );
}
