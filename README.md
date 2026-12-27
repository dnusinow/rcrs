# rcrs

A Rust implementation of the Plan 9 rc shell for Unix. The default dialect
follows plan9port. Set `--dialect=rakitzis` to use the Rakitzis dialect.
Use `--rc-compat` with either dialect to run in classic rc mode.

## Install

See the [installation guide](docs/install.md) for platform packages, the
Homebrew tap, manual pages, optional scripts, upgrades, and removal.
The [release page](https://github.com/dnusinow/rcrs/releases) hosts published
archives.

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

In default rcrs mode, `~` and `~/` expand to your home directory in path
words. For example, `path=(/usr/bin ~/bin)` sets the command search path
and exports the colon-separated `PATH` to child processes. Use `pushd DIR`
to change directories and save your current location, `popd` to return,
and `dirs` to print the directory stack. In an empty interactive prompt,
Alt-Left and Alt-Right walk the history of visited directories.
Define `fn rcrs_chpwd { ... }` to run code when the directory changes. It
receives the new directory as `$1` before the first prompt and before the
next command or prompt after the directory changed. It runs in terminal
sessions, not in `rcrs -p -i`. The [sample rcrc](examples/rcrc) has recipes for
zoxide's `z` and for direnv.
Set `rcrs_autocd=1` to change into a directory by typing its name alone.

## Learn rcrs

Run `tutorial` at the rcrs prompt or `rcrs --tutorial` from another shell.
Choose a path for your first time at the command line or for switching
from another shell. Each path includes runnable exercises, hints, and
solutions. An optional AI coach answers questions, drafts rcrs code, and
proposes personalized exercises. [Tutorial and coach setup](docs/tutorial.md)

## Interactive configuration

Interactive rcrs sets `$SHELL` to its executable path and exports it to
child programs. The startup file can override that value. Noninteractive
rcrs inherits `SHELL` from its caller. `rcrs --clean` skips the startup file
and encoded environment functions, including inherited exit hooks. It still
uses the caller's ordinary environment and permissions.

See the [daily-driver trial guide](docs/specs/trial.md) to try rcrs alongside
Zsh and check Ghostty integration.

Interactive terminal sessions start with the compact `workbench` prompt. It shows the
working directory and Git branch (read directly from repository metadata), and calls out failures, stopped jobs, and
commands that take at least two seconds. Built-in themes leave worktree
clean/dirty status unknown and omit status badges. Use `theme use rc` for the classic
prompt, or start with `--rc-compat` to use it by default.

Run `theme browse` in an interactive terminal. Press `/` to filter by name,
use Up and Down to preview a match, and press Enter to apply it for this
session. Escape clears the filter or closes the picker. The
[bundled library](docs/theme-library/README.md) has 50 prompt ports from
Zsh, Bash, and Fish, with source links and porting notes. Run `theme licenses`
to read the upstream notices.

If [Starship](https://starship.rs/) is installed, try `theme preview starship`
or choose `theme use starship` for the full Starship prompt. Put
`theme use starship` in your rcrs config to enable it at startup. The theme
uses your existing Starship configuration, including project icons and any
right prompt. Select a Nerd Font in your terminal if the configuration uses
those icons. rcrs shows its workbench prompt if Starship is unavailable or
the primary prompt cannot render in time.

Try `theme preview atomic` to see a terminal-width rule with a right-aligned
clock. For a theme that uses Powerline separators, set
`rcrs_prompt_glyphs=powerline` if your terminal font includes those glyphs.
The [programmable themes spec](docs/specs/programmable-themes.md) shows how
to build a prompt from an rcrs function that returns a layout.
Run `theme context |> :to json` to inspect the values available to a prompt
function.

`rcrs --init` prints the path to your config and installs the
[sample rcrc](examples/rcrc) when the file is missing. The sample documents
each setting with its default commented out. The file lives at
`$XDG_CONFIG_HOME/rcrs/rc`, or at `~/.config/rcrs/rc` when
`XDG_CONFIG_HOME` is unset, empty, or relative.

Run `config` to open the preferences browser, or choose `preferences` from
Alt-X to open it while editing a command. Press `/` to search and Enter
to open the selected value editor. Use the arrow keys to choose a value and
Enter to save it, or Space to toggle a boolean directly in the settings list.
Press `a` for setting actions. Confirmed changes
take effect immediately and are saved in a `config preferences {{ ... }}`
block within the same rc file. Other interactive shells follow those changes
unless they have their own session-local override. Use `config try KEY VALUE`
to experiment in just one terminal and `config follow KEY` to return to the
saved preference. For example, `config set editor.keymap vi` selects vi editing
and saves the preference. Existing assignments such as `rcrs_keymap=vi`
continue to work.

Press Tab after the preference name in `config set appearance.theme` or
`config try editor.keymap` to complete its available values. The choices
include themes registered in the current session.

Use a dictionary to apply several preferences together. Add `--local` for
changes that apply only in the current terminal.

```rc
config apply {{ 'editor.keymap': vi, 'completion.matching': smart }}
```

If you use the [finder menu frontend](examples/menus/finder.rc), add
`menu use picker.preferences.settings finder` after loading its definition.
In the preferences browser, `/` opens the finder and Ctrl-T hands its choices
to `fzf`. Accept a setting to open its value editor. You can route the value
search to the same frontend and save that selection as a preference.

```rc
config set menu.route.picker.preferences.theme finder
config set menu.route.picker.preferences.enum finder
```

Press `/` then Ctrl-T inside a value editor to choose with fzf. The result is
highlighted for preview and Enter applies it. Open `config browse menu` to
manage other completion and picker routes. Choose `inherit` to use a parent
route, or `stock` to explicitly select the built-in frontend.

While highlighting a frontend in a route editor, press Ctrl-T to try it
with sample candidates. Use the frontend's normal search and navigation
keys. With `finder`, press Ctrl-T again in the sample menu to launch fzf.
Enter tests the highlighted sample and returns to the route editor; Escape
returns without a sample. Press Enter in the route editor to save the choice.

See the
[live configuration](docs/specs/live-configuration.md) and
[preferences TUI](docs/specs/preferences-tui.md) specifications.

Run `config browse bindings` to edit key bindings, or
`config browse abbreviations` to manage command abbreviations. Search for an
existing key sequence, action, or trigger, then press Enter to edit it. Use
`n` to add a new entry in either category. Each change is saved independently
and takes effect live.

For a new key binding, choose the keymap, press the desired sequence, and
finish with Ctrl-G. Use Ctrl-Y to select an editor action, Ctrl-T to toggle
chord behavior, or enter the command and its individual arguments.
In the abbreviation editor, enter the literal expansion or use Ctrl-R to
remove the abbreviation. The Actions menu provides reset and local overrides.
The editor action picker can also use the finder frontend.

```rc
config set menu.route.picker.preferences.binding-action finder
```

Configure the external editor, rc prompt strings, or the default provider
used by `editor pick-provider` in settings.

```rc
config browse editor.external-command
config set editor.external-command emacsclient -nw '+{line}:{column}' '{file}'
config set appearance.prompt 'rc> ' '...> '
config browse picker.provider
```

The external editor setting updates `VISUAL` and is used for both editing
drafts and opening `rc`. Choose `inherit` to use `EDITOR` or `vi`.
In list editors, Tab selects a word, Ctrl-O adds one, Ctrl-K removes it,
and Ctrl-B/Ctrl-F move it earlier/later. Ctrl-R toggles inheritance.
The prompt strings are used by the `rc` theme and `rc_prompt` segments.
Picker provider choices include functions defined in the current shell.

Choose a live terminal color policy in `config browse appearance.color`.
Highlight `auto`, `off`, `ansi16`, `ansi256`, or `truecolor` to preview the
active theme's prompt, syntax highlighting, and completion colors. Automatic
mode respects inherited `NO_COLOR`. Explicit depths apply to the rcrs interface
without changing the environment of ordinary commands.

```rc
config set appearance.color truecolor
config try appearance.color off
config follow appearance.color
config set system.terminal-integration off
```

Terminal integration accepts `auto`, `on`, and `off`. It applies at the next
fresh primary prompt and is available on supported terminals.

Open `config browse environment` to discover and edit the shell's environment
variables. Press `n` to add a variable. Ordinary values use literal word
fields, and conventional colon-separated variables such as `PATH`, `MANPATH`,
and `PYTHONPATH` use ordered list editing.
Tab selects a word, Ctrl-O adds one, Ctrl-K removes one, and Ctrl-B/Ctrl-F
reorders the list. Ctrl-R unsets the variable. Reset restores its startup
value in each following terminal.

```rc
config set environment.path /usr/local/bin /usr/bin /bin
config set environment.cdpath '' ~/src
config try environment.ifs $tab
config follow environment.ifs
config set environment.MY_PROJECT 'working directory'
config set environment.MANPATH /usr/share/man '' /usr/local/share/man
```

`environment.path` also updates the exported `PATH`. `environment.home`
controls rc's home for bare `cd`, while `environment.exported-home` controls
`HOME` for child processes and native tilde expansion. Use JSON escapes such
as `\t` and `\n` in the substitution-separator editor.

For direct configuration, use the individual preference IDs.

```rc
config set binding.emacs.ctrl-o {{command: {{editor, submit}}, chord: false}}
config set abbreviation.gco 'git checkout'
config reset binding.emacs.ctrl-o
config set abbreviation.gco {{remove: true}}
```

Use `bind emacs ctrl-o editor submit` to rebind one key or
`bind chord vi-insert 'k j' editor vi-normal` to leave insert mode with a
quick `k` then `j`. Put bindings in your rc file to keep them across sessions.
Run `bind list` for the current map, `bind list all |> :to json` for every
map, or `bind where-is editor yank-pop` to find the keys for a specific action.
Open `help` at the prompt, then type a task like `save draft` to search.
Use `help browse save draft` to open the browser with that search, or
`help search save draft` to list matches at the prompt. From the editor
command picker, choose `browse-help` to open help without submitting your
draft. Choose `describe-key` and press a key sequence to inspect its binding.
Use `help key 'ctrl-x ctrl-e'`, `help syntax data-pipe`, or
`help setting rcrs_keymap` for a specific topic. Pipe a query into
`:to json` with `|>` to get a structured result.
History uses the rcrs state directory. Set its interactive capacity, shared
journal retention and persistence live in `config browse history`.

```rc
config set history.capacity 5000
config set history.retention 50000
config try history.persistence false
config follow history.persistence
```

Capacity changes affect the current history window. The shared journal
retention limit is applied at a later journal compaction; lowering it can
discard older saved commands. Retention accepts shared saves, while capacity
and persistence also accept terminal-local overrides. Memory-only history
stays readable in that terminal and is never uploaded when persistence
resumes. `rcrs_history_private=1` suppresses all subsequent recording.
`RCRS_HISTORY_SIZE` and `RCRS_HISTORY_PERSIST` remain launch defaults, and
`RCRS_HISTORY_RETENTION` supplies a separate launch default for the journal.

Type the start of a previous command to see an inline suggestion. Right Arrow
or Ctrl-F accepts it, and Alt-Right or Alt-F accepts the next word. Ctrl-R
opens searchable history. Type fragments to filter, use the arrows or Ctrl-R
to browse, and press Enter to load the command for editing.

- Press Alt-. (or Esc then `.`) to insert the last argument from history,
  preserving its quoting. Repeat to replace it with an older argument.
- Press Alt-Q (or Esc then `q`) to stash the current draft. Run another
  command and the draft returns at the next prompt with its cursor restored.

The bindable editor actions are `insert-last-word` and `push-line`.

Use `bind emacs ctrl-o editor browse-kill-ring` for a searchable list of
recent cuts. Type to filter, use the arrows to choose an entry, and press
Enter to paste it. Open the menu immediately after Ctrl-Y to replace the
text you just pasted. Escape or Ctrl-G returns to the draft.

Press Alt-X (Emacs) or `:` (vi normal mode) to open the editor command
picker. Type an action name such as `browse-kill-ring` and press Enter to
run it against the draft. The picker shows the shortcuts bound to each
action in your current keymap. Use `bind emacs ctrl-x editor browse-editor-actions`
for a Ctrl-only shortcut.

Bind `editor pick-file` to search for paths while editing, for example
`bind emacs alt-i editor pick-file`. Type to filter, use the arrows to move,
and press Tab to mark multiple paths. Enter inserts the selected paths as
shell arguments. Escape closes the picker and restores your draft.
Bind `editor pick-directory` to change directories while preserving the
draft, for example `bind emacs alt-c editor pick-directory`.

Bind `editor pick-provider FUNCTION` to supply your own results. The
function receives a dictionary `$1` with `buffer`, `cursor` (a byte offset),
`cwd`, and `query`. It runs again as the search changes and yields a list
of dictionaries with `label`, `value`, and an optional `description`. Values
are quoted as literal arguments on insertion. Only register trusted providers,
which receive your unsent command buffer.

```rc
fn pick-environment {
    yield {{ {{label: Development, value: dev}}, {{label: Production, value: prod}} }}
}
bind emacs alt-g editor pick-provider pick-environment
```

For a default provider, set `rcrs_picker_provider=pick-environment` and bind
`editor pick-provider` without a function name.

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

The [bundled rcrs completion scripts](src/completion/catalog/README.md) provide
static options, subcommands, paths, SSH host aliases, and static pytest markers
without configuration. Bundled providers that run programs require a trusted
working directory. Add the absolute directories you trust with the live
preference below. This replaces the saved list; use `config browse completion.trusted-directories` to edit individual entries.

```rc
config set completion.trusted-directories ~/src/my-project ~/src/another-project
config show completion.trusted-directories
config reset completion.trusted-directories
```

The list is stored in your user rc's preferences block using canonical paths;
each entry includes its descendants. In trusted directories, try `git switch <Tab>` for branches or `git add <Tab>` for repository paths. These probes may
load project configuration, run helpers using your permissions, and contact
services with your credentials. Trust only directories whose contents you trust.
Git completion with explicit repository overrides such as `-C` uses static
fallback.
Press Ctrl-F in an open menu to filter by candidate name, group, or description.
Enter inserts the selection and Escape closes the menu.

The interactive `complete` builtin registers static values and trusted
executable, Bash, or Zsh providers. User registrations take precedence for
matching candidates. Registered executable providers are an explicit grant of
execution authority in every directory and receive the full draft. Try
`complete static mytool -- start stop status`.

By default, `-<Tab>` shows single-dash options and `--<Tab>` shows double-dash
options. Run `complete option-prefix mixed` or put it in your rcrs config to
show both after a single dash. `complete option-prefix strict` restores the
default.

### Fuzzy history search

Run this in an interactive rcrs session or add it to your rcrs startup file
to bind Ctrl-R to fzf. Use a version of fzf that supports `--accept-nth`.

```rc
bind emacs ctrl-r editor history-fzf
```

Ctrl-R searches rcrs history, starting with the text before the cursor. Enter
loads the selected command for editing. Escape keeps the draft. Inside fzf,
Ctrl-R toggles sorting. For vi mode, use the `vi-insert` and `vi-normal` maps.

### Programmable menus

From a checkout, source `examples/menus/ribbon.rc` in an interactive session.
For installed releases, see [optional menus](docs/install.md#enable-optional-menus-and-themes).
The ribbon provides one-line
completion and editor-action menus. Escape clears the filter, and Escape
again closes the menu. Ctrl-T opens `fzf` when the installed version
supports `--accept-nth`. Use `menu show completion.path` to inspect the
built-in path exception. Run `help menu` for configuration commands.

| Example | Where it opens | What to try |
| --- | --- | --- |
| [Palette](examples/menus/palette.rc) | Alt-X | Search for an action by name or description. Try `desc:line` or `bofl`. |
| [Grid](examples/menus/grid.rc) | Tab on command names and Git branches | Use the arrows to move spatially, Ctrl-F to filter, or Ctrl-U and Ctrl-D to page. |
| [Details](examples/menus/details.rc) | Tab on command arguments | Move between flags to read their descriptions. |
| [Finder](examples/menus/finder.rc) | Any context you route to it | Run `menu use picker.file finder` after sourcing it. Open the picker, then press Ctrl-T to hand the matches to `fzf`. |

Each example can be sourced separately. The palette and grid use the system
`awk`. The grid uses a single column when labels require Unicode width
calculation. To use the finder with another example, source `finder.rc`
and bind it with `menu bind palette ctrl-t foreground finder-select`.

## Structured data

Use ordinary `=` assignment, parentheses for rc argument sequences, and double
braces for structured lists and dictionaries. Collections can nest. Use `*{$name}`
to unpack one level, `**{$name}` to recursively project words, or `$"name` to
join the projected words into one string.

```rc
cfg={{server: {{host: example.test, ports: {{80, 443}}}}}}
printf '%s\n' **{:get {{server, host}} $cfg}
:to rcrs $cfg
:read json settings.json |> :get {{server, ports}} |> :to json
```

`|>` passes a structured result as the last argument of the next command.
It binds more tightly than `|`, so a data segment can read from or write to
a Unix pipeline directly. The native library uses `:NAME` or `rcrs:NAME`.
Use `import rcrs NAME` to make a bare library name available.

A structured value at a stdout byte-pipe or redirection boundary supplies
command words. Its first recursively projected word selects the command.
Use `|> :to json` to send a document from an external data source, or pass the
value to an explicitly named command such as `printf`.
Use `producer | >out cat` for a byte pipe followed by an output redirect.
Use `lam{ ... }` for an anonymous function that captures variable values.
Call a lambda stored in a variable as `$callback ARG`. Named functions
use dynamic scope and have their own namespace. Obtain a reference with
`callback={:ref name}`, or define a dynamically scoped named function from
a callable body with `fn name=$callback`.
Use `:to FORMAT VALUE` to write a document to stdout and `:encode FORMAT VALUE`
to return its serialized text as a structured string. Formats include native
`rcrs`, JSON, YAML, and TOML. Native documents include a version header.
Use `:to --pretty rcrs $cfg` for indented native data, or
`:read rcrs settings.rcrsdata |> :to --pretty rcrs` to format an existing document.
See
[structured values](docs/specs/structured-values.md) and
[data operations](docs/specs/data-operations.md) for syntax and format limits.
See the [native language migration guide](docs/native-language-migration.md) for existing scripts and profiles.

## Compatibility

The [project specification](docs/spec.md) describes the language and
interactive designs. The [upstream test inventory](tests/README.md) records
the imported fixtures and how to run the Rakitzis trip suite. Compatibility
work is ongoing.

To run directly from the checkout, use `cargo run`. To check an rc script's
syntax, use `cargo run -- --check FILE`.

## Source formatting

```sh
rcrs --format script.rc
rcrs --format -
rcrs --format --diff script.rc
rcrs --format --check script.rc rcrc
rcrs --format --write script.rc rcrc
```

Print mode writes one formatted input to stdout. Check mode lists the
paths that would change, and diff mode prints unified diffs. Check and
diff accept several explicit paths or a single stdin stream (`-`).
Use `--` before paths beginning with a dash. The formatter reads source
without loading the startup file or executing commands. Put dialect and
compatibility flags before `--format`, as in
`rcrs --rc-compat --dialect rakitzis --format old.rc`.

Write mode accepts explicit paths to regular files with one hard link.
It rejects symbolic links. Each changed file is replaced atomically and
retains its permission bits. If the filesystem cannot preserve those bits,
the write fails. Files that are already formatted keep their
modification times. A batch can succeed for some files and fail for
others. The writer checks for intervening changes before replacement,
with a race window between the check and rename.

The exit status is 0 on success, 1 when check or diff finds changes, and
2 on any error. The standalone `rcrs --check FILE` checks syntax.

## Editor and agent integration

The [rcrs agent plugin](plugins/rcrs/README.md) helps Codex write and
review one-liners, interactive functions, and standalone scripts. Try the
[shell helper experiments](experiments/rcrs-agent/README.md) to compare
how Bash and rcrs handle filenames, shell state, and failures.

Use `rcrs --analyze FILE` to get JSON diagnostics and symbols with byte
ranges. Use `rcrs --analyze -` to read source from stdin. Both commands
accept the same dialect and compatibility flags as `--check`.

Configure your editor to start `rcrs --lsp` over stdio for the `rcrs`
language. The server provides diagnostics, hover, completion, document
symbols, and go-to-definition. Editors and agents can also query the help
catalog with `rcrs/help` before opening a file.

The [Emacs package](editor/emacs/README.md) adds syntax highlighting,
code sending to a persistent shell, and Eglot integration. Install
`editor/emacs/rcrs-mode.el` with `M-x package-install-file`.

The [VS Code extension](editor/vscode/README.md) provides syntax
highlighting, language-server support, and code sending from the Command
Palette. Build a VSIX from `editor/vscode/` and install it with
**Extensions: Install from VSIX…**.

See the [language server spec](docs/specs/language-server.md) for client
settings, workspace source lookup, and the help request format.
