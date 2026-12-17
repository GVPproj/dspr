use super::*;

const CUBIC: &str = "target/fixtures/cubic/plughost-test-delay.vst3";
const INFINITY: &str = "target/fixtures/infinity/plughost-test-delay.vst3";
const MEASURE: &str = include_str!("../../docs/src/measure-v1.schema.json");

fn imd(plugin: &str, preset: &str, block: &str, phase: &str) -> Command {
    let mut cmd = Command::new(DSPR);
    cmd.args(["measure", plugin, "imd", "--preset", preset])
        .args(["--sample-rate-hz", "96000", "--measure-ms", "100"])
        .args(["--block-frames", block, "--phase-b-deg", phase]);
    cmd
}

fn plot(dir: &Path, labels: &[&str]) {
    let svg = std::fs::read_to_string(dir.join("case-1-spectrum.svg")).unwrap();
    roxmltree::Document::parse(&svg).unwrap();
    for label in labels {
        assert!(svg.contains(label), "missing {label}");
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn unity_adds_no_products_across_presets_phases_and_blocks() {
    let schema = contract::validator(MEASURE);
    for preset in ["smpte", "ccif"] {
        for (block, phase) in [("512", "0"), ("127", "61")] {
            let mut cmd = imd(VST, preset, block, phase);
            let mut doc: Value = serde_json::from_str(&run(cmd.arg("--json"), 0)).unwrap();
            schema.validate(&doc).unwrap();
            assert_eq!(doc["line_source"]["floor_dbfs_peak"], -120.);
            for channel in doc["imd"]["outputs"].as_array().unwrap() {
                assert_eq!(channel["reference_status"], "resolved");
                assert!(channel["aggregate_percent"].is_null());
                for product in channel["products"].as_array().unwrap() {
                    assert_eq!(product["status"], "below_floor");
                }
            }
            doc["imd"]["outputs"][0]["aggregate_percent"] = json!(1.0);
            assert!(!schema.is_valid(&doc));
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn ccif_warns_about_fourth_order_overlaps_in_all_formats() {
    let mut cmd = imd(CUBIC, "ccif", "127", "0");
    let warning = "Possible fourth-order overlaps: 18000, 19000, 20000 Hz (not excluded)";
    assert!(run(&mut cmd, 0).contains(warning));
    let dir = tempfile::tempdir().unwrap();
    let (doc, _) = artifacts::capture(&mut cmd, dir.path(), 0, MEASURE);
    assert_eq!(doc["imd"]["collision_guard_max_order"], 3);
    assert_eq!(
        doc["imd"]["fourth_order_overlaps_hz"],
        json!([18000, 19000, 20000])
    );
    plot(dir.path(), &[warning, "RSS of output A and B"]);
}

#[test]
#[ignore = "requires native fixtures"]
fn cubic_imd_is_stable_across_phases_and_blocks() {
    for (block, phase) in [("512", "0"), ("127", "61")] {
        let mut cmd = imd(CUBIC, "smpte", block, phase);
        cmd.args(["--level-dbfs-peak", "-12.0412"]);
        let text = run(&mut cmd, 0);
        for part in [
            "60 Hz",
            "7000 Hz",
            "6940 Hz",
            "6880 Hz",
            "7120 Hz",
            "output_b",
            "dBFS peak",
            "dBc",
        ] {
            assert!(text.contains(part), "{text}");
        }
        let dir = tempfile::tempdir().unwrap();
        let (mut doc, settings) = artifacts::capture(&mut cmd, dir.path(), 0, MEASURE);
        assert_eq!(doc["line_source"], settings["points"][0]["line_source"]);
        assert_eq!(doc["fft"]["frames"], json!({"start":48000,"end":57600}));
        assert_eq!(doc["imd"]["reference"], "output_b");
        assert!(doc["channels"][0]["input"]["peak"].as_f64().unwrap() <= 0.3125);
        for output in doc["imd"]["outputs"].as_array().unwrap() {
            let products = output["products"].as_array().unwrap();
            assert_eq!(products[0]["status"], "below_floor");
            let sideband = products
                .iter()
                .find(|p| p["frequency_hz"] == 6880.)
                .unwrap();
            let expected = 20. * (0.75_f64 * 0.25 * 0.25 * 0.0625).log10();
            assert!((sideband["dbfs_peak"].as_f64().unwrap() - expected).abs() < 0.01);
        }
        plot(dir.path(), &["dBFS", "6880", "7120", "left", "right"]);
        let schema = contract::validator(MEASURE);
        doc["imd"]["reference"] = json!("rss_output_a_b");
        assert!(!schema.is_valid(&doc));
        doc["imd"]["reference"] = json!("output_b");
        let aggregate = doc["imd"]["outputs"][0]["aggregate_percent"].take();
        assert!(!schema.is_valid(&doc));
        for status in ["collision", "unresolved"] {
            doc["imd"]["outputs"][0]["products"][0]["status"] = json!(status);
            schema.validate(&doc).unwrap();
            doc["imd"]["outputs"][0]["aggregate_percent"] = aggregate.clone();
            assert!(!schema.is_valid(&doc));
            doc["imd"]["outputs"][0]["aggregate_percent"] = Value::Null;
        }
        doc["imd"]["outputs"][0]["products"][0]["status"] = json!("below_floor");
        doc["imd"]["outputs"][0]["aggregate_percent"] = aggregate;
        doc["imd"]["outputs"][0]["products"][0]["dbc"] = json!(0.0);
        assert!(!schema.is_valid(&doc));
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn foldback_json_and_markers_follow_the_rate() {
    for (rate, hz, class) in [
        ("48000", 18000., "possible_alias"),
        ("96000", 30000., "harmonic"),
    ] {
        let mut cmd = Command::new(DSPR);
        cmd.args([
            "measure",
            CUBIC,
            "foldback",
            "--sample-rate-hz",
            rate,
            "--measure-ms",
            "100",
            "--frequency-hz",
            "10000",
            "--max-order",
            "3",
            "--level-dbfs-peak",
            "-6.0206",
        ]);
        let dir = tempfile::tempdir().unwrap();
        let (mut doc, settings) = artifacts::capture(&mut cmd, dir.path(), 0, MEASURE);
        assert_eq!(doc["fft"], settings["points"][0]["fft"]);
        for output in doc["foldback"]["outputs"].as_array().unwrap() {
            let h3 = output["lines"]
                .as_array()
                .unwrap()
                .iter()
                .find(|l| l["orders"] == json!([3]))
                .unwrap();
            assert_eq!(h3["frequency_hz"], hz);
            assert_eq!(h3["class"], class);
            assert!(h3["input_dbfs_peak"].is_null());
            assert!((h3["dbfs_peak"].as_f64().unwrap() + 30.103).abs() < 0.01);
        }
        plot(dir.path(), &["dBFS", "left", "right", &hz.to_string()]);
        doc.as_object_mut().unwrap().remove("foldback");
        assert!(!contract::validator(MEASURE).is_valid(&doc));
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn invalid_audio_and_weak_references_keep_the_other_evidence() {
    let schema = contract::validator(MEASURE);
    for (plugin, probe, code) in [
        (INFINITY, "foldback", 1),
        (INFINITY, "imd", 1),
        (VST, "imd", 2),
        (VST, "imd", 0),
    ] {
        let mut cmd = Command::new(DSPR);
        cmd.args(["measure", plugin, probe, "--measure-ms", "50", "--json"]);
        if probe == "imd" {
            cmd.args(["--preset", "ccif"]);
        }
        if code == 2 {
            cmd.args(["--set-normalized", "Gain=0"]);
        }
        let mut doc: Value = serde_json::from_str(&run(&mut cmd, code)).unwrap();
        schema.validate(&doc).unwrap();
        let right = &doc[probe]["outputs"][1];
        if code == 1 {
            assert_eq!(doc["first_non_finite"]["channel"], "right");
            let collection = if probe == "imd" { "products" } else { "lines" };
            assert_eq!(right[collection], json!([]));
            assert_ne!(doc[probe]["outputs"][0][collection], json!([]));
            if probe == "foldback" {
                doc[probe]["outputs"][1]["unclassified_rms_dbfs"] = json!(-40.);
                assert!(!schema.is_valid(&doc));
            }
        } else {
            assert!(right["aggregate_percent"].is_null());
            if code == 2 {
                assert_eq!(doc["error"]["kind"], "unavailable_imd");
                assert_eq!(right["reference_status"], "below_floor");
            } else {
                assert_eq!(right["reference_status"], "resolved");
                assert_eq!(right["products"][0]["status"], "below_floor");
            }
        }
    }
}
