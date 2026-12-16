use crate::commands;
use clap::Command;
use clap_complete::Shell;
use clap_mangen::Man;
use std::collections::BTreeMap;
use std::path::Path;
use std::{fs, io};

fn man_page(mut command: Command) -> Man {
    // mangen's default synopsis omits required parent positionals like <PLUGIN>.
    let usage = command.render_usage().to_string();
    command = command.override_usage(usage.trim_start_matches("Usage: ").to_owned());
    // Don't link to a synthetic help page that the public walk skips.
    if command.find_subcommand("help").is_some() {
        command = command.mut_subcommand("help", |help| help.hide(true));
    }
    let title = command
        .get_display_name()
        .unwrap_or(command.get_name())
        .to_ascii_uppercase();
    Man::new(command)
        .title(title)
        .date("\"\"") // Keep the .TH date field empty, not the generation date.
        .source(concat!("dspr ", env!("CARGO_PKG_VERSION")))
        .manual("dspr Manual")
}

pub fn generate(prefix: &Path, check: bool) -> io::Result<()> {
    let mut root = commands::tree();
    let name = root.get_name().to_owned();
    let share = prefix.join("share");
    let man = share.join("man/man1");
    let mut files = BTreeMap::new();
    commands::walk(&root, &mut |command| {
        let page = man_page(command.clone());
        let path = man.join(page.get_filename());
        let mut bytes = Vec::new();
        page.render(&mut bytes).expect("writing to memory");
        assert!(files.insert(path, bytes).is_none(), "duplicate man page");
    });
    for (shell, path) in [
        (Shell::Bash, format!("bash-completion/completions/{name}")),
        (Shell::Zsh, format!("zsh/site-functions/_{name}")),
    ] {
        let mut bytes = Vec::new();
        clap_complete::generate(shell, &mut root, &name, &mut bytes);
        files.insert(share.join(path), bytes);
    }

    for (path, bytes) in &files {
        if !check {
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, bytes)?;
        } else if !path.is_file() || fs::read(path)? != *bytes {
            return Err(io::Error::other(format!(
                "Missing or changed: {}",
                path.display()
            )));
        }
    }
    // The prefix may be shared. Report stale pages, never delete them.
    if check {
        let page_prefix = format!("{name}-");
        for entry in fs::read_dir(man)? {
            let path = entry?.path();
            let file = path.file_name().unwrap().to_string_lossy();
            if file.starts_with(&page_prefix) && file.ends_with(".1") && !files.contains_key(&path)
            {
                return Err(io::Error::other(format!(
                    "Obsolete man page: {}",
                    path.display()
                )));
            }
        }
    }
    Ok(())
}
