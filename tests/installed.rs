//! Exercise the extracted release, not Cargo’s test binary.
#[path = "support/contract.rs"]
mod contract;
#[path = "support/plot.rs"]
mod plot;

use jsonschema::Validator;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[test]
#[ignore = "requires the isolated macOS install and fixtures staged by cargo xtask verify-release"]
fn installed_cli_and_embedded_helper() {
    let work = PathBuf::from(std::env::var_os("DSPR_REHEARSAL").expect("missing rehearsal root"))
        .canonicalize()
        .unwrap();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .canonicalize()
        .unwrap();
    assert!(!work.starts_with(repo), "stage outside the checkout");
    let bin = work.join("install/bin/dspr");
    let run = work.join("run");
    fs::create_dir(&run).unwrap();
    let invoke = |args: &[&str], exit: i32| {
        println!("{} {} (expect {exit})", bin.display(), args.join(" "));
        let result = Command::new(&bin)
            .current_dir(&run)
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(exit), "{result:?}");
        String::from_utf8(result.stdout).unwrap()
    };
    assert_eq!(
        invoke(&["--version"], 0).trim(),
        concat!("dspr ", env!("CARGO_PKG_VERSION"))
    );
    assert!(invoke(&["--help"], 0).contains("measure"));
    let tone = invoke(&["help", "measure", "tone"], 0);
    check_offline_interface(&work, &tone);
    let catalog = contract::validator(include_str!("../docs/src/catalog-v1.schema.json"));
    let measure = contract::validator(include_str!("../docs/src/measure-v1.schema.json"));
    let suite = contract::validator(include_str!("../docs/src/test-v1.schema.json"));
    let settings = contract::validator(include_str!("../docs/src/settings-v1.schema.json"));
    let report = |args: &[&str], exit, schema: &Validator| {
        let stdout = invoke(args, exit);
        let doc: Value = serde_json::from_str(&stdout).unwrap();
        schema.validate(&doc).unwrap();
        doc
    };
    let test = |name: &str, plugin: &str, dir: &str, exit: i32| {
        let file = format!("../examples/{name}.yaml");
        let args = [
            "test",
            &file,
            "--plugin",
            plugin,
            "--artifacts",
            dir,
            "--json",
        ];
        let doc = report(&args, exit, &suite);
        assert_eq!(doc["exit_code"], exit);
        let read = |file| fs::read(run.join(dir).join(file)).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&read("report.json")).unwrap(),
            doc
        );
        settings
            .validate(&serde_json::from_slice(&read("settings.json")).unwrap())
            .unwrap();
        doc
    };

    let scan = report(&["scan", "../fixtures", "--json"], 0, &catalog);
    for (name, format) in [
        ("plughost-test-delay.vst3", "vst3"),
        ("plughost-test-au.component", "audio-unit"),
    ] {
        let plugin = format!("../fixtures/{name}");
        let bundle = json!(work.join("fixtures").join(name));
        assert!(
            scan["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["bundle"] == bundle)
        );
        let info = report(&["inspect", &plugin, "--json"], 0, &catalog);
        assert_eq!(info["bundle"], bundle);
        assert_eq!(info["format"], format);
        for probe in ["tone", "silence"] {
            let doc = report(&["measure", &plugin, probe, "--json"], 0, &measure);
            check_probe(&doc, &bundle, probe);
        }
        let good = test("regression", &plugin, format, 0);
        for i in 0..2 {
            let gain = good["results"][0]["assertions"][i]["actual"]
                .as_f64()
                .unwrap();
            assert!((gain + 6.0).abs() <= 0.01);
        }
        let dir = format!("changed-{format}");
        let changed = test("regression", &format!("../changed/{name}"), &dir, 1);
        check_failure(&changed, &run.join(dir));
    }
    for (name, fixture) in [("response", "lowpass"), ("transfer", "compressor")] {
        let plugin = format!("../fixtures/{fixture}/plughost-test-delay.vst3");
        let doc = test(name, &plugin, name, 0);
        let svg = doc["artifacts"]["plots"][0]["svg"].as_str().unwrap();
        plot::check(
            &doc["results"][0],
            &fs::read_to_string(run.join(name).join(svg)).unwrap(),
        );
    }
}

fn check_offline_interface(work: &Path, tone: &str) {
    let prefix = work.join("install");
    let command = |program: &str, args: &[&str]| {
        let output = Command::new(program)
            .args(args)
            .env_clear()
            .env("HOME", work)
            .env("TERM", "xterm")
            .env(
                "PATH",
                format!("{}/bin:/usr/bin:/bin:/usr/sbin:/sbin", prefix.display()),
            )
            .current_dir(&prefix)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let man = command(
        "bash",
        &[
            "-o",
            "pipefail",
            "-c",
            r#"
        test "$(command -v dspr)" = "$PWD/bin/dspr" || exit 1
        if command -v node; then exit 1; fi
        MANPAGER=cat man -M "$PWD/share/man" 1 dspr-measure-tone | col -b
    "#,
        ],
    );
    let reference = fs::read_to_string("target/docs/markdown/commands.md").unwrap();
    let (_, section) = reference.split_once("## dspr measure tone\n").unwrap();
    let web = section.split("\n## ").next().unwrap();
    for text in [tone, &man, web] {
        assert!(
            text.contains("dspr measure <PLUGIN> tone [OPTIONS]"),
            "{text}"
        );
        let (_, option) = text.split_once("--frequency-hz").expect("frequency option");
        assert!(
            option
                .split("--")
                .next()
                .unwrap()
                .contains("[default: 1000]"),
            "{text}"
        );
    }
    command("expect", &["-c", include_str!("support/completion.exp")]);
}

fn check_probe(doc: &Value, bundle: &Value, probe: &str) {
    assert_eq!(&doc["plugin"]["bundle"], bundle);
    assert_eq!(doc["probe"]["type"], probe);
    assert_eq!(doc["tool_version"], env!("CARGO_PKG_VERSION"));
    let version = doc["host_version"]
        .as_str()
        .unwrap()
        .strip_prefix("plughost ")
        .unwrap();
    for package in ["plughost", "plughost-helper"] {
        let pin = format!("{package} = {{ version = \"={version}\"");
        assert!(
            include_str!("../Cargo.toml")
                .lines()
                .any(|line| line.starts_with(&pin)),
            "{package} not pinned to {version}"
        );
    }
    let channels = doc["channels"].as_array().unwrap();
    assert_eq!(channels.len(), 2);
    for channel in channels {
        if probe == "tone" {
            assert!(channel["gain_db"].as_f64().unwrap().abs() <= 0.01);
        } else {
            assert_eq!(channel["output"]["rms"], 0.0);
        }
    }
}

fn check_failure(changed: &Value, dir: &Path) {
    assert_eq!(changed["results"][1]["status"], "pass");
    for i in 0..2 {
        let check = &changed["results"][0]["assertions"][i];
        assert_eq!(check["status"], "fail");
        assert!((check["signed_error"].as_f64().unwrap() - 1.0).abs() <= 0.01);
    }
    let audio = changed["artifacts"]["audio"].as_array().unwrap();
    assert_eq!(audio.len(), 1);
    for side in ["input", "output"] {
        let file = audio[0][side].as_str().unwrap();
        assert_eq!(file, format!("case-1-point-1-{side}.wav"));
        let wav = hound::WavReader::open(dir.join(file)).unwrap();
        assert_eq!(wav.spec().channels, 2);
        let latency = changed["results"][0]["observation"]["latency_frames"]
            .as_u64()
            .unwrap();
        let frames = if side == "input" {
            48000
        } else {
            48000 + latency
        };
        assert_eq!(u64::from(wav.duration()), frames);
    }
}
