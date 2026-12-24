# Try rcrs as your daily shell

## Install and configure

For release archives and Homebrew, see the [installation guide](../install.md).
For a developer install, run these commands from the rcrs checkout root in Zsh.

```zsh
cargo install --locked --path .
rcrs --init
rcrs
```

Cargo usually installs the binary at `$HOME/.cargo/bin/rcrs`. If that
directory is missing from `PATH`, use the full path or add the directory
to your Zsh environment. [Cargo installation paths](https://doc.rust-lang.org/cargo/commands/cargo-install.html#description)

`rcrs --init` installs the [sample rcrc](../../examples/rcrc) and prints its
path. Open it in your editor to see the commented defaults. The Workbench prompt,
bundled completions, and persistent history work with the starter as-is.
Changes load the next time you start rcrs. Rerunning `rcrs --init` preserves
your edits.

To use rcrs as the shell for new Ghostty terminals, run `command -v rcrs`
in Zsh and put the resulting absolute path in your Ghostty config.
[Ghostty command setting](https://ghostty.org/docs/config/reference#command)

```ini
command = /absolute/path/to/rcrs
```

Reload Ghostty’s configuration and open a new tab. Remove the `command`
setting and reload to go back to Ghostty’s default shell. Remove that
setting before uninstalling if it points to rcrs.

To update from a newer checkout, run `cargo install --locked --force --path .`
from its root. To remove the installed binary, run `cargo uninstall rcrs`.
Your rc file and history are stored separately.

## Try from Zsh without installing

In your current Zsh session, run these commands from the rcrs checkout root.

```zsh
cargo build
rcrs_bin="$PWD/target/debug/rcrs"
"$rcrs_bin"
```

Run `exit` in rcrs to return to the same Zsh session. You can also open a
new Ghostty window or tab and run the built binary from Zsh there.

To try the defaults with a fresh rcrs config and history, run the following
from Zsh after exiting the first session. Keep the temporary directory path
if you want to reuse the trial settings and history.

```zsh
rcrs_trial="$(mktemp -d)"
XDG_CONFIG_HOME="$rcrs_trial/config" XDG_STATE_HOME="$rcrs_trial/state" "$rcrs_bin"
```

For a separate Ghostty launch with its default settings, run this from Zsh.
The `-e` option starts rcrs on the first terminal surface. On macOS, you can
substitute `/Applications/Ghostty.app/Contents/MacOS/ghostty` for `ghostty`
if you installed the app in `/Applications`.
[Ghostty command and configuration options](https://ghostty.org/docs/config/reference#initial-command)

```zsh
ghostty --config-default-files=false -e env \
  XDG_CONFIG_HOME="$rcrs_trial/config" XDG_STATE_HOME="$rcrs_trial/state" "$rcrs_bin"
```

## Carry over your setup

When you launch rcrs from Zsh, it inherits the current directory and exported
settings such as `PATH`, `EDITOR`, and `SSH_AUTH_SOCK`. Zsh aliases,
functions, unexported variables, and editor settings live in the Zsh
session. Use rc functions for the shortcuts you want in rcrs. For example,
`alias ll='ls -lah'` becomes the `ll` function below. `$*` passes along all
arguments as separate words, and `$1` selects the first argument.

```rc
fn ll { ls -lah $* }
fn greet { printf 'Hello, %s\n' $1 }
ll .
greet 'Ada Lovelace'
```

To load the functions at startup, save the definitions in
`$XDG_CONFIG_HOME/rcrs/rc` or `~/.config/rcrs/rc` when `XDG_CONFIG_HOME`
is unset. For the fresh trial, use `$rcrs_trial/config/rcrs/rc`.

Import Zsh history once from Zsh. Point the command at your actual history
file if it lives somewhere else.

```zsh
"$rcrs_bin" --import-zsh-history "${HISTFILE:-$HOME/.zsh_history}"
```

To import into the isolated trial, prefix the import command with
`XDG_STATE_HOME="$rcrs_trial/state"`. The import reads the saved Zsh file
and writes to the rcrs history journal. It preserves multiline commands
and Zsh syntax as written. Use Ctrl-R to load an entry, then edit any
Zsh-specific syntax before running it.

## Take it for a spin

- Run `false` and `sleep 2` at the default `workbench` prompt. Check for
  the failure status and the elapsed time. Try `theme use rc` for the
  classic prompt.
- Run a multiline command. Paste it again and check that it stays in the
  editor until you press Enter. Recall it with Ctrl-R, then edit it before
  submitting. Type the start of a previous command and use Right Arrow
  to accept the inline suggestion.
- In a Git repository with local branches, type `git switch ` followed by
  Tab. Try `ssh ` followed by Tab if you have host aliases in your SSH
  config. Press Ctrl-F in an open menu to filter the results.
- Press Ctrl-C while editing a line, then run `sleep 30` and interrupt it
  with Ctrl-C. Confirm you can enter another command in both cases.

## Rehearse the native language with a copied profile

For an existing native profile, use the
[migration guide](../native-language-migration.md) to create and check a
copy. Point `XDG_CONFIG_HOME` and `XDG_STATE_HOME` at the trial directories.

```rc
fn lines {
    yield {{seq, 3}}
}
lines | wc -l
printf '%s' '{"port":443}' | :read json - |> :get port |> :to json
```

Use Tab to complete a filename, then run `true | sleep 30`. Press Ctrl-Z,
inspect it with `jobs`, resume with `fg`, and interrupt with Ctrl-C.
Enter another command to check that the editor has regained the terminal.

`scripts/release/smoke.py ARCHIVE` runs an isolated terminal trial using
the extracted release executable. It also checks the installed manual,
examples, upgrade, and removal.

## Check Ghostty integration

rcrs enables integration in an interactive terminal session when stderr is a
terminal and Ghostty is identified by `TERM_PROGRAM=ghostty` or
`TERM=xterm-ghostty`. It works with any rcrs theme. To disable it for a
launch, set `RCRS_TERMINAL_INTEGRATION=0` in the launch environment.

1. Run `cd /tmp` in rcrs and open a new Ghostty tab. With Ghostty’s
   `tab-inherit-working-directory` enabled, `pwd` in the new tab should
   report the same directory as `pwd` in rcrs. rcrs reports the directory
   using OSC 7.
   [Ghostty directory inheritance setting](https://ghostty.org/docs/config/reference#tab-inherit-working-directory)
2. Back in rcrs, run `printf '%s\n' trial-first trial-second` and several
   more commands to make the terminal scroll. Use Ghostty’s
   `jump_to_prompt` actions to move backward and forward through prompts.
   On macOS, try Command-Shift-Up and Command-Shift-Down. To see the
   defaults on your installation, run `ghostty +list-keybinds --default`
   and look for `jump_to_prompt`. Hold Command on macOS or Ctrl on Linux
   and triple-click `trial-first` to select both output lines.
   [Ghostty shell integration](https://ghostty.org/docs/features/shell-integration) ·
   [Ghostty keybindings](https://ghostty.org/docs/config/keybind)
3. Start a multiline command such as `for (word in one two) {` and press
   Enter. Resize the window at the continuation prompt, then type
   `echo $word` and `}` on separate lines. Check that the prompt and input
   redraw cleanly and the completed command has a single entry when you
   jump through prompts. Prompt and command boundaries use OSC 133.
