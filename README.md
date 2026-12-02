# rcrs

A Rust implementation of the Plan 9 rc shell for Unix. The default dialect
follows plan9port. Set `--dialect=rakitzis` to use the Rakitzis dialect.
Use `--rc-compat` with either dialect to run in classic rc mode.

## Install

From the checkout root with Rust and Cargo available, run these commands in
your current shell.

```sh
cargo install --locked --path .
rcrs --init
rcrs
```

If your shell cannot find `rcrs`, try `$HOME/.cargo/bin/rcrs` or add
Cargo’s binary directory to `PATH`. The [setup guide](docs/specs/trial.md)
covers Ghostty, Zsh history import, and updating or uninstalling.

## Interactive configuration

See the [daily-driver trial guide](docs/specs/trial.md) to try rcrs alongside
Zsh and check Ghostty integration.

Interactive terminal sessions start with the compact `workbench` prompt. It shows the
working directory and Git branch, and calls out failures, stopped jobs, and
commands that take at least two seconds. Use `theme use rc` for the classic
prompt, or start with `--rc-compat` to use it by default.

`rcrs --init` prints the path to your config. It creates a starter rc file
with examples and preserves an existing config. The file lives at
`$XDG_CONFIG_HOME/rcrs/rc`, or at `~/.config/rcrs/rc` when
`XDG_CONFIG_HOME` is unset or empty. Set `rcrs_keymap=vi` to select vi editing.
To override bindings, supply mode, key, and action triples, for example
`rcrs_bindings=(emacs ctrl-o submit vi-normal H beginning-of-line)`.
History uses the rcrs state directory. `RCRS_HISTORY_PERSIST=0` in the launch
environment keeps history in memory, and `rcrs_history_private=1` suppresses
recording for subsequent commands.

Type the start of a previous command to see an inline suggestion. Right Arrow
or Ctrl-F accepts it, and Alt-Right or Alt-F accepts the next word. Ctrl-R
opens searchable history. Type fragments to filter, use the arrows or Ctrl-R
to browse, and press Enter to load the command for editing.

To import Zsh history once, run `rcrs --import-zsh-history "$HOME/.zsh_history"`
from Zsh. The import preserves commands as written, including multiline
entries. Edit Zsh-specific syntax before running a recalled command in rcrs.

From the checkout root, try the [demo themes](examples/themes/README.md) in
rcrs:

```rc
. ./examples/themes/ridgeline.rc
theme preview ridgeline
theme use ridgeline
```

The [bundled rcrs completion scripts](src/completion/catalog/README.md) work
without configuration. Try `git switch <Tab>` for
branches, `git add <Tab>` for paths, or `ssh <Tab>` for local host aliases.
Press Ctrl-F in an open menu to filter by candidate name, group, or description.
Enter inserts the selection and Escape closes the menu.

The interactive `complete` builtin registers static values and trusted
executable, Bash, or Zsh providers. User registrations take precedence for
matching candidates. Try `complete static mytool -- start stop status`.

## Structured data

Structured data is available by default. Bind a literal or a command's result
with `:=` and use `words{...}` to project a result to ordinary shell words.
For a value already bound to `$foo`, `echo words{get :[] $foo}` projects
the entire value.

```rc
cfg := parse json '{"server":{"host":"example.test"}}'
host := get :[server host] $cfg
printf '%s\n' words{get :[server host] $cfg}
emit $cfg
emit json $cfg
```

`emit` writes to stdout and defaults to the native `rcrs` format, which shares
its literal reader with inline collections. A bare structured value can
also feed a stdout pipe directly, as in `$cfg | cat`. `read`, `parse`, and `emit` also
support JSON, YAML, and TOML. See
[structured values](docs/specs/structured-values.md) and
[data operations](docs/specs/data-operations.md) for syntax and format limits.

## Compatibility

The [project specification](docs/spec.md) describes the language and
interactive designs. The [upstream test inventory](tests/README.md) records
the imported fixtures and how to run the Rakitzis trip suite. Compatibility
work is ongoing.

To run directly from the checkout, use `cargo run`. To check an rc script's
syntax, use `cargo run -- --check FILE`.
