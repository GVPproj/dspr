use super::*;

fn measure(bundle: &str, probe: &str) -> Command {
    let mut cmd = Command::new(DSPR);
    cmd.args(["measure", bundle, probe]);
    cmd
}

static MEASURE: LazyLock<Validator> = LazyLock::new(|| {
    schema(include_str!(
        "../../docs/site/public/measure-v1.schema.json"
    ))
});

fn json_report(cmd: &mut Command, exit: i32) -> Value {
    let doc: Value = serde_json::from_str(&run(cmd.arg("--json"), exit)).unwrap();
    MEASURE.validate(&doc).unwrap();
    assert_eq!(doc.get("error").is_some(), exit >= 2);
    if exit < 2 {
        assert_eq!(doc["first_non_finite"].is_object(), exit == 1);
    }
    doc
}

fn close(value: &Value, expected: f64) {
    assert!(
        (value.as_f64().unwrap() - expected).abs() < 0.01,
        "{value} vs {expected}"
    );
}

#[test]
#[ignore = "requires native fixtures"]
fn default_tone_has_matching_windows_and_independent_channels() {
    let dir = tempfile::tempdir().unwrap();
    for bundle in [VST, AU] {
        let path = Path::new(bundle).canonicalize().unwrap();
        let mut cmd = measure(path.to_str().unwrap(), "tone");
        let human = run(cmd.current_dir(dir.path()), 0);
        for fragment in ["[24000, 48000)", "left", "right", "peak", "RMS", "gain"] {
            assert!(human.contains(fragment), "{human}");
        }
        let doc = json_report(&mut cmd, 0);
        assert_eq!(doc["plugin"]["bundle"], json!(path));
        assert_eq!(doc["settings"]["sample_rate_hz"], 48000);
        assert_eq!(doc["settings"]["block_frames"], 512);
        assert_eq!(doc["measurement"], json!({"start":24000,"end":48000}));
        assert_eq!(doc["channels"].as_array().unwrap().len(), 2);
        for channel in doc["channels"].as_array().unwrap() {
            for side in ["input", "output"] {
                close(&channel[side]["peak_dbfs"], -18.0);
                close(&channel[side]["rms_dbfs"], -21.0103);
                let dc = channel[side]["dc_offset"].as_f64().unwrap();
                assert!(
                    dc.abs() <= 1e-5,
                    "{bundle} {} {side} DC offset {dc} exceeds ±1e-5",
                    channel["channel"]
                );
            }
            close(&channel["gain_db"], 0.0);
        }
        let mut invalid = doc.clone();
        invalid["channels"][0]["input"] = json!({});
        assert!(!MEASURE.is_valid(&invalid));
        invalid = doc;
        invalid["version"] = json!(2);
        assert!(!MEASURE.is_valid(&invalid));
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn tone_handles_partial_blocks_and_extends_low_frequencies() {
    for rate in [44100, 48000, 96000] {
        for block in [64, 512] {
            let doc = json_report(
                measure(VST, "tone").args([
                    "--sample-rate-hz",
                    &rate.to_string(),
                    "--block-frames",
                    &block.to_string(),
                    "--settle-ms",
                    "1",
                    "--measure-ms",
                    "10",
                    "--frequency-hz",
                    "10",
                    "--level-dbfs-peak",
                    "-12",
                ]),
                0,
            );
            let start = (rate + 999) / 1000;
            assert_eq!(doc["measurement"], json!({"start":start,"end":start+rate}));
            assert_eq!(doc["latency_frames"], 480);
            // The read-only counter includes latency flush, not block padding.
            let processed = doc["parameters"][5]["effective_normalized"]
                .as_f64()
                .unwrap()
                * 1_000_000.0;
            assert!((processed - f64::from(start + rate + 480)).abs() < 0.01);
            for channel in doc["channels"].as_array().unwrap() {
                close(&channel["input"]["peak_dbfs"], -12.0);
                close(&channel["gain_db"], 0.0);
                assert_eq!(channel["input"], channel["output"]);
            }
        }
    }
    json_report(measure(VST, "tone").args(["--layout", "mono"]), 2);
    let over = json_report(
        &mut measure(
            "target/fixtures/plughost-test-latency-overflow.vst3",
            "tone",
        ),
        2,
    );
    assert_eq!(over["error"]["kind"], "frame_budget");
    let failed = json_report(
        &mut measure(
            "target/fixtures/plughost-test-start-failure.vst3",
            "silence",
        ),
        3,
    );
    assert_eq!(failed["error"]["kind"], "host_failure");
    json_report(&mut measure(MULTI, "tone"), 2);
    let selected = json_report(
        measure(MULTI, "tone").args(["--class-id", "706C7567686F737444656C6179000102"]),
        0,
    );
    assert_eq!(selected["latency_frames"], 37);
}

#[test]
#[ignore = "requires native fixtures"]
fn inspect_discovers_initialized_au_controls_for_the_same_render() {
    let bundle = "target/fixtures/late/plughost-test-au.component";
    let catalog = report(Command::new(DSPR).args(["inspect", bundle]), 0);
    let effect = &catalog["effects"][0];
    let class = effect["class_id"].as_str().unwrap();
    assert_eq!(effect["layout_probes"]["stereo"], "supported");
    assert_eq!(effect["layout_probes"]["mono"], "unsupported");
    let parameters = effect["parameters"].as_array().unwrap();
    assert_eq!(parameters.len(), 2);
    let gain = &parameters[0];
    assert_eq!(gain["id"], 0);
    assert_eq!(gain["title"], "Gain");
    assert_eq!(gain["units"], "Gain");
    assert_eq!(gain["editable"], true);
    assert_eq!(gain["normalized"], 0.5);
    assert_eq!(parameters[1]["id"], 1);
    assert_eq!(parameters[1]["title"], "Latency");

    let human = run(
        Command::new(DSPR).args(["inspect", bundle, "--class-id", class]),
        0,
    );
    for fragment in [
        "#0 Gain:",
        "normalized 0.5",
        "units Gain",
        "editable=true",
        "#1 Latency:",
    ] {
        assert!(human.contains(fragment), "{human}");
    }

    let request = format!("id:{}=0.25", gain["id"]);
    let tone = json_report(
        measure(bundle, "tone").args(["--class-id", class, "--set-normalized", &request]),
        0,
    );
    assert_eq!(tone["plugin"]["bundle"], catalog["bundle"]);
    assert_eq!(tone["plugin"]["class_id"], class);
    let edited = &tone["parameters"][0];
    assert_eq!(edited["id"], gain["id"]);
    assert_eq!(edited["setting"]["request"], request);
    assert_eq!(edited["effective_normalized"], 0.25);
    for channel in tone["channels"].as_array().unwrap() {
        close(&channel["gain_db"], -6.0206);
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn verified_parameter_requests_change_the_measured_audio() {
    for (bundle, flag, request, expected) in [
        (VST, "--set", "Gain=25 units", 0.5),
        (VST, "--set-normalized", "0=0.5", 0.5),
        (AU, "--set-normalized", "Gain=0.25", 0.25),
    ] {
        let mut cmd = measure(bundle, "tone");
        cmd.args([flag, request]);
        let human = run(&mut cmd, 0);
        assert!(
            human.contains(request) && human.contains("effective"),
            "{human}"
        );
        let doc = json_report(&mut cmd, 0);
        let gain = &doc["parameters"][0];
        assert_eq!(gain["setting"]["request"], request);
        assert_eq!(gain["setting"]["resolved_normalized"], expected);
        assert_eq!(gain["effective_normalized"], expected);
        for channel in doc["channels"].as_array().unwrap() {
            close(&channel["gain_db"], -6.0206);
        }
    }
    let doc = json_report(
        measure(MULTI, "tone").args([
            "--class-id",
            "706C7567686F737444656C6179000102",
            "--set",
            "Selector=Bravo",
            "--set",
            "Gain=25.000 units",
            "--set-normalized",
            "12=0.501",
            "--set-normalized",
            "9=0.02",
        ]),
        0,
    );
    assert_eq!(doc["parameters"][11]["effective_normalized"], 0.2);
    assert_eq!(doc["parameters"][11]["display"], "Bravo");
    assert_eq!(doc["parameters"][12]["setting"]["quantized"], true);
    assert_eq!(doc["parameters"][12]["effective_normalized"], 257.0 / 512.0);
    assert_eq!(doc["parameters"][9]["effective_normalized"], 1.0 / 32.0);
    // A program change resets Gain. A successful setter alone cannot verify the run.
    let rejected = json_report(
        measure(VST, "tone").args(["--set-normalized", "0=0.5", "--set-normalized", "6=0.5"]),
        2,
    );
    assert_eq!(rejected["error"]["kind"], "readback_mismatch");
    assert!(rejected.get("channels").is_none());
    let gain = &rejected["parameters"][0];
    assert_eq!(gain["setting"]["request"], "0=0.5");
    assert_eq!(gain["first_mismatch"]["processed_frames"], 0);
    assert_eq!(gain["effective_normalized"], 0.25);
    assert_eq!(rejected["parameters"][6]["effective_normalized"], 0.5);
    assert!(
        rejected["error"]["message"]
            .as_str()
            .unwrap()
            .contains("resolved 0.5, effective 0.25")
    );
    for (flag, request) in [
        ("--set", "Gain=nonsense"),
        // The analysis guide's example: the plugin rounds the display to 25.000.
        ("--set", "Gain=25.0001 units"),
        ("--set", "Gain=1000 units"),
        ("--set", "missing=x"),
        ("--set-normalized", "Gain=1.1"),
        ("--set-normalized", "1=0"),
        ("--set-normalized", "Gain=NaN"),
    ] {
        let doc = json_report(measure(VST, "tone").args([flag, request]), 2);
        assert!(
            doc["error"]["message"].as_str().unwrap().contains(request),
            "{doc}"
        );
    }
    json_report(
        measure(VST, "tone").args(["--set", "Gain=25 units", "--set-normalized", "0=1"]),
        2,
    );
}

#[test]
#[ignore = "requires native fixtures"]
fn override_order_survives_mixed_flags_and_subcommand_boundaries() {
    let dropped = json_report(
        Command::new(DSPR).args([
            "measure",
            VST,
            "--set",
            "Gain=nonsense",
            "tone",
            "--set",
            "Program=Half",
        ]),
        2,
    );
    assert!(
        dropped["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Gain=nonsense")
    );
    let ordered = json_report(
        measure(VST, "tone").args(["--set-normalized", "6=0.5", "--set", "Gain=25 units"]),
        0,
    );
    assert_eq!(ordered["parameters"][0]["effective_normalized"], 0.5);
    for channel in ordered["channels"].as_array().unwrap() {
        close(&channel["gain_db"], -6.0206);
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn transient_drift_rejects_both_probes_without_losing_audio_evidence() {
    for (probe, flag, request) in [
        ("tone", "--set", "Gain=25 units"),
        ("silence", "--set-normalized", "id:0=0.5"),
    ] {
        let mut doc = json_report(
            measure("target/fixtures/drift/plughost-test-delay.vst3", probe).args([
                flag,
                request,
                "--set-normalized",
                "9=0",
            ]),
            2,
        );
        assert_eq!(doc["error"]["kind"], "readback_mismatch");
        let gain = &doc["parameters"][0];
        assert_eq!(gain["effective_normalized"], 0.5); // restored by the final block
        assert_eq!(
            gain["first_mismatch"],
            json!({"processed_frames":512,"effective_normalized":0.25,"display":"6.250 units"})
        );
        assert_eq!(doc["parameters"][9]["setting"]["request"], "9=0");
        assert_eq!(doc["first_non_finite"]["channel"], "right");
        assert_eq!(doc["first_non_finite"]["raw_frame"], 487);
        assert_eq!(doc["channels"][1]["non_finite_count"], 1);
        assert!(doc["channels"][0]["output"].is_object());
        doc.as_object_mut().unwrap().remove("error");
        assert!(!MEASURE.is_valid(&doc));
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn silence_distinguishes_zeros_and_a_quiet_floor_without_gain() {
    let mut cmd = measure(VST, "silence");
    let human = run(&mut cmd, 0);
    assert!(
        human.contains("silent") && !human.contains("gain"),
        "{human}"
    );
    let doc = json_report(&mut cmd, 0);
    assert_eq!(doc["measurement"], json!({"start":24000,"end":48000}));
    for channel in doc["channels"].as_array().unwrap() {
        assert_eq!(channel["input"], channel["output"]);
        assert_eq!(
            channel["output"],
            json!({"peak":0.0,"rms":0.0,"dc_offset":0.0,"silent":true,"peak_dbfs":null,"rms_dbfs":null})
        );
        assert_eq!(channel["non_finite_count"], 0);
        assert!(channel["gain_db"].as_f64().is_none());
    }
    let mut invalid = doc;
    invalid["channels"][0]["output"]["rms_dbfs"] = json!(0);
    assert!(!MEASURE.is_valid(&invalid));
    let doc = json_report(
        measure("target/fixtures/noise/plughost-test-delay.vst3", "silence").args([
            "--block-frames",
            "127",
            "--settle-ms",
            "0",
            "--measure-ms",
            "1",
        ]),
        0,
    );
    assert_eq!(doc["measurement"], json!({"start":0,"end":48}));
    for channel in doc["channels"].as_array().unwrap() {
        assert_eq!(channel["output"]["silent"], false);
        close(&channel["output"]["rms_dbfs"], -100.0);
        close(&channel["output"]["peak_dbfs"], -100.0);
        assert_eq!(channel["output"]["dc_offset"], 0.0);
        assert!(channel["gain_db"].is_null());
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn both_probes_localize_and_count_bad_samples_even_during_settling() {
    for probe in ["tone", "silence"] {
        let doc = json_report(
            &mut measure("target/fixtures/nonfinite/plughost-test-delay.vst3", probe),
            1,
        );
        assert_eq!(doc["first_non_finite"]["channel"], "left");
        assert_eq!(doc["first_non_finite"]["raw_frame"], 0);
        for channel in doc["channels"].as_array().unwrap() {
            assert_eq!(channel["non_finite_count"], 48480);
            assert!(channel["output"].is_null());
            assert!(channel["gain_db"].is_null());
        }
        let doc = json_report(
            measure("target/fixtures/infinity/plughost-test-delay.vst3", probe)
                .args(["--block-frames", "64"]),
            1,
        );
        assert_eq!(
            doc["first_non_finite"],
            json!({"channel":"right","frame":7,"raw_frame":487})
        );
        assert_eq!(doc["channels"][0]["non_finite_count"], 0);
        assert!(doc["channels"][0]["output"].is_object());
        assert_eq!(doc["channels"][1]["non_finite_count"], 1);
        assert!(doc["channels"][1]["output"].is_null());
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn fingerprint_tracks_binary_replacement_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let mut hashes = Vec::new();
    for src in [VST, "target/fixtures/delay37/plughost-test-delay.vst3"] {
        run(Command::new("cp").args(["-R", src]).arg(dir.path()), 0);
        let path = dir.path().join("plughost-test-delay.vst3");
        let doc = json_report(&mut measure(path.to_str().unwrap(), "tone"), 0);
        hashes.push(doc["plugin"]["binary_sha256"].as_str().unwrap().to_owned());
    }
    assert_ne!(hashes[0], hashes[1]);
}
