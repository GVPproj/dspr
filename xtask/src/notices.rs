use crate::{Result, output};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const TARGET: &str = "aarch64-apple-darwin";

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    version: String,
    license: Option<String>,
    repository: Option<String>,
    manifest_path: PathBuf,
}

fn dependencies() -> Result<Vec<Package>> {
    // Metadata alone also includes build, dev and workspace-only dependencies.
    let tree = output(Command::new("cargo").args([
        "tree",
        "--locked",
        "-p",
        "dspr",
        "--features",
        "hosting",
        "--target",
        TARGET,
        "-e",
        "normal",
        "--prefix",
        "none",
        "-f",
        "{p}",
    ]))?;
    let mut wanted = BTreeSet::new();
    for line in tree.lines() {
        let mut fields = line.split_whitespace();
        let name = fields.next().ok_or("missing crate name")?;
        let version = fields
            .next()
            .and_then(|v| v.strip_prefix('v'))
            .ok_or("missing crate version")?;
        if name != "dspr" {
            wanted.insert((name, version));
        }
    }
    let metadata: Metadata = serde_json::from_str(&output(Command::new("cargo").args([
        "metadata",
        "--locked",
        "--features",
        "hosting",
        "--filter-platform",
        TARGET,
        "--format-version",
        "1",
    ]))?)?;
    let mut packages = metadata.packages;
    packages.retain(|p| wanted.contains(&(p.name.as_str(), p.version.as_str())));
    packages.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    if wanted.is_empty()
        || !packages
            .iter()
            .map(|p| (p.name.as_str(), p.version.as_str()))
            .eq(wanted)
    {
        return Err("missing or ambiguous package in the locked hosting tree".into());
    }
    Ok(packages)
}

fn read(path: &Path) -> Result<String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if text.trim().is_empty() {
        return Err(format!("empty license: {}", path.display()).into());
    }
    Ok(text.trim().replace("\r\n", "\n"))
}

fn license(p: &Package) -> Result<String> {
    let dir = p.manifest_path.parent().ok_or("missing crate directory")?;
    let terms = p.license.as_deref().ok_or("missing license expression")?;
    // These published crates omit the license from their upstream workspace.
    if p.repository.as_deref() == Some("https://github.com/madsmtm/objc2")
        && matches!(terms, "MIT" | "Zlib OR Apache-2.0 OR MIT")
    {
        let mit = read(Path::new("LICENSE"))?;
        let grant = mit.splitn(3, "\n\n").nth(2).ok_or("missing MIT grant")?;
        return Ok(format!(
            "objc2 contributors — https://github.com/madsmtm/objc2/blob/main/LICENSE.md\nMIT License\n\n{grant}"
        ));
    }
    if p.name == "com-scrape-types" && p.version == "0.1.1" && terms == "MIT OR Apache-2.0" {
        return read(Path::new("licenses/com-scrape-types-MIT"));
    }

    // Choose one alternative for OR expressions and require every AND term.
    let files: &[&str] = match terms {
        "MIT OR Apache-2.0"
        | "MIT/Apache-2.0"
        | "Apache-2.0 OR MIT"
        | "MIT"
        | "Unlicense OR MIT"
        | "Unlicense/MIT"
        | "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT" => {
            if dir.join("LICENSE-MIT").is_file() {
                &["LICENSE-MIT"]
            } else {
                &["LICENSE"]
            }
        }
        "(MIT OR Apache-2.0) AND Unicode-3.0" => &["LICENSE-MIT", "LICENSE-UNICODE"],
        "Apache-2.0" => &["license"],
        "Apache-2.0 OR BSL-1.0" => &["LICENSE-APACHE"],
        "0BSD OR Apache-2.0" => &["LICENSE-0BSD.txt"],
        "0BSD" => &["LICENSE.txt"],
        "ISC" => &["LICENSE"],
        _ => return Err(format!("review unrecognized license: {terms}").into()),
    };
    let mut texts = Vec::new();
    for file in files {
        texts.push(read(&dir.join(file))?);
    }
    for file in ["NOTICE", "NOTICE.txt", "COPYRIGHT"] {
        if dir.join(file).is_file() {
            texts.push(read(&dir.join(file))?);
        }
    }
    Ok(texts.join("\n\n"))
}

pub fn generate() -> Result<String> {
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for package in dependencies()? {
        let name = format!("{} {}", package.name, package.version);
        let text = license(&package).map_err(|e| format!("{name}: {e}"))?;
        if let Some((_, names)) = groups.iter_mut().find(|(grant, _)| *grant == text) {
            names.push(name);
        } else {
            groups.push((text, vec![name]));
        }
    }
    let mut result = String::from(
        "Third-party notices for dspr (macOS arm64)\nFor Rust standard library notices see COPYRIGHT-library.html.\n\n",
    );
    result.push_str(&read(Path::new("licenses/plugin-headers.txt"))?);
    result.push('\n');
    for (text, names) in groups {
        result.push_str(&format!(
            "\n{}\n{}\n\n{text}\n",
            "=".repeat(72),
            names.join("\n")
        ));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn require_each_license_and_preserve_attribution() {
        let dir = tempfile::tempdir().unwrap();
        let mut package = Package {
            name: "example".into(),
            version: "1.0.0".into(),
            manifest_path: dir.path().join("Cargo.toml"),
            repository: None,
            license: Some("(MIT OR Apache-2.0) AND Unicode-3.0".into()),
        };
        fs::write(dir.path().join("LICENSE-MIT"), "first\r\nsecond\r\n").unwrap();
        assert!(license(&package).is_err());
        fs::write(dir.path().join("LICENSE-UNICODE"), "unicode").unwrap();
        fs::write(dir.path().join("NOTICE"), "attribution").unwrap();
        assert_eq!(
            license(&package).unwrap(),
            "first\nsecond\n\nunicode\n\nattribution"
        );
        package.license = Some("unreviewed".into());
        assert!(license(&package).is_err());
    }
}
