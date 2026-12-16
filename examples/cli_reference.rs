//! Print the handbook's command reference from the same tree as the man pages.

mod commands;

fn main() {
    let root = commands::tree();
    commands::walk(&root, &mut |command| {
        let title = command.get_bin_name().unwrap_or(command.get_name());
        println!("- [`{title}`](#{})", title.replace(' ', "-"));
    });
    commands::walk(&root, &mut |command| {
        let title = command.get_bin_name().unwrap_or(command.get_name());
        let help = command.clone().term_width(0).render_long_help();
        println!(
            "\n## {title}\n\n```text\n{}\n```",
            help.to_string().trim_end()
        );
    });
}
