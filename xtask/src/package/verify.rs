use super::{build, check_binary, check_files, run, version, write_support};
use crate::{Result, lint, output};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use walkdir::WalkDir;

pub fn verify(dist: Option<PathBuf>) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let work = temp.path().canonicalize()?;
    if work.starts_with(std::env::current_dir()?) {
        return Err("set TMPDIR outside the checkout".into());
    }
    let revision = output(Command::new("git").args(["rev-parse", "HEAD"]))?;
    let changes = output(Command::new("git").args(["status", "--porcelain"]))?;
    println!(
        "Checkout: {}{}",
        revision.trim(),
        if changes.is_empty() { "" } else { " (dirty)" }
    );
    let os = output(Command::new("sw_vers").arg("-productVersion"))?;
    let rust = output(Command::new("rustc").arg("-Vv"))?;
    if os.trim().split('.').next().unwrap().parse::<u32>()? < 15
        || !rust.contains("host: aarch64-apple-darwin")
        || rust.contains("-nightly")
        || rust.contains("-beta")
    {
        return Err("requires macOS 15+ and native stable Rust".into());
    }
    let cargo = output(Command::new("cargo").arg("-V"))?;
    let clang = output(Command::new("clang").arg("--version"))?;
    println!(
        "macOS {} arm64; {}; {}; {}",
        os.trim(),
        rust.lines().next().unwrap(),
        cargo.trim(),
        clang.lines().next().unwrap_or_default()
    );
    let node = output(Command::new("node").arg("--version"))?;
    if !node.starts_with("v24.") {
        return Err("the documentation check requires Node 24".into());
    }
    print!(
        "Node {node}npm {}",
        output(Command::new("npm").arg("--version"))?
    );

    lint::check()?;
    let dist = match dist {
        Some(path) => path,
        None => {
            let path = work.join("dist");
            build(Some(path.clone()))?;
            path
        }
    };
    install(&dist, &work, &version()?)?;
    project_checks(&work)?;
    println!("Checking the documentation site…");
    for args in [&["ci"][..], &["run", "check"]] {
        run(Command::new("npm").current_dir("docs/site").args(args))?;
    }
    if output(Command::new("git").args(["rev-parse", "HEAD"]))? != revision
        || output(Command::new("git").args(["status", "--porcelain"]))? != changes
    {
        return Err("checkout changed during rehearsal".into());
    }
    temp.close()?;
    if !changes.is_empty() {
        println!("Dirty checkout: rehearsal only, not a release candidate.");
    }
    println!("Local macOS checks passed. Browser Gatekeeper untested; Windows and Linux deferred.");
    Ok(())
}

fn install(dist: &Path, work: &Path, version: &str) -> Result<()> {
    let name = format!("dspr-{version}-macos-arm64");
    let archive = format!("{name}.tar.gz");
    println!("Verifying {}", dist.join(&archive).display());
    let copy = work.join(&archive);
    fs::copy(dist.join(&archive), &copy)?;
    let hash = Sha256::digest(fs::read(&copy)?);
    let sums = fs::read_to_string(dist.join("SHA256SUMS"))?;
    if sums != format!("{hash:x}  {archive}\n") {
        return Err("SHA256SUMS does not match the archive".into());
    }
    println!("Archive SHA-256: {hash:x}");
    fs::write(work.join("SHA256SUMS"), sums)?;
    let mut check = Command::new("shasum");
    check
        .current_dir(work)
        .args(["-a", "256", "-c", "SHA256SUMS"]);
    run(&mut check)?;

    // Generate comparison files separately. Never repair an incomplete install.
    let reference = work.join("expected");
    write_support(&reference, version)?;
    let mut expected = BTreeSet::from([
        name.clone(),
        format!("{name}/bin"),
        format!("{name}/bin/dspr"),
    ]);
    for entry in WalkDir::new(&reference).min_depth(1) {
        let entry = entry?;
        expected.insert(format!(
            "{name}/{}",
            entry.path().strip_prefix(&reference)?.display()
        ));
    }
    let listing = output(
        Command::new("/usr/bin/tar")
            .current_dir(work)
            .args(["-tzf", &archive]),
    )?;
    for path in listing.lines() {
        if !expected.remove(path.trim_end_matches('/')) {
            return Err(format!("unexpected or duplicate archive entry: {path}").into());
        }
    }
    if !expected.is_empty() {
        return Err(format!("missing archive entries: {expected:?}").into());
    }
    run(Command::new("/usr/bin/tar")
        .current_dir(work)
        .args(["-xzf", &archive]))?;
    fs::OpenOptions::new()
        .append(true)
        .open(&copy)?
        .write_all(b"x")?;
    if check
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?
        .code()
        != Some(1)
    {
        return Err("checksum check did not reject the corrupted copy".into());
    }
    let prefix = work.join("install");
    fs::rename(work.join(name), &prefix)?;
    check_files(&prefix, &[work, &std::env::current_dir()?], false)?;
    for entry in WalkDir::new(&reference) {
        let entry = entry?;
        let relative = entry.path().strip_prefix(&reference)?;
        if entry.file_type().is_file()
            && fs::read(entry.path())? != fs::read(prefix.join(relative))?
        {
            return Err(format!("stale installed file: {}", relative.display()).into());
        }
    }
    check_binary(&prefix, version)?;
    println!(
        "Installed CLI SHA-256: {:x}",
        Sha256::digest(fs::read(prefix.join("bin/dspr"))?)
    );
    Ok(())
}

fn project_checks(work: &Path) -> Result<()> {
    run(Command::new("cargo").args(["fmt", "--all", "--check"]))?;
    for (suite, flags) in [
        ("Contributor tools", ["-p", "xtask"].as_slice()),
        ("Portable", &["--no-default-features"]),
        ("Hosting", &["--features", "hosting"]),
    ] {
        run(Command::new("cargo")
            .args(["clippy", "--locked", "--all-targets"])
            .args(flags)
            .args(["--", "-D", "warnings"]))?;
        tests(
            suite,
            Command::new("cargo").args(["test", "--locked"]).args(flags),
        )?;
    }
    for args in [
        &["--example", "reference_tone"][..],
        &["--", "--help"],
        &["--example", "cli_reference", "--", "--check"],
    ] {
        run(Command::new("cargo")
            .args(["run", "--locked", "--no-default-features"])
            .args(args))?;
    }
    println!("Building and testing native fixtures…");
    run(&mut Command::new("scripts/build-fixtures.sh"))?;
    run(Command::new("cargo").args([
        "build",
        "--locked",
        "--features",
        "hosting",
        "--bin",
        "dspr",
        "--example",
        "host_smoke",
    ]))?;
    tests(
        "Native fixtures",
        Command::new("cargo").args([
            "test",
            "--locked",
            "--features",
            "hosting",
            "--test",
            "native_cli",
            "--",
            "--ignored",
        ]),
    )?;
    stage_fixtures(work)?;
    tests(
        "Installed CLI and helper",
        Command::new("cargo").env("DSPR_REHEARSAL", work).args([
            "test",
            "--locked",
            "--test",
            "installed",
            "--",
            "--ignored",
            "--nocapture",
        ]),
    )
}

fn tests(suite: &str, command: &mut Command) -> Result<()> {
    let log = output(command)?;
    let passed: usize = log
        .lines()
        .filter_map(|line| line.strip_prefix("test result: ok. "))
        .filter_map(|s| s.split_whitespace().next()?.parse::<usize>().ok())
        .sum();
    if passed == 0 {
        return Err(format!("no passing tests: {command:?}").into());
    }
    println!("{suite}: {passed} passed");
    Ok(())
}

fn stage_fixtures(work: &Path) -> Result<()> {
    for folder in ["examples", "fixtures", "changed"] {
        fs::create_dir(work.join(folder))?;
    }
    for file in ["regression.yaml", "response.yaml", "transfer.yaml"] {
        let path = Path::new("examples").join(file);
        fs::copy(&path, work.join(&path))?;
    }
    run(Command::new("cp")
        .args([
            "-R",
            "target/fixtures/lowpass",
            "target/fixtures/compressor",
        ])
        .arg(work.join("fixtures")))?;
    for (variant, folder) in [("good", "fixtures"), ("faulty", "changed")] {
        run(Command::new("scripts/build-fixtures.sh")
            .args(["--regression", variant])
            .arg(work))?;
        run(Command::new("cp").current_dir(work).args([
            "-R",
            "regression/plughost-test-delay.vst3",
            "regression/plughost-test-au.component",
            "regression/LICENSE-MIT",
            folder,
        ]))?;
    }
    Ok(())
}

#[cfg(test)]
mod checks {
    use super::*;

    #[test]
    fn rejects_zero_tests_even_when_cargo_succeeds() {
        assert!(
            tests(
                "empty",
                Command::new("echo").arg("test result: ok. 0 passed; 0 failed")
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_corruption_before_extraction_and_preserves_original() {
        let dist = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let name = "dspr-1-macos-arm64.tar.gz";
        let hash = Sha256::digest(b"original");
        fs::write(
            dist.path().join("SHA256SUMS"),
            format!("{hash:x}  {name}\n"),
        )
        .unwrap();
        fs::write(dist.path().join(name), b"changed").unwrap();
        let error = install(dist.path(), work.path(), "1").unwrap_err();
        assert!(error.to_string().contains("SHA256SUMS"));
        assert_eq!(fs::read(dist.path().join(name)).unwrap(), b"changed");
        assert!(!work.path().join("install").exists());
    }
}
