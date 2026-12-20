use super::{HTML, MARKDOWN};
use crate::{Result, output};
use regex::Regex;
use std::fs;
use std::path::Path;
use std::process::Command;

pub(super) fn book() -> Result<()> {
    let html = Path::new(HTML);
    let markdown = Path::new(MARKDOWN);
    let attr = Regex::new(r#"\b(?:href|src)="([^"]+)""#)?;
    for entry in fs::read_dir(html)? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "html") {
            for link in attr.captures_iter(&fs::read_to_string(&path)?) {
                check_link(&path, &link[1])?;
            }
        }
    }
    let link = Regex::new(r"\]\(([^)\s]+)\)")?;
    for path in [
        "README.md",
        "CHANGELOG.md",
        "docs/contributing.md",
        "AGENTS.md",
        "skills/dspr-analyze/SKILL.md",
        ".agents/skills/dspr-implement/SKILL.md",
        ".agents/skills/dspr-release/SKILL.md",
    ] {
        for url in link.captures_iter(&fs::read_to_string(path)?) {
            check_link(Path::new(path), &url[1])?;
        }
    }
    let sitemap = fs::read_to_string(html.join("sitemap.xml"))?;
    if !sitemap.contains("<loc>https://gvpproj.github.io/dspr/</loc>")
        || !html.join("index.html").is_file()
    {
        return Err("missing Pages homepage".into());
    }
    for entry in fs::read_dir(markdown)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "md") {
            continue;
        }
        let chapter = fs::read_to_string(&path)?;
        if chapter.contains("{{#")
            || !html
                .join(entry.file_name())
                .with_extension("html")
                .is_file()
        {
            return Err(format!("incomplete chapter: {}", path.display()).into());
        }
        for url in link.captures_iter(&chapter) {
            check_link(&path, &url[1])?;
        }
    }
    for (chapter, source) in [
        ("commands.md", "target/doc-input/commands.md"),
        ("gain.md", "target/doc-input/reference_tone.txt"),
        ("test.md", "target/doc-input/analyzers.md"),
        ("test.md", "examples/starter.yaml"),
        ("test.md", "examples/gain.yaml"),
        ("curves.md", "examples/response.yaml"),
        ("curves.md", "examples/transfer.yaml"),
        ("noise.md", "examples/noise.yaml"),
        ("impulse.md", "examples/impulse.yaml"),
        ("impulse.md", "examples/echo.yaml"),
        ("dynamics.md", "examples/step.yaml"),
        ("dynamics.md", "examples/timing.yaml"),
        ("distortion.md", "examples/distortion.yaml"),
    ] {
        let input = fs::read_to_string(source)?;
        let input = input.trim_end();
        if input.is_empty() || !fs::read_to_string(markdown.join(chapter))?.contains(input) {
            return Err(format!("{chapter}: missing {source}").into());
        }
    }
    output(Command::new("cargo").args([
        "test",
        "--locked",
        "--no-default-features",
        "--lib",
        "--test",
        "recipes",
        "--test",
        "reference_tone",
    ]))?;
    println!("Checked both handbooks, links, recipe evidence and tone readings (±0.01 dB).");
    Ok(())
}

// The handbook has a flat chapter layout. All local URLs must work under /dspr/.
fn check_link(page: &Path, url: &str) -> Result<()> {
    if url.starts_with("https://") || url.starts_with("http://") {
        return Ok(());
    }
    let (file, anchor) = url.split_once('#').unwrap_or((url, ""));
    let file = file.split('?').next().unwrap();
    let site = page.extension().is_some_and(|ext| ext == "html");
    let target = if file.is_empty() {
        page.to_owned()
    } else if site && file == "/dspr/" {
        page.with_file_name("index.html")
    } else {
        page.with_file_name(file)
    };
    if (site && ((file.starts_with('/') && file != "/dspr/") || file.split('/').any(|s| s == "..")))
        || !target.is_file()
        || (site
            && !anchor.is_empty()
            && !fs::read_to_string(target)?.contains(&format!("id=\"{anchor}\"")))
    {
        return Err(format!("{}: broken link {url}", page.display()).into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_broken_assets_anchors_and_pages_escapes() {
        let dir = tempfile::tempdir().unwrap();
        let page = dir.path().join("index.html");
        fs::write(&page, "<h1 id=\"start\">Start</h1>").unwrap();
        check_link(&page, "#start").unwrap();
        check_link(&page, "/dspr/").unwrap();
        for url in ["index.html#missing", "lost.svg", "/", "../outside"] {
            assert!(check_link(&page, url).is_err(), "{url}");
        }
    }
}
