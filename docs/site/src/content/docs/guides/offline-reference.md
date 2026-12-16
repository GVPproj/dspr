---
title: Install man pages and shell completions
---

Use `man` to look up options offline, or press Tab to discover commands in
Bash or Zsh. The pages and completions come from the same Rust command tree
as `dspr --help` and the [web reference](/reference/dspr/). You don't need
Node.js, a plugin or native hosting.

## Install under a temporary prefix

With [Rust and Cargo](/build/), run these commands from the repository root
in one terminal. Use a **dedicated directory** so you can remove it as a unit.

```sh
prefix=$(mktemp -d)
cargo run --locked --no-default-features --example offline_reference -- --prefix "$prefix"
cargo run --locked --no-default-features --example offline_reference -- --prefix "$prefix" --check
```

The generator installs three kinds of files under `$prefix`:

- `share/man/man1/` — a section 1 page per public command
- `share/bash-completion/completions/dspr` — Bash completion
- `share/zsh/site-functions/_dspr` — Zsh completion

`--check` compares the files with a fresh render without writing anything.
It exits nonzero for a changed or missing file or an obsolete `dspr-*.1`
page. If the commands change, generate into a fresh prefix rather than editing
the files. To compare against the built CLI, run
`cargo test --locked --no-default-features --test offline_reference`.

The generator doesn't install the executable. To try the matching CLI in the
same prefix, using Cargo's default target directory:

```sh
cargo build --locked --no-default-features --bin dspr
mkdir -p "$prefix/bin"
cp target/debug/dspr "$prefix/bin/"
"$prefix/bin/dspr" help measure tone
```

This build supports help, not native plugin loading. You can use the same
pages and completions with a [hosted build](/build/#rust) from this checkout.

## Read the pages

```sh
man -M "$prefix/share/man" 1 dspr
man -M "$prefix/share/man" 1 dspr-measure-tone
```

`-M` limits the search to this install. Follow the subcommand names on the
main page, joining command words with hyphens. The tone page shows
`dspr measure <PLUGIN> tone [OPTIONS]` and a default of 1000 Hz for
`--frequency-hz`. The plugin path goes **before** `tone`; it isn't part of the
page name.

## Try Tab completion

Choose either shell. These commands start a child shell without reading your
personal startup files. Run `exit` to return to the original terminal before
trying another shell or removing the prefix.

### Bash

```sh
bash -n "$prefix/share/bash-completion/completions/dspr"
DSPR_PREFIX="$prefix" PATH="$prefix/bin:$PATH" HISTFILE=/dev/null bash --noprofile --norc
```

In that Bash session:

```sh
source "$DSPR_PREFIX/share/bash-completion/completions/dspr"
complete -p dspr
```

Look for `-F _dspr` in the registration.

### Zsh

```sh
zsh -fn "$prefix/share/zsh/site-functions/_dspr"
DSPR_PREFIX="$prefix" PATH="$prefix/bin:$PATH" ZDOTDIR="$prefix" zsh -f
```

In that Zsh session, add the directory **before** initializing completion.
`-D` avoids writing a completion cache.

```sh
fpath=("$DSPR_PREFIX/share/zsh/site-functions" $fpath)
autoload -Uz compinit
compinit -D
print -r -- "${_comps[dspr]}"
```

Expect `_dspr`.

### Check a command and an option

In the child shell, type `dspr mea` and press Tab. Expect `measure`. Clear
the line with Ctrl+C, then type `dspr measure ./Filter.vst3 tone --freq` and
press Tab. Expect `--frequency-hz` (Zsh may append `=`). Clear the line again;
you don't need to run the command or have that plugin. Type `exit`.

## Remove the install

Back in the original terminal, remove **only the temporary directory created
above**. No changes to shell startup files or `MANPATH` need undoing.

```sh
rm -r -- "${prefix:?}"
unset prefix
```
