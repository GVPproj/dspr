use super::*;

const ROUNDED: &str = "target/fixtures/rounded/plughost-test-delay.vst3";
static PROBE: LazyLock<Validator> =
    LazyLock::new(|| contract::validator(include_str!("../../docs/src/probe-v1.schema.json")));

fn probe(plugin: &str, args: &[&str], exit: i32) -> Value {
    let mut cmd = Command::new(DSPR);
    cmd.args(["probe", plugin, "--json"]).args(args);
    let doc: Value = serde_json::from_str(&run(&mut cmd, exit)).unwrap();
    PROBE.validate(&doc).unwrap();
    doc
}

#[test]
#[ignore = "requires native fixtures"]
fn continuous_rounding_is_not_a_declared_step_or_a_successful_measurement() {
    let legacy = probe(ROUNDED, &["--set", "Level=3.75 units"], 0);
    assert!(legacy["samples"][0].get("retry").is_none());
    let mut doc = probe(
        ROUNDED,
        &[
            "--suggest-retry",
            "--set",
            "Level=3.75 units",
            "--set-normalized",
            "Level=0.038",
        ],
        0,
    );
    let a = &doc["samples"][0];
    assert_eq!(a["control"]["discrete"], false);
    assert_eq!(a["control"]["units"], "units");
    assert_eq!(a["setting"]["request"], "Level=3.75 units");
    assert_eq!(a["setting"]["resolved_normalized"], 0.0375);
    assert_eq!(a["setting"]["quantized"], false);
    assert_eq!(a["resolved_display"], "3.750 units");
    assert_eq!(
        a["initial"],
        json!({"processed_frames":0, "effective_normalized":0.038, "display":"3.800 units"})
    );
    assert_eq!(a["first_mismatch"], a["initial"]);
    assert_eq!(a["retry"], json!({"normalized":0.038,"verified_sample":2}));
    let single = probe(
        ROUNDED,
        &["--suggest-retry", "--set", "Level=3.75 units"],
        0,
    );
    assert_eq!(
        single["samples"][0]["retry"],
        json!({"normalized":0.038,"verified_sample":null})
    );
    assert!(doc["samples"][1].get("retry").is_none());
    for (index, name) in ["left", "right"].iter().enumerate() {
        let channel = &a["channels"][index];
        assert_eq!(channel["channel"], *name);
        assert_eq!(channel["output"]["silent"], true);
        assert_eq!(channel["non_finite_count"], 0);
    }
    assert!(a["first_change"].is_null());
    let b = &doc["samples"][1];
    assert_eq!(
        parameter(&b["starting_parameters"], 1)["effective_normalized"],
        1.0
    );
    assert_eq!(b["same_initial_as"], 1);
    assert!(b["first_mismatch"].is_null());
    let rejected = measure::json_report(
        Command::new(DSPR).args(["measure", ROUNDED, "silence", "--set", "Level=3.75 units"]),
        2,
    );
    assert_eq!(rejected["error"]["kind"], "readback_mismatch");
    assert_eq!(rejected["plugin"], a["plugin"]);
    assert_eq!(
        parameter(&rejected["parameters"], 1)["first_mismatch"],
        a["initial"]
    );
    doc["samples"][0]["initial"]["processed_frames"] = json!(512);
    assert!(!PROBE.is_valid(&doc));
}

#[test]
#[ignore = "requires native fixtures"]
fn identical_labels_are_not_evidence_of_identical_positions() {
    let doc = probe(
        VST,
        &["--set", "Gain=25.0001 units", "--set", "Gain=25 units"],
        0,
    );
    let samples = &doc["samples"];
    assert_eq!(samples[0]["resolved_display"], "25.000 units");
    assert_eq!(samples[0]["first_mismatch"]["processed_frames"], 0);
    assert_ne!(
        samples[0]["initial"]["effective_normalized"],
        samples[1]["initial"]["effective_normalized"]
    );
    assert_eq!(samples[1]["same_display_as"], 1);
    assert!(samples[1]["same_initial_as"].is_null());
}

#[test]
#[ignore = "requires native fixtures"]
fn mapping_uses_native_values_and_separates_declared_choices() {
    let mut doc = probe(
        MULTI,
        &[
            "--class-id",
            DELAY37_ID,
            "--set-normalized",
            "Gain=1",
            "--set-normalized",
            "Selector=0.34",
            "--set",
            "Gain=25 units",
            "--set",
            "Selector=Bravo",
            "--set-normalized",
            "Gain=0",
        ],
        0,
    );
    let samples = &doc["samples"];
    assert_eq!(samples[0]["plugin"]["class_id"], DELAY37_ID);
    assert_eq!(samples[2]["setting"]["resolved_normalized"], 0.5);
    assert_eq!(samples[2]["resolved_plain"], 25.0);
    assert_eq!(samples[2]["linear_reference"], 50.0);
    assert!(samples[4]["linear_reference"].is_null());
    let selector = &samples[1];
    assert_eq!(selector["control"]["intervals"], 5);
    assert_eq!(selector["control"]["choices"][2]["label"], "Charlie");
    assert_eq!(selector["setting"]["quantized"], true);
    assert_eq!(selector["initial"]["effective_normalized"], 0.4);
    assert_eq!(selector["initial"]["display"], "Charlie");
    assert_eq!(samples[3]["initial"]["display"], "Bravo");
    doc["samples"][0]["plugin"]
        .as_object_mut()
        .unwrap()
        .remove("binary_sha256");
    assert!(!PROBE.is_valid(&doc));
}

#[test]
#[ignore = "requires native fixtures"]
fn transient_position_and_display_changes_survive_recovery() {
    for (variant, value, label) in [
        ("level-drift", 0.0625, "6.250 units"),
        ("level-display-drift", 0.25, "50.000 units"),
    ] {
        let doc = probe(
            &format!("target/fixtures/{variant}/plughost-test-delay.vst3"),
            &["--set-normalized", "Level=0.25"],
            0,
        );
        let s = &doc["samples"][0];
        assert_eq!(s["initial"]["effective_normalized"], 0.25);
        assert_eq!(s["first_change"], s["first_mismatch"]);
        assert_eq!(
            s["first_mismatch"],
            json!({"processed_frames":512,"effective_normalized":value,"display":label})
        );
        assert_eq!(
            s["final_readback"],
            json!({"processed_frames":4837,"effective_normalized":0.25,"display":"25.000 units"})
        );
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn a_small_change_with_an_unchanged_label_is_still_drift() {
    let doc = probe(
        "target/fixtures/level-drift/plughost-test-delay.vst3",
        &["--set-normalized", "Level=0.000001"],
        0,
    );
    let sample = &doc["samples"][0];
    assert_eq!(sample["initial"]["effective_normalized"], 1e-6);
    assert_eq!(
        sample["first_mismatch"],
        json!({
            "processed_frames":512, "effective_normalized":2.5e-7, "display":"0.000 units"
        })
    );
    assert_eq!(sample["first_mismatch"], sample["first_change"]);
}

#[test]
#[ignore = "requires native fixtures"]
fn missing_readback_bad_audio_and_host_failure_do_not_pass() {
    let args = ["--set-normalized", "Gain=0.5"];
    let missing = probe(
        "target/fixtures/unreadable/plughost-test-delay.vst3",
        &["--set-normalized", "Level=0.5"],
        2,
    );
    let s = &missing["samples"][0];
    assert_eq!(s["first_unavailable_frame"], 0);
    assert!(s["first_mismatch"]["effective_normalized"].is_null());
    let drift = probe("target/fixtures/drift/plughost-test-delay.vst3", &args, 1);
    assert_eq!(drift["samples"][0]["first_non_finite"]["raw_frame"], 487);
    assert_eq!(drift["samples"][0]["channels"][1]["non_finite_count"], 1);
    assert!(drift["samples"][0]["channels"][1]["output"].is_null());
    assert_eq!(
        drift["samples"][0]["first_mismatch"]["processed_frames"],
        512
    );
    let crash = probe(
        "target/fixtures/plughost-test-crash-in-process.vst3",
        &args,
        3,
    );
    assert_eq!(crash["error"]["kind"], "helper_crashed");
    let unknown = probe(VST, &["--set-normalized", "Missing=0.5"], 2);
    assert_eq!(unknown["error"]["kind"], "invalid_parameter");
    let au = probe(AU, &args, 0);
    assert_eq!(au["samples"][0]["initial"]["effective_normalized"], 0.5);
    assert!(au["samples"][0]["initial"]["display"].is_null());
}
