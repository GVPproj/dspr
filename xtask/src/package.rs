//! Local packaging only. The executable keeps the linker's ad hoc signature.

mod verify;
pub use verify::verify;

use crate::{Result, notices, output};
use sha2::{Digest, Sha256};
use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use walkdir::WalkDir;

fn run(command: &mut Command) -> Result<()> {
    output(command).map(drop)
}

fn stage(work: &Path, prefix: &Path, version: &str, paths: &[&Path]) -> Result<()> {
    let build = work.join("build");
    let flags = paths
        .iter()
        .zip(["home", "dspr", "build"])
        .map(|(path, label)| format!("--remap-path-prefix={}={label}", path.display()))
        .collect::<Vec<_>>()
        .join("\x1f");
    // Drop debug-map paths to Rust libraries only at final link. Stripping
    // proc macros on macOS 27 can prevent dyld from loading them.
    run(Command::new("cargo")
        .env("MACOSX_DEPLOYMENT_TARGET", "15.0")
        .env("CARGO_PROFILE_RELEASE_STRIP", "none")
        .env("CARGO_ENCODED_RUSTFLAGS", flags)
        .args([
            "rustc",
            "--locked",
            "--release",
            "--features",
            "hosting",
            "--bin",
            "dspr",
            "--target-dir",
        ])
        .arg(&build)
        .args(["--", "-C", "link-arg=-Wl,-S"]))?;
    let binary = prefix.join("bin/dspr");
    fs::create_dir_all(prefix.join("bin"))?;
    fs::copy(build.join("release/dspr"), &binary)?;
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755))?;
    check_binary(prefix, version)?;
    write_support(prefix, version)
}

fn check_binary(prefix: &Path, version: &str) -> Result<()> {
    let binary = prefix.join("bin/dspr");
    run(Command::new("codesign").arg("--verify").arg(&binary))?;
    if output(Command::new("lipo").arg("-archs").arg(&binary))?.trim() != "arm64"
        || output(Command::new(&binary).arg("--version"))?.trim() != format!("dspr {version}")
    {
        return Err("unexpected architecture or CLI version".into());
    }
    if !output(Command::new("otool").arg("-l").arg(&binary))?
        .lines()
        .any(|line| line.trim() == "minos 15.0")
    {
        return Err("expected a macOS 15.0 deployment target".into());
    }

    Ok(())
}

fn write_support(prefix: &Path, version: &str) -> Result<()> {
    let mut reference = Command::new("cargo");
    reference
        .args([
            "run",
            "--locked",
            "--no-default-features",
            "--example",
            "offline_reference",
            "--",
            "--prefix",
        ])
        .arg(prefix);
    run(&mut reference)?;
    run(reference.arg("--check"))?;
    fs::copy("LICENSE", prefix.join("LICENSE"))?;
    let sysroot = output(Command::new("rustc").args(["--print", "sysroot"]))?;
    let copyright = Path::new(sysroot.trim()).join("share/doc/rust/COPYRIGHT-library.html");
    fs::copy(&copyright, prefix.join("COPYRIGHT-library.html"))
        .map_err(|e| format!("{}: {e}", copyright.display()))?;
    fs::write(prefix.join("THIRD-PARTY-NOTICES"), notices::generate()?)?;
    let guide = fs::read_to_string("docs/site/src/content/docs/guides/install.md")?;
    let (_, body) = guide
        .split_once("\n---\n")
        .ok_or("missing install guide frontmatter")?;
    if !body.contains(&format!("dspr-{version}-macos-arm64.tar.gz")) {
        return Err("update the install guide for this version".into());
    }
    fs::write(
        prefix.join("INSTALL.md"),
        format!("# Install dspr on Apple Silicon\n{body}"),
    )?;
    Ok(())
}

fn check_files(prefix: &Path, paths: &[&Path], set_modes: bool) -> Result<()> {
    for entry in WalkDir::new(prefix) {
        let entry = entry?;
        let path = entry.path();
        let relative = path.strip_prefix(prefix)?;
        let mode = if entry.file_type().is_dir() {
            0o755
        } else if entry.file_type().is_file() {
            let bytes = fs::read(path)?;
            let data = String::from_utf8_lossy(&bytes);
            if data.contains("/Users/")
                || data.contains("/private/var/folders/")
                || paths
                    .iter()
                    .any(|p| data.contains(p.to_string_lossy().as_ref()))
            {
                return Err(format!("local path in {}", relative.display()).into());
            }
            if relative == Path::new("bin/dspr") {
                0o755
            } else {
                0o644
            }
        } else {
            return Err(format!("unexpected archive entry: {}", relative.display()).into());
        };
        if set_modes {
            fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
        } else if fs::metadata(path)?.permissions().mode() & 0o7777 != mode {
            return Err(format!("incorrect permissions on {}", relative.display()).into());
        }
    }
    Ok(())
}

fn version() -> Result<String> {
    let metadata: serde_json::Value =
        serde_json::from_str(&output(Command::new("cargo").args([
            "metadata",
            "--locked",
            "--no-deps",
            "--format-version",
            "1",
        ]))?)?;
    let version = metadata["packages"]
        .as_array()
        .and_then(|packages| packages.iter().find(|p| p["name"] == "dspr"))
        .and_then(|p| p["version"].as_str())
        .ok_or("missing dspr version")?;
    Ok(version.to_owned())
}

pub fn build(destination: Option<PathBuf>) -> Result<()> {
    let version = version()?;
    let dest = destination.unwrap_or_else(|| PathBuf::from(format!("target/dist-{version}")));
    if dest.try_exists()? {
        return Err(format!("{} already exists; use a new directory", dest.display()).into());
    }
    println!("Building dspr {version} for Apple Silicon…");
    let temp = tempfile::tempdir()?;
    let work = temp.path().canonicalize()?;
    let name = format!("dspr-{version}-macos-arm64");
    let prefix = work.join(&name);
    let home = env::home_dir().ok_or("missing home directory")?;
    let root = env::current_dir()?;
    let paths = [home.as_path(), root.as_path(), work.as_path()];
    stage(&work, &prefix, &version, &paths)?;
    check_files(&prefix, &paths, true)?;

    // Use macOS bsdtar without Finder metadata or the builder's account.
    let archive = format!("{name}.tar.gz");
    run(Command::new("/usr/bin/tar")
        .current_dir(&work)
        .env("COPYFILE_DISABLE", "1")
        .args([
            "-czf",
            &archive,
            "--no-mac-metadata",
            "--no-xattrs",
            "--no-acls",
            "--no-fflags",
            "--uid",
            "0",
            "--gid",
            "0",
            "--uname",
            "root",
            "--gname",
            "wheel",
            &name,
        ]))?;
    let digest = Sha256::digest(fs::read(work.join(&archive))?);
    fs::write(work.join("SHA256SUMS"), format!("{digest:x}  {archive}\n"))?;
    fs::create_dir(&dest)?;
    for file in [archive.as_str(), "SHA256SUMS"] {
        fs::copy(work.join(file), dest.join(file))?;
    }
    run(Command::new("shasum")
        .current_dir(&dest)
        .args(["-a", "256", "-c", "SHA256SUMS"]))?;
    println!("Archive and SHA256SUMS verified: {}", dest.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_embedded_paths_even_in_binary_data() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("dspr");
        fs::write(&path, b"\xff\0/Users/builder/toolchain").unwrap();
        assert!(check_files(temp.path(), &[], true).is_err());
        fs::write(&path, b"\xff\0dspr/src/main.rs").unwrap();
        check_files(temp.path(), &[], true).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(check_files(temp.path(), &[], false).is_err());
    }
}
