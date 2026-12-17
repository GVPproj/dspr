use super::{HTML, MARKDOWN, example};
use crate::{Result, output};
use regex::Regex;
use std::fs;
use std::path::Path;
use std::process::Command;

pub(super) fn book(reference: &str) -> Result<()> {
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
    if reference.is_empty()
        || !fs::read_to_string(markdown.join("commands.md"))?.contains(reference.trim())
    {
        return Err("missing generated CLI reference".into());
    }
    for (chapter, name) in [
        ("test", "gain"),
        ("curves", "response"),
        ("curves", "transfer"),
        ("noise", "noise"),
        ("impulse", "impulse"),
        ("dynamics", "step"),
        ("dynamics", "timing"),
        ("distortion", "distortion"),
    ] {
        let yaml = fs::read_to_string(format!("examples/{name}.yaml"))?;
        if !fs::read_to_string(markdown.join(format!("{chapter}.md")))?.contains(yaml.trim_end()) {
            return Err(format!("{chapter}.md: missing {name}.yaml").into());
        }
    }
    tone(
        &fs::read_to_string(markdown.join("gain.md"))?,
        &example("reference_tone")?,
    )?;
    output(Command::new("cargo").args([
        "test",
        "--locked",
        "--no-default-features",
        "--lib",
        "--test",
        "recipes",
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

fn tone(guide: &str, actual: &str) -> Result<()> {
    let readings = guide
        .split_once("```text\n")
        .and_then(|(_, tail)| tail.split_once("\n```"))
        .ok_or("gain.md: missing reference tone readings")?
        .0;
    let number = Regex::new(r"-?\d+(?:\.\d+)?")?;
    if !guide
        .lines()
        .any(|s| s == "cargo run --example reference_tone")
        || !guide.contains("±0.01 dB")
        || number.find_iter(actual).count() != 8
        || number.replace_all(readings, "_") != number.replace_all(actual.trim(), "_")
    {
        return Err("gain.md: check reference command, tolerance, labels and units".into());
    }
    for (expected, measured) in number.find_iter(readings).zip(number.find_iter(actual)) {
        let expected: f64 = expected.as_str().parse()?;
        let measured: f64 = measured.as_str().parse()?;
        if (measured - expected).abs() > 0.01 {
            return Err(
                format!("gain.md: expected {expected} ±0.01 dB, measured {measured}").into(),
            );
        }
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

    #[test]
    fn compares_unrounded_measurements_with_units() {
        let guide = include_str!("../../../docs/src/gain.md");
        let readings = guide
            .split("```text\n")
            .nth(1)
            .unwrap()
            .split("```")
            .next()
            .unwrap();
        tone(guide, &readings.replace("-6.00 ", "-6.009 ")).unwrap();
        assert!(tone(guide, &readings.replace("-6.00 ", "-6.014 ")).is_err());
        assert!(tone(guide, &readings.replace("RMS", "peak")).is_err());
    }
}
