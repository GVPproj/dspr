#[path = "../examples/commands/mod.rs"]
mod commands;
#[path = "../examples/offline/mod.rs"]
mod offline;

use std::fs;
use std::path::Path;
use std::process::Command;

const MAN: &str = "share/man/man1";
const BASH: &str = "share/bash-completion/completions/dspr";
const ZSH: &str = "share/zsh/site-functions/_dspr";

#[test]
fn pages_and_completions_match_the_built_cli() {
    let prefix = tempfile::tempdir().unwrap();
    offline::generate(prefix.path(), false).unwrap();
    let pages = prefix.path().join(MAN);
    let bash = fs::read_to_string(prefix.path().join(BASH)).unwrap();
    let zsh = fs::read_to_string(prefix.path().join(ZSH)).unwrap();
    let count = check_help("dspr", &pages, &bash, &zsh);
    assert_eq!(fs::read_dir(pages).unwrap().count(), count);
}

// Discover commands independently of the generator. `help measure tone` also
// works without inventing a value for the required parent argument <PLUGIN>.
fn check_help(command: &str, pages: &Path, bash: &str, zsh: &str) -> usize {
    let output = Command::new(env!("CARGO_BIN_EXE_dspr"))
        .arg("help")
        .args(command.split_whitespace().skip(1))
        .output()
        .unwrap();
    assert!(output.status.success(), "{command}: {output:?}");
    let help = String::from_utf8(output.stdout)
        .unwrap()
        .replace("dspr.exe", "dspr");
    let slug = command.replace(' ', "-");
    let page = fs::read_to_string(pages.join(format!("{slug}.1")))
        .unwrap()
        .replace("\\-", "-")
        .replace("\\fB", "")
        .replace("\\fR", "");
    let usage = help
        .lines()
        .find_map(|line| line.strip_prefix("Usage: "))
        .unwrap();
    assert!(
        page.contains(&format!(".SH SYNOPSIS\n{usage}\n")),
        "{command}: missing {usage}"
    );
    assert!(
        page.contains(" 1 \"\" "),
        "{command}: expected an empty man page date"
    );
    assert!(!page.contains("-help(1)"), "{command}: dangling help page");

    // Check the current command's candidates, not a flag with the same name
    // on a sibling. clap_complete uses a flat case in Bash and nested cases in Zsh.
    let case = format!("{})", command.replace([' ', '-'], "__subcmd__"));
    let bash_options = bash
        .lines()
        .skip_while(|line| line.trim() != case)
        .nth(1)
        .unwrap_or_else(|| panic!("{command}: missing Bash case"));
    let zsh_options = zsh.split_once("&& ret=0").unwrap().0;
    let flags = help
        .lines()
        .map(str::trim_start)
        .filter(|line| line.starts_with('-'))
        .filter_map(|line| {
            line.split_whitespace()
                .take(2)
                .find(|word| word.starts_with("--"))
        });
    for flag in flags {
        assert!(has_word(&page, flag), "{command}: man missing {flag}");
        assert!(
            has_word(bash_options, flag),
            "{command}: bash missing {flag}"
        );
        assert!(has_word(zsh_options, flag), "{command}: zsh missing {flag}");
    }

    let mut count = 1;
    for child in help
        .lines()
        .skip_while(|line| *line != "Commands:")
        .skip(1)
        .take_while(|line| line.starts_with("  "))
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| *name != "help")
    {
        assert!(page.contains(&format!("{slug}-{child}(1)")));
        assert!(
            has_word(bash_options, child),
            "{command}: bash missing {child}"
        );
        let (_, branch) = zsh
            .split_once(&format!("({child})\n_arguments "))
            .unwrap_or_else(|| panic!("{command}: zsh missing {child}"));
        count += check_help(&format!("{command} {child}"), pages, bash, branch);
    }
    count
}

fn has_word(text: &str, word: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .any(|token| token == word)
}

#[test]
fn check_rejects_flag_drift_without_rewriting_files() {
    let dir = tempfile::tempdir().unwrap();
    let prefix = dir.path();
    offline::generate(prefix, false).unwrap();
    offline::generate(prefix, true).unwrap();
    for (name, flag) in [
        ("share/man/man1/dspr.1", r"\-\-json"),
        (BASH, "--json"),
        (ZSH, "--json"),
    ] {
        let file = prefix.join(name);
        let original = fs::read_to_string(&file).unwrap();
        let changed = original.replacen(flag, &flag.replace("json", "stale"), 1);
        assert_ne!(original, changed);
        fs::write(&file, &changed).unwrap();
        let error = offline::generate(prefix, true).unwrap_err();
        let filename = name.rsplit('/').next().unwrap();
        assert!(error.to_string().ends_with(filename), "{error}");
        assert_eq!(fs::read_to_string(&file).unwrap(), changed);
        fs::write(file, original).unwrap();
    }
    offline::generate(prefix, true).unwrap();
}

#[test]
fn check_detects_missing_and_obsolete_pages_but_ignores_other_programs() {
    let dir = tempfile::tempdir().unwrap();
    let prefix = dir.path();
    let pages = prefix.join(MAN);
    offline::generate(prefix, false).unwrap();
    fs::write(pages.join("other.1"), "unrelated").unwrap();
    offline::generate(prefix, true).unwrap();

    let old = pages.join("dspr-obsolete.1");
    fs::write(&old, "old").unwrap();
    let error = offline::generate(prefix, true).unwrap_err();
    assert!(error.to_string().contains("dspr-obsolete.1"), "{error}");
    fs::remove_file(old).unwrap();
    let missing = pages.join("dspr.1");
    fs::remove_file(&missing).unwrap();
    let error = offline::generate(prefix, true).unwrap_err();
    assert!(error.to_string().contains("dspr.1"), "{error}");
    assert!(!missing.exists());
}
