use super::{DSPR, MIXED, VST, measure, output, report};
use assert_cmd::Command;
use serde_json::Value;
use std::time::Instant;

fn timeout(doc: &Value, stage: &str, start: Instant, limit_ms: u128) {
    assert_eq!(doc["error"]["kind"], "helper_timeout");
    assert_elapsed(doc, stage, start, limit_ms);
}

fn assert_elapsed(doc: &Value, stage: &str, start: Instant, limit_ms: u128) {
    let message = doc["error"]["message"].as_str().unwrap();
    assert!(message.contains(stage), "{message}");
    let elapsed = message
        .split_once("after ")
        .and_then(|(_, text)| text.split_once(" ms"))
        .and_then(|(ms, _)| ms.parse::<u128>().ok())
        .unwrap_or_else(|| panic!("missing elapsed time: {message}"));
    assert!(
        (limit_ms..=start.elapsed().as_millis()).contains(&elapsed),
        "{message}"
    );
}

#[test]
#[ignore = "requires native fixtures"]
fn inspection_waits_for_the_explicit_startup_budget_and_reports_elapsed_time() {
    let start = Instant::now();
    let doc = report(
        Command::new(DSPR).args([
            "--startup-timeout-ms",
            "3000",
            "inspect",
            "target/fixtures/plughost-test-hang-on-scan.vst3",
        ]),
        3,
    );
    timeout(&doc, "inspection", start, 3000);
}

#[test]
#[ignore = "requires native fixtures"]
fn slow_layout_preparation_gets_the_startup_budget_only_during_inspection() {
    let bundle = "target/fixtures/slow-prepare/plughost-test-delay.vst3";
    let start = Instant::now();
    let doc = report(Command::new(DSPR).args(["inspect", bundle]), 3);
    timeout(&doc, "inspection", start, 2000);

    let doc = report(
        Command::new(DSPR).args(["inspect", bundle, "--startup-timeout-ms", "12000"]),
        0,
    );
    assert_eq!(doc["effects"][0]["layout_probes"]["stereo"], "supported");

    let (doc, start) = render_timeout(bundle, &[], 5);
    timeout(&doc, "render", start, 2000);
}

#[test]
#[ignore = "requires native fixtures"]
fn delayed_load_times_out_by_default_but_can_outlast_the_render_deadline() {
    let bundle = "target/fixtures/plughost-test-slow-load.vst3";
    let start = Instant::now();
    let doc = report(Command::new(DSPR).args(["inspect", bundle]), 3);
    timeout(&doc, "plugin load", start, 2000);

    // This instance takes 5.5 s to load, longer than the entire render budget.
    let doc = measure::json_report(
        Command::new(DSPR).args(["measure", bundle, "tone", "--startup-timeout-ms", "9000"]),
        0,
    );
    assert_eq!(doc["latency_frames"], 480);
}

#[test]
#[ignore = "requires native fixtures"]
fn refused_main_bus_reports_inspection_time_without_changing_exit_or_kind() {
    let start = Instant::now();
    let doc = report(
        Command::new(DSPR).args([
            "inspect",
            MIXED,
            "--class-id",
            "706C7567686F737444656C6179000104",
        ]),
        2,
    );
    assert_eq!(doc["error"]["kind"], "unsupported_effect");
    assert_elapsed(&doc, "inspection", start, 0);
}

#[test]
#[ignore = "requires native fixtures"]
fn refused_au_layouts_report_inspection_time() {
    let start = Instant::now();
    let doc = report(
        Command::new(DSPR).args([
            "inspect",
            "target/fixtures/no-layout/plughost-test-au.component",
        ]),
        2,
    );
    assert_eq!(doc["error"]["kind"], "unsupported_effect");
    assert_elapsed(&doc, "inspection", start, 0);
}

#[test]
#[ignore = "requires native fixtures"]
fn a_crash_during_inspection_is_not_reported_as_a_timeout() {
    let result = output(
        Command::new(DSPR).args([
            "inspect",
            "target/fixtures/read-failure/plughost-test-au.component",
            "--startup-timeout-ms",
            "9000",
        ]),
        3,
    );
    let message = String::from_utf8(result.stderr).unwrap();
    for fragment in ["helper_crashed", "inspection", "after ", " ms"] {
        assert!(message.contains(fragment), "{message}");
    }
}

fn render_timeout(bundle: &str, args: &[&str], seconds: u64) -> (Value, Instant) {
    let mut cmd = Command::new(DSPR);
    cmd.args([
        "measure",
        bundle,
        "tone",
        "--startup-timeout-ms",
        "12000",
        "--json",
    ])
    .args(args);
    let start = Instant::now();
    let result = output(&mut cmd, 3);
    // Time the CLI alone, not concurrent schema compilation or validation.
    assert!(start.elapsed().as_secs() < seconds, "{result:?}");
    let doc = serde_json::from_slice(&result.stdout).unwrap();
    measure::MEASURE.validate(&doc).unwrap();
    (doc, start)
}

#[test]
#[ignore = "requires native fixtures"]
fn startup_budget_does_not_extend_a_stalled_audio_block() {
    let (doc, start) = render_timeout("target/fixtures/plughost-test-hang-in-process.vst3", &[], 5);
    timeout(&doc, "render", start, 2000);
}

#[test]
#[ignore = "requires native fixtures"]
fn startup_budget_does_not_extend_the_deadline_for_responsive_blocks() {
    // The helper replies to each of 2.4 million single-frame requests, so
    // only the overall watchdog can stop this render in time.
    let (doc, start) = render_timeout(VST, &["--block-frames", "1", "--measure-ms", "50000"], 10);
    timeout(&doc, "render deadline", start, 5000);
}
