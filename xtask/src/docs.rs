//! Build both editions from one book. Only documentation tasks require mdBook.

mod check;

use crate::{Result, output};
use std::env;
use std::fs;
use std::net::Ipv4Addr;
use std::path::Path;
use std::process::Command;

const HTML: &str = "target/docs/html";
const MARKDOWN: &str = "target/docs/markdown";

#[derive(clap::Subcommand)]
pub enum Action {
    /// Rebuild and verify local links, assets and examples.
    Check,
    /// Live preview on Tailscale port 4530 (DSPR_LOCAL=1 for localhost).
    Serve,
}

fn example(args: &[&str]) -> Result<String> {
    output(
        Command::new("cargo")
            .args(["run", "--locked", "--quiet", "--no-default-features"])
            .arg("--example")
            .args(args),
    )
}

fn preview_host() -> Result<Ipv4Addr> {
    if env::var("DSPR_LOCAL").as_deref() == Ok("1") {
        return Ok(Ipv4Addr::LOCALHOST);
    }
    let hint = "Connect Tailscale or set DSPR_LOCAL=1 for localhost";
    let status = output(Command::new("tailscale").args(["status", "--json"])).map_err(|_| hint)?;
    let info: serde_json::Value = serde_json::from_str(&status)?;
    if info["BackendState"] == "Running"
        && let Some(ips) = info["Self"]["TailscaleIPs"].as_array()
        && let Some(host) = ips.iter().find_map(|ip| ip.as_str()?.parse().ok())
    {
        return Ok(host);
    }
    Err(hint.into())
}

pub fn run(action: Option<Action>) -> Result<()> {
    let local = Path::new("target/tools/bin").join(format!("mdbook{}", env::consts::EXE_SUFFIX));
    let tool = if local.is_file() {
        local
    } else {
        "mdbook".into()
    };
    let version = output(Command::new(&tool).arg("--version")).unwrap_or_default();
    if version.trim() != "mdbook v0.5.4" {
        return Err(
            "Install mdBook: cargo install --locked --version 0.5.4 --root target/tools mdbook"
                .into(),
        );
    }
    print!("{version}");
    fs::create_dir_all("target/doc-input")?;
    fs::write("target/doc-input/commands.md", example(&["cli_reference"])?)?;
    fs::write(
        "target/doc-input/analyzers.md",
        example(&["analyzer_reference"])?,
    )?;
    fs::write(
        "target/doc-input/reference_tone.txt",
        example(&["reference_tone", "--", "--rounded"])?,
    )?;

    let mut book = Command::new(tool);
    if matches!(action, Some(Action::Serve)) {
        // Live reload changes the HTML, so never serve into the publication directory.
        let status = book
            .args([
                "serve",
                "docs",
                "--dest-dir",
                "target/preview",
                "--hostname",
            ])
            .arg(preview_host()?.to_string())
            .args(["--port", "4530"])
            .status()?;
        if !status.success() {
            return Err(format!("mdbook serve: {status}").into());
        }
        return Ok(());
    }
    output(book.args(["build", "docs"]))?;
    copy_assets(Path::new("docs/src"), Path::new(MARKDOWN))?;
    publish()?;
    println!("Built {HTML}/ and {MARKDOWN}/");
    if matches!(action, Some(Action::Check)) {
        check::book()?;
    }
    Ok(())
}

// mdBook's Markdown renderer expands includes but does not copy linked files.
fn copy_assets(source: &Path, dest: &Path) -> Result<()> {
    fs::create_dir_all(dest)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let path = entry.path();
        let to = dest.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_assets(&path, &to)?;
        } else if matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("json" | "svg")
        ) {
            fs::copy(path, to)?;
        }
    }
    Ok(())
}

// Publish the expanded Markdown beside the HTML, not the author's include directives.
fn publish() -> Result<()> {
    let site = Path::new(HTML);
    let mut pages = vec![String::new()];
    for entry in fs::read_dir(MARKDOWN)? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "md") {
            let file = site.join(path.file_name().unwrap());
            fs::copy(&path, &file)?;
            let html = file.with_extension("html");
            if html != site.join("welcome.html") {
                pages.push(html.file_name().unwrap().to_string_lossy().into_owned());
            }
        }
    }
    pages.sort();
    let mut xml = String::from("<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n");
    for page in pages {
        xml.push_str(&format!(
            "<url><loc>https://gvpproj.github.io/dspr/{page}</loc></url>\n"
        ));
    }
    xml.push_str("</urlset>\n");
    fs::write(site.join("sitemap.xml"), xml)?;
    Ok(())
}
