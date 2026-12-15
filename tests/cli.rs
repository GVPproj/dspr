use std::process::Command;

fn run(args: &[&str], expected: i32) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_dspr"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(expected), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn help_is_available_without_a_host() {
    let top = run(&["--help"], 0);
    assert!(top.contains("scan") && top.contains("inspect"));
    let scan = run(&["scan", "--help"], 0);
    for fragment in ["[DIR]", "--json", "system", "user", "without loading"] {
        assert!(scan.contains(fragment), "{scan}");
    }
    let inspect = run(&["inspect", "--help"], 0);
    for fragment in ["<PLUGIN>", "--class-id", "--json", "helper"] {
        assert!(inspect.contains(fragment), "{inspect}");
    }
}

fn error(args: &[&str], kind: &str) {
    let report: serde_json::Value = serde_json::from_str(&run(args, 2)).unwrap();
    assert_eq!(report["version"], 1);
    assert_eq!(report["error"]["kind"], kind);
    assert!(!report["error"]["message"].as_str().unwrap().is_empty());
}

#[test]
fn rejects_bad_requests_as_one_json_document() {
    error(&["inspect", "--json"], "usage");
    error(&["scan", "a", "b", "--json"], "usage");
    error(&["inspect", "test.clap", "--json"], "unsupported_format");
}

#[cfg(not(all(feature = "hosting", target_os = "macos", target_arch = "aarch64")))]
#[test]
fn disabled_host_does_not_pretend_to_find_no_plugins() {
    error(&["scan", "--json"], "no_host");
    error(&["inspect", "local.component", "--json"], "no_host");
}
