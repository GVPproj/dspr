use super::*;

fn measure(bundle: &str, probe: &str) -> Command {
    let mut cmd = Command::new(DSPR);
    cmd.args(["measure", bundle, probe]);
    cmd
}

pub(super) const MEASURE_SCHEMA: &str = include_str!("../../docs/src/measure-v1.schema.json");
pub(super) static MEASURE: LazyLock<Validator> = LazyLock::new(|| schema(MEASURE_SCHEMA));

pub(super) fn json_report(cmd: &mut Command, exit: i32) -> Value {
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
fn impulse_keeps_declared_and_residual_delay_separate_across_blocks() {
    for (fixture, declared, residual) in [("zero", 0, 0), ("delay37", 37, 0), ("hidden37", 0, 37)] {
        let path = format!("target/fixtures/{fixture}/plughost-test-delay.vst3");
        for block in ["512", "127"] {
            let dir = tempfile::tempdir().unwrap();
            let mut cmd = measure(&path, "impulse");
            cmd.args([
                "--settle-ms",
                "0",
                "--measure-ms",
                "20",
                "--offset-frames",
                "511",
                "--block-frames",
                block,
                "--amplitude",
                "-0.5",
            ]);
            let text = run(&mut cmd, 0);
            let frame = 511 + residual;
            assert!(text.contains(&format!(
                "arrival -0.5 at frame {frame} (+{residual} frames"
            )));
            let (doc, settings) = artifacts::capture(&mut cmd, dir.path(), 0, MEASURE_SCHEMA);
            assert_eq!(doc["probe"], settings["points"][0]["probe"]);
            assert_eq!(doc["latency_frames"], declared);
            let capture = &doc["impulse"];
            assert_eq!(capture["removed_frames"], declared);
            assert_eq!(capture["stimulus_frame"], 511);
            assert_eq!(capture["capture_frames"], 960);
            for row in capture["outputs"].as_array().unwrap() {
                assert_eq!(row["arrival"], row["peak"]);
                assert_eq!(row["arrival"]["frame"], frame);
                assert_eq!(row["arrival"]["amplitude"], -0.5);
                assert_eq!(row["arrival"]["delay_frames"], residual);
            }
            let svg = "case-1-impulse.svg";
            assert_eq!(doc["artifacts"]["plots"][0]["svg"], svg);
            let trace = std::fs::read_to_string(dir.path().join(svg)).unwrap();
            roxmltree::Document::parse(&trace).unwrap();
            for (pointer, value) in [
                ("/impulse/outputs/0/arrival", Value::Null),
                ("/impulse/outputs/1/status", json!("below_threshold")),
                ("/artifacts/plots/0/svg", json!("case-1-spectrum.svg")),
                ("/probe/threshold", json!(0)),
            ] {
                let mut bad = doc.clone();
                *bad.pointer_mut(pointer).unwrap() = value;
                assert!(!MEASURE.is_valid(&bad), "{pointer}");
            }
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn impulse_distinguishes_echoes_from_ringing_and_keeps_unfitted_events() {
    for (variant, ms, count, reason) in [
        ("echo", "1600", 7, Value::Null),
        ("echo-inverted", "1600", 7, Value::Null),
        ("echo", "600", 3, json!("insufficient_repeats")),
        ("multitap", "600", 4, json!("irregular_spacing")),
        ("lowpass", "600", 1, json!("ambiguous_cluster")),
        ("zero", "600", 1, json!("insufficient_repeats")),
    ] {
        let path = format!("target/fixtures/{variant}/plughost-test-delay.vst3");
        let mut cmd = measure(&path, "impulse");
        cmd.args([
            "--measure-ms",
            ms,
            "--settle-ms",
            "0",
            "--offset-frames",
            "511",
            "--threshold",
            "0.001",
            "--block-frames",
            "127",
        ]);
        let dir = tempfile::tempdir().unwrap();
        let (doc, settings) = artifacts::capture(&mut cmd, dir.path(), 0, MEASURE_SCHEMA);
        assert_eq!(settings["points"][0]["probe"], doc["probe"]);
        let delay = if variant.starts_with("echo") { 37 } else { 0 };
        assert_eq!(doc["impulse"]["removed_frames"], delay);
        let svg = std::fs::read_to_string(dir.path().join("case-1-impulse.svg")).unwrap();
        roxmltree::Document::parse(&svg).unwrap();
        assert_eq!(svg.matches("class=\"tap\"").count(), 2 * count);
        assert_eq!(svg.contains("decay-fit"), reason.is_null());
        for row in doc["impulse"]["outputs"].as_array().unwrap() {
            let echoes = &row["echoes"];
            let events = echoes["events"].as_array().unwrap();
            assert_eq!(events.len(), count);
            assert_eq!(events[0]["kind"], "prompt");
            assert_eq!(events[0]["frame"], 511);
            assert_eq!(echoes["unavailable"], reason);
            if delay == 37 {
                assert_eq!(echoes["capture_limited"], true);
                assert_eq!(events[1]["delay_frames"], 12000);
                assert_eq!(events[1]["delay_ms"], 250.0);
                assert_eq!(events[1]["gain"], 0.5);
            }
            let fit = &echoes["fit"];
            if reason.is_null() {
                let gain = if variant == "echo" { 0.6 } else { -0.6 };
                assert_eq!(fit["observations"], 6);
                assert_eq!(fit["spacing_frames"], 12000.0);
                assert!((fit["repeat_gain"].as_f64().unwrap() - gain).abs() < 1e-7);
                assert!((fit["decay_db_per_repeat"].as_f64().unwrap() + 4.4369749923).abs() < 1e-6);
            } else {
                assert!(fit.is_null());
            }
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn impulse_missing_arrival_and_invalid_audio_are_not_zero_delay() {
    let muted = json_report(
        measure(VST, "impulse").args(["--set-normalized", "Gain=0"]),
        0,
    );
    let row = &muted["impulse"]["outputs"][0];
    assert_eq!(row["status"], "below_threshold");
    assert!(row["arrival"].is_null() && row["peak"].is_null());
    let invalid = json_report(
        measure(
            "target/fixtures/infinity/plughost-test-delay.vst3",
            "impulse",
        )
        .args(["--settle-ms", "0"]),
        1,
    );
    assert_eq!(invalid["impulse"]["outputs"][0]["status"], "detected");
    assert_eq!(invalid["impulse"]["outputs"][1]["status"], "invalid_audio");
}

#[test]
#[ignore = "requires native fixtures"]
fn default_noise_withholds_uncertain_delay_but_preserves_phase() {
    let mut report = json_report(
        &mut measure("target/fixtures/hidden37/plughost-test-delay.vst3", "noise"),
        0,
    );
    assert!(
        report["spectrum"]["estimator"]["min_delay_coherence"]
            .as_f64()
            .unwrap()
            > 0.9999
    );
    let b = &mut report["spectrum"]["outputs"][0]["response"][100];
    assert_eq!(b["frequency_hz"], 1000.);
    assert!(b["phase_rad"].is_number());
    assert_eq!(b["timing_unavailable"], "uncertain_delay");
    assert!(b["group_delay_seconds"].is_null());
    b["group_delay_seconds"] = json!(0.);
    assert!(!MEASURE.is_valid(&report));
}

#[test]
#[ignore = "requires native fixtures"]
fn pink_noise_replays_the_default_seed_and_spectrum_through_unity() {
    let mut cmd = measure(VST, "noise");
    cmd.args([
        "--color",
        "pink",
        "--level-dbfs-rms",
        "-18",
        "--settle-ms",
        "0",
        "--measure-ms",
        "10000",
    ]);
    let dir = tempfile::tempdir().unwrap();
    let (report, settings) = artifacts::capture(&mut cmd, dir.path(), 0, MEASURE_SCHEMA);
    let stimulus = &report["stimulus"];
    assert_eq!(settings["points"][0]["stimulus"], *stimulus);
    assert_eq!(stimulus["normalization"], json!({"start":0,"end":480000}));
    let levels = &stimulus["levels"];
    close(&levels["rms_dbfs"], -18.0);
    close(&levels["peak_dbfs"], -2.9886);
    let crest = 20.0 * (levels["peak"].as_f64().unwrap() / levels["rms"].as_f64().unwrap()).log10();
    close(&stimulus["crest_db"], crest);
    for i in 0..2 {
        assert_eq!(report["channels"][i]["output"], *levels);
        assert_eq!(
            report["spectrum"]["outputs"][i]["spectrum"],
            report["spectrum"]["input"]
        );
    }
    assert_eq!(report["probe"]["seed"], 42);
    let replay = json_report(
        measure(VST, "noise").args([
            "--color",
            "pink",
            "--seed",
            "42",
            "--block-frames",
            "127",
            "--settle-ms",
            "0",
            "--measure-ms",
            "10000",
        ]),
        0,
    );
    assert_eq!(replay["stimulus"], *stimulus);
    let svg = std::fs::read_to_string(dir.path().join("case-1-spectrum.svg")).unwrap();
    for label in ["coherence", "gain", "dB", "Phase (rad)", "Group delay (ms)"] {
        assert!(svg.to_lowercase().contains(&label.to_lowercase()));
    }
    let spectrum = &report["spectrum"];
    assert_eq!(
        spectrum["estimator"]["phase"]["latency_removed_frames"],
        480
    );
    let bins = &spectrum["outputs"][0]["response"];
    assert_eq!(bins[0]["timing_unavailable"], "no_transfer");
    assert_eq!(bins[1000]["phase_rad"], 0.);
    assert_eq!(bins[1000]["group_delay_seconds"], 0.);
    let mut invalid = report.clone();
    invalid["spectrum"]["outputs"][0]["response"][0]["phase_rad"] = json!(0);
    assert!(!MEASURE.is_valid(&invalid));
    let mut invalid = report.clone();
    invalid["spectrum"]["outputs"][0]["response"][1000]["coherence"] = json!(0.1);
    assert!(!MEASURE.is_valid(&invalid));
    let mut invalid = report;
    invalid["stimulus"]["sample_sha256"] = json!("unknown");
    assert!(!MEASURE.is_valid(&invalid));
    let unsafe_level = json_report(measure(VST, "noise").args(["--level-dbfs-rms", "-1"]), 2);
    assert_eq!(unsafe_level["error"]["kind"], "invalid_level");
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

fn spectrum(bundle: &str) -> Command {
    let mut cmd = measure(bundle, "spectrum");
    cmd.args([
        "--fft-length",
        "4800",
        "--overlap-frames",
        "0",
        "--window",
        "rectangular",
        "--settle-ms",
        "0",
        "--measure-ms",
        "1000",
    ]);
    cmd
}

#[test]
#[ignore = "requires native fixtures"]
fn spectrum_calibrates_the_default_tone_and_both_half_gain_outputs() {
    let mut cmd = spectrum(VST);
    cmd.args(["--set-normalized", "Gain=0.5"]);
    let human = run(&mut cmd, 0);
    for unit in ["dBFS peak", "dBFS/Hz", "dBFS RMS"] {
        assert!(human.contains(unit), "{human}");
    }

    let dir = tempfile::tempdir().unwrap();
    let (doc, settings) = artifacts::capture(&mut cmd, dir.path(), 0, MEASURE_SCHEMA);
    assert_eq!(
        doc["probe"],
        json!({"type":"tone", "frequency_hz":1000.0, "level_dbfs_peak":-18.0})
    );
    assert_eq!(
        doc["fft"],
        json!({
            "sample_rate_hz":48000, "frames":{"start":0, "end":48000}, "window":"rectangular",
            "fft_length":4800, "bin_spacing_hz":10.0, "overlap_frames":0, "segments":10,
            "band_hz":[0.0,24000.0], "edge_policy":"inclusive_centers", "coherent_gain":1.0,
            "noise_bandwidth_hz":10.0
        })
    );
    let points = settings["points"].as_array().unwrap();
    assert_eq!(points.len(), 1);
    assert_eq!(points[0]["rendered"], true);
    assert_eq!(points[0]["probe"], doc["probe"]);
    assert_eq!(points[0]["fft"], doc["fft"]);

    // The sine occupies bin 100. Mean square is half its squared peak, spread over 10 Hz.
    let input = &doc["spectrum"]["input"];
    assert_eq!(input["bins"].as_array().unwrap().len(), 2401);
    let tone = &input["bins"][100];
    assert_eq!(tone["bin"], 100);
    assert_eq!(tone["frequency_hz"], 1000.0);
    close(&tone["peak_dbfs"], -18.0);
    close(&tone["density_dbfs_per_hz"], -31.0103);
    close(&input["band_rms_dbfs"], -21.0103);
    for (i, channel) in ["left", "right"].into_iter().enumerate() {
        let output = &doc["spectrum"]["outputs"][i];
        assert_eq!(output["channel"], channel);
        let trace = &output["spectrum"];
        for key in ["peak_dbfs", "density_dbfs_per_hz"] {
            close(
                &trace["bins"][100][key],
                tone[key].as_f64().unwrap() - 6.0206,
            );
        }
        close(
            &trace["band_rms_dbfs"],
            input["band_rms_dbfs"].as_f64().unwrap() - 6.0206,
        );
    }

    assert_eq!(
        doc["artifacts"]["plots"],
        json!([{"case_index":1, "svg":"case-1-spectrum.svg"}])
    );
    let svg = std::fs::read_to_string(dir.path().join("case-1-spectrum.svg")).unwrap();
    let plot = roxmltree::Document::parse(&svg).unwrap();
    let labels = plot
        .descendants()
        .filter(|node| node.has_tag_name("text"))
        .filter_map(|node| node.text())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(labels.contains("dBFS/Hz"), "{labels}");
    assert!(labels.replace("dBFS/Hz", "").contains("Hz"), "{labels}");
    let labels = labels.to_ascii_lowercase();
    for label in ["input", "output"] {
        assert!(labels.contains(label), "{labels}");
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn spectrum_includes_both_band_edges_and_rejects_malformed_artifacts() {
    let dir = tempfile::tempdir().unwrap();
    let (mut doc, mut settings) = artifacts::capture(
        spectrum(VST).args([
            "--band-from-hz",
            "990",
            "--band-to-hz",
            "1010",
            "--set-normalized",
            "Gain=0",
        ]),
        dir.path(),
        0,
        MEASURE_SCHEMA,
    );
    assert_eq!(doc["fft"]["band_hz"], json!([990.0, 1010.0]));
    let bins = doc["spectrum"]["input"]["bins"].as_array().unwrap();
    assert_eq!(bins.len(), 3);
    for (bin, index) in bins.iter().zip(99..=101) {
        assert_eq!(bin["bin"], index);
        assert_eq!(bin["frequency_hz"], f64::from(index * 10));
    }
    let muted = &doc["spectrum"]["outputs"][0]["spectrum"];
    assert!(muted["band_rms_dbfs"].is_null());
    let muted_bins = muted["bins"].as_array().unwrap();
    assert_eq!(muted_bins.len(), bins.len());
    for bin in muted_bins {
        assert!(bin["peak_dbfs"].is_null() && bin["density_dbfs_per_hz"].is_null());
    }

    settings["points"][0]["fft"]["fft_length"] = json!(4799);
    let schema = contract::validator(include_str!("../../docs/src/settings-v1.schema.json"));
    assert!(!schema.is_valid(&settings));
    for (path, value) in [
        ("/probe", json!({"type":"silence"})),
        ("/fft/segments", json!(0)),
        ("/fft/band_hz", json!([990.0])),
        ("/spectrum/input/bins/0/density_dbfs_per_hz", json!("-inf")),
        ("/spectrum/outputs/0/channel", json!("center")),
        ("/spectrum/outputs/0/spectrum", Value::Null),
        ("/artifacts/plots/0/svg", json!("case-1-transfer.svg")),
    ] {
        let mut bad = doc.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(!MEASURE.is_valid(&bad), "{path}");
    }
    let mut bad = doc.clone();
    bad["spectrum"]["input"]["bins"][0]["extra"] = json!(true);
    assert!(!MEASURE.is_valid(&bad));

    // Check the pairing independently of the plot link.
    doc.as_object_mut().unwrap().remove("artifacts");
    MEASURE.validate(&doc).unwrap();
    for key in ["fft", "spectrum"] {
        let mut bad = doc.clone();
        bad.as_object_mut().unwrap().remove(key);
        assert!(!MEASURE.is_valid(&bad), "missing {key}");
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn spectrum_plot_does_not_belong_to_plain_tones_or_curves() {
    let curve = include_str!("../../docs/src/curve-v1.schema.json");
    for (args, schema) in [
        (&["tone"][..], MEASURE_SCHEMA),
        (&["response", "--frequencies-hz=1000"], curve),
        (&["transfer", "--levels-dbfs-peak=-18"], curve),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (mut doc, _) = artifacts::capture(
            Command::new(DSPR).args(["measure", VST]).args(args),
            dir.path(),
            0,
            schema,
        );
        doc["artifacts"]["plots"] = json!([{"case_index":1, "svg":"case-1-spectrum.svg"}]);
        assert!(!contract::validator(schema).is_valid(&doc), "{args:?}");
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn spectrum_omits_only_the_non_finite_channel_trace() {
    let mut doc = json_report(
        spectrum("target/fixtures/infinity/plughost-test-delay.vst3").args([
            "--band-from-hz",
            "990",
            "--band-to-hz",
            "1010",
        ]),
        1,
    );
    assert_eq!(doc["first_non_finite"]["channel"], "right");
    let outputs = &doc["spectrum"]["outputs"];
    assert_eq!(outputs[0]["channel"], "left");
    assert_eq!(outputs[0]["spectrum"], doc["spectrum"]["input"]);
    assert_eq!(outputs[1], json!({"channel":"right", "spectrum":null}));
    doc["spectrum"]["outputs"][1]["spectrum"] = outputs[0]["spectrum"].clone();
    assert!(!MEASURE.is_valid(&doc));
}

#[test]
#[ignore = "requires native fixtures"]
fn spectrum_rejected_before_render_has_no_traces_or_plot() {
    let dir = tempfile::tempdir().unwrap();
    let (doc, settings) = artifacts::capture(
        spectrum(VST).args(["--set-normalized", "0=0.5", "--set-normalized", "6=0.5"]),
        dir.path(),
        2,
        MEASURE_SCHEMA,
    );
    assert_eq!(doc["error"]["kind"], "readback_mismatch");
    assert_eq!(settings["points"][0]["rendered"], false);
    assert_eq!(settings["points"][0].get("fft"), doc.get("fft"));
    assert!(doc.get("channels").is_none());
    assert!(doc.get("spectrum").is_none());
    assert!(doc["artifacts"].get("plots").is_none());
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
fn normalized_override_rejects_a_transient_display_change() {
    let doc = json_report(
        measure(
            "target/fixtures/level-display-drift/plughost-test-delay.vst3",
            "silence",
        )
        .args(["--set-normalized", "Level=0.25"]),
        2,
    );
    assert_eq!(doc["error"]["kind"], "readback_mismatch");
    let level = parameter(&doc["parameters"], 1);
    assert_eq!(level["display"], "25.000 units");
    assert_eq!(
        level["first_mismatch"],
        json!({
            "processed_frames":512, "effective_normalized":0.25, "display":"50.000 units"
        })
    );
}

#[test]
#[ignore = "requires native fixtures"]
fn modulation_rejects_transient_drift_without_edits_and_keeps_audio_evidence() {
    for (fixture, id, title) in [("level-drift", 1, "Level"), ("drift", 0, "Gain")] {
        let path = format!("target/fixtures/{fixture}/plughost-test-delay.vst3");
        let doc = json_report(&mut measure(&path, "modulation"), 2);
        assert_eq!(doc["error"]["kind"], "readback_mismatch");
        let message = doc["error"]["message"].as_str().unwrap();
        assert!(message.contains(title) && message.contains("512 processed frames"));
        let control = parameter(&doc["parameters"], id);
        assert!(control.get("setting").is_none());
        assert_eq!(control["effective_normalized"], 1.0); // restored during settling
        let outputs = &doc["modulation"]["outputs"];
        assert!(outputs[0]["points"][0]["amplitude_peak"].is_number());
        if fixture == "drift" {
            assert_eq!(doc["first_non_finite"]["raw_frame"], 487);
            assert_eq!(outputs[1]["points"], json!([]));
        } else {
            assert!(doc["first_non_finite"].is_null());
        }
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
    let path = install_delay_fixture(&dir, VST);
    let fingerprint = || {
        let doc = json_report(&mut measure(path.to_str().unwrap(), "tone"), 0);
        doc["plugin"]["binary_sha256"].as_str().unwrap().to_owned()
    };
    // Keep the original executable open across the rebuild, as another reader might.
    let _original = std::fs::File::open(path.join("Contents/MacOS/plughost-test-delay")).unwrap();
    let before = fingerprint();
    install_delay_fixture(&dir, VST37);
    assert_ne!(before, fingerprint());
}
