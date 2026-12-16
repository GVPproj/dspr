use super::*;
use std::fs;

pub(super) fn capture(cmd: &mut Command, dir: &Path, exit: i32, schema: &str) -> (Value, Value) {
    let text = run(cmd.arg("--artifacts").arg(dir).arg("--json"), exit);
    let report: Value = serde_json::from_str(&text).unwrap();
    contract::validator(schema).validate(&report).unwrap();
    let files = &report["artifacts"];
    let read = |key: &str| fs::read_to_string(dir.join(files[key].as_str().unwrap())).unwrap();
    assert_eq!(read("report"), text);
    let settings = serde_json::from_str(&read("settings")).unwrap();
    contract::validator(include_str!(
        "../../docs/site/public/settings-v1.schema.json"
    ))
    .validate(&settings)
    .unwrap();
    (report, settings)
}

pub(super) const TEST: &str = include_str!("../../docs/site/public/test-v1.schema.json");
const MEASURE: &str = include_str!("../../docs/site/public/measure-v1.schema.json");
const CURVE: &str = include_str!("../../docs/site/public/curve-v1.schema.json");

#[test]
#[ignore = "requires native fixtures"]
fn failed_points_keep_distinct_raw_stereo_pairs_without_using_case_names_as_paths() {
    let temp = tempfile::tempdir().unwrap();
    let suite = temp.path().join("wrong.yaml");
    let mut source = include_str!("../../examples/gain.yaml")
        .replace("-6.0206", "-7.0206")
        .replace("known-gain", "../same/name");
    source.push_str(
        r#"  - id: '..\same\name'
    probe: transfer
    levels_dbfs_peak: [-18, -12]
    expect_points:
      - {level_dbfs_peak: -18, gain_db: {min: 0}}
      - {level_dbfs_peak: -12, gain_db: {channel: right, min: 0}}
"#,
    );
    fs::write(&suite, source).unwrap();
    let dir = temp.path().join("saved files");
    let (report, settings) = capture(
        Command::new(DSPR)
            .arg("test")
            .arg(suite)
            .args(["--plugin", VST]),
        &dir,
        1,
        TEST,
    );
    assert_eq!(report["results"][1]["status"], "pass");
    let points = settings["points"].as_array().unwrap();
    assert_eq!(points.len(), 4);
    assert_eq!(
        points[0]["parameters"],
        report["results"][0]["observation"]["parameters"]
    );
    assert_eq!(points[3]["probe"]["level_dbfs_peak"], -12.0);
    let recordings = report["artifacts"]["audio"].as_array().unwrap();
    assert_eq!(recordings.len(), 3);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 9);
    assert_eq!(
        report["artifacts"]["plots"],
        json!([{"case_index":3, "svg":"case-3-transfer.svg"}])
    );
    let svg = fs::read_to_string(dir.join("case-3-transfer.svg")).unwrap();
    let plot = roxmltree::Document::parse(&svg).unwrap();
    assert_eq!(
        plot.descendants()
            .filter(|n| n.attribute("data-status") == Some("fail"))
            .count(),
        3
    );
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2);
    for (pair, (case, point)) in recordings.iter().zip([(1, 1), (3, 1), (3, 2)]) {
        assert_eq!(pair["case_index"], case);
        assert_eq!(pair["point_index"], point);
        assert_eq!(pair["channels"], json!(["left", "right"]));
        for side in ["input", "output"] {
            let file = format!("case-{case}-point-{point}-{side}.wav");
            assert_eq!(pair[side], file);
            assert!(dir.join(file).is_file());
        }
    }
    let input = dspr::signal::reference_tone();
    let mut output = vec![0.0; 480];
    output.extend(input.iter().map(|sample| sample * 0.5));
    for (key, samples) in [("input", input), ("output", output)] {
        let reader =
            hound::WavReader::open(dir.join(recordings[0][key].as_str().unwrap())).unwrap();
        assert_eq!(reader.spec().sample_format, hound::SampleFormat::Float);
        assert_eq!(reader.spec().bits_per_sample, 32);
        assert_eq!(reader.spec().channels, 2);
        assert_eq!(reader.spec().sample_rate, 48000);
        assert_eq!(reader.duration() as usize, samples.len());
        for (actual, expected) in reader
            .into_samples::<f32>()
            .zip(samples.into_iter().flat_map(|s| [s, s]))
        {
            assert_eq!(actual.unwrap(), expected);
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn successful_measurements_and_tests_save_reports_and_plot_only_curves() {
    for (args, schema, count) in [
        (vec!["measure", VST, "tone"], MEASURE, 1),
        (
            vec!["measure", VST, "response", "--frequencies-hz", "100,1000"],
            CURVE,
            2,
        ),
        (vec!["test", "examples/gain.yaml"], TEST, 2),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (report, settings) = capture(Command::new(DSPR).args(args), dir.path(), 0, schema);
        assert_eq!(report["artifacts"]["audio"], json!([]));
        if schema == CURVE {
            assert_eq!(
                report["artifacts"]["plots"],
                json!([{"case_index":1, "svg":"case-1-response.svg"}])
            );
            let svg = fs::read_to_string(dir.path().join("case-1-response.svg")).unwrap();
            assert!(svg.contains("Frequency (Hz, logarithmic)"));
            assert!(!svg.contains("data-status="));
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
        } else {
            assert!(report["artifacts"].get("plots").is_none());
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        }
        let points = settings["points"].as_array().unwrap();
        assert_eq!(points.len(), count);
        for point in points {
            assert_eq!(point["rendered"], true);
            assert_eq!(point["latency_frames"], 480);
            assert_eq!(point["measurement"], json!({"start":24000, "end":48000}));
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn plotted_fixture_gains_match_the_json_even_for_failed_and_unavailable_points() {
    for (args, schema, exit) in [
        (vec!["test", "examples/response.yaml"], TEST, 0),
        (vec!["test", "examples/transfer.yaml"], TEST, 0),
        (
            vec!["test", "examples/response.yaml", "--plugin", VST],
            TEST,
            1,
        ),
        (
            vec!["measure", VST, "transfer", "--levels-dbfs-peak=-6,-18"],
            CURVE,
            0,
        ),
        (
            vec![
                "measure",
                "target/fixtures/lowpass/plughost-test-delay.vst3",
                "response",
                "--frequencies-hz=20,20000,200",
                "--level-dbfs-peak=-110",
            ],
            CURVE,
            2,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (doc, _) = capture(Command::new(DSPR).args(&args), dir.path(), exit, schema);
        let plain = run(Command::new(DSPR).args(args).arg("--json"), exit);
        let mut without_files = doc.clone();
        without_files.as_object_mut().unwrap().remove("artifacts");
        assert_eq!(
            without_files,
            serde_json::from_str::<Value>(&plain).unwrap()
        );
        let case = if schema == TEST {
            &doc["results"][0]
        } else {
            &doc
        };
        let link = doc["artifacts"]["plots"][0]["svg"].as_str().unwrap();
        let svg = fs::read_to_string(dir.path().join(link)).unwrap();
        let plot = roxmltree::Document::parse(&svg).unwrap();
        for (ch, name) in ["left", "right"].iter().enumerate() {
            let panel = plot
                .descendants()
                .find(|n| n.attribute("data-channel") == Some(name))
                .unwrap();
            for (i, p) in case["points"].as_array().unwrap().iter().enumerate() {
                let obs = p.get("observation").unwrap_or(p);
                let (x, gain) = if case["curve"] == "response" {
                    (
                        &obs["probe"]["frequency_hz"],
                        &p["fundamental"][ch]["fundamental_gain_db"],
                    )
                } else {
                    (
                        &obs["probe"]["level_dbfs_peak"],
                        &obs["channels"][ch]["gain_db"],
                    )
                };
                let index = (i + 1).to_string();
                let node = panel
                    .descendants()
                    .find(|n| n.attribute("data-point-index") == Some(&index));
                if gain.is_null() {
                    assert!(node.is_none());
                    continue;
                }
                let node = node.unwrap();
                for (attr, expected) in [("data-x", x), ("data-gain-db", gain)] {
                    let from_svg: Value =
                        serde_json::from_str(node.attribute(attr).unwrap()).unwrap();
                    assert_eq!(from_svg.as_f64(), expected.as_f64());
                }
            }
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn crashed_render_is_not_a_complete_recording_even_when_the_destination_also_fails() {
    let crash = "target/fixtures/plughost-test-crash-in-process.vst3";
    let dir = tempfile::tempdir().unwrap();
    let (report, settings) = capture(
        Command::new(DSPR).args(["measure", crash, "tone"]),
        dir.path(),
        3,
        MEASURE,
    );
    assert_eq!(settings["points"], json!([]));
    assert_eq!(report["artifacts"]["audio"], json!([]));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    let failed = run(
        Command::new(DSPR)
            .args(["measure", crash, "tone", "--json", "--artifacts"])
            .arg(dir.path()),
        3,
    );
    let failed: Value = serde_json::from_str(&failed).unwrap();
    assert!(report["error"]["kind"].is_string());
    assert_eq!(failed["error"]["kind"], report["error"]["kind"]);
    assert_eq!(failed["artifacts"]["error"]["kind"], "artifact_io");
    assert!(failed["artifacts"].get("report").is_none());
}
