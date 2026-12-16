//! Repository policy, not a restriction on what users install on their machines.

use crate::{Result, output};
use regex::Regex;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::LazyLock;

static PYTHON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:pythonw?|pypy|pip)(?:\d+(?:\.\d+)*)?\b|\.py[wizc]?\b").unwrap()
});

fn violation(path: &Path, bytes: &[u8]) -> Option<&'static str> {
    let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    let extension = name.rsplit('.').next()?;
    if matches!(
        extension,
        "py" | "pyw" | "pyi" | "pyz" | "pyc" | "pyo" | "ipynb"
    ) || matches!(
        name.as_str(),
        "pyproject.toml"
            | "pipfile"
            | "pipfile.lock"
            | "requirements.txt"
            | "poetry.lock"
            | "uv.lock"
    ) {
        return Some("Python file");
    }
    if bytes.contains(&0) {
        return None;
    }
    let text = String::from_utf8_lossy(bytes);
    let first = text.trim_start_matches('\u{feff}').lines().next()?;
    let shebang = first.starts_with("#!") && !first.starts_with("#![");
    if shebang && PYTHON.is_match(first) {
        return Some("Python shebang");
    }
    let automation = shebang
        || matches!(
            extension,
            "sh" | "bash" | "zsh" | "fish" | "ps1" | "cmd" | "bat"
        )
        || matches!(
            extension,
            "yml" | "yaml" | "toml" | "js" | "mjs" | "cjs" | "ts"
        )
        || matches!(
            name.as_str(),
            "makefile" | "justfile" | "dockerfile" | "package.json"
        );
    if text.lines().any(|line| {
        let command = extension == "rs" && line.contains("Command::new(");
        (automation || command) && !line.trim_start().starts_with('#') && PYTHON.is_match(line)
    }) {
        return Some("Python automation");
    }
    None
}

pub fn check() -> Result<()> {
    // Include untracked work before staging, but not ignored builds or dependencies.
    let files = output(Command::new("git").args([
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
    ]))?;
    let mut failed = false;
    for file in files.split_terminator('\0') {
        let path = Path::new(file);
        // Check symlink names without reading anything outside the checkout.
        let bytes = if path.is_symlink() {
            Vec::new()
        } else if path.is_file() {
            fs::read(path)?
        } else {
            continue;
        };
        if let Some(reason) = violation(path, &bytes) {
            eprintln!("{file}: {reason} is not allowed; use Rust tooling instead");
            failed = true;
        }
    }
    if failed {
        return Err("repository must remain Python-free".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_sources_interpreters_and_automation() {
        for (name, text) in [
            ("some folder/tool.PY", ""),
            ("bindings.pyi", ""),
            ("build.rs", concat!("Command::", "new(\"python3\")")),
            ("tool", "#!/usr/bin/env -S python3.14 -I\n"),
            ("tool.sh", "#!/bin/sh\n/usr/bin/python -c 'print(1)'"),
            (
                ".github/workflows/check.yml",
                "- uses: actions/setup-python@v6",
            ),
            (
                "package.json",
                r#"{"scripts":{"build":"python3 build.py"}}"#,
            ),
        ] {
            assert!(
                violation(Path::new(name), text.as_bytes()).is_some(),
                "{name}"
            );
        }
    }

    #[test]
    fn allows_prose_and_unrelated_names() {
        assert_eq!(
            violation(Path::new("README.md"), b"Do not use Python."),
            None
        );
        assert_eq!(
            violation(Path::new("build.sh"), b"# no python\nset -o pipefail"),
            None
        );
    }
}
