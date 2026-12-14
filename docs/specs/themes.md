# Themes

A theme configures the interactive prompt and can supply styles for the command
buffer and completion menu. Interactive rcrs uses `workbench` by default and
classic mode uses its dialect prompt. Users pass an rc list to
`theme define` to register a complete theme. Individual commands can edit
it live, and rc functions can supply prompt text. The interactive session gathers
context and captures function output. The renderer produces styled text, and
[line editing](line-editing.md) measures and draws it.

The [programmable prompt spec](programmable-themes.md) covers functions
that return whole layouts, structured prompt context, and layout primitives.
Its prompt records can be combined with the text-producing segments below.

## Prior art and decisions

| Shell | What it offers | What rcrs adopts |
| --- | --- | --- |
| Bash | `PS1` and `PS2` distinguish fresh and continued input. Prompt escapes expose context such as the cwd and job count, and delimit nonprinting sequences. `PROMPT_COMMAND` runs before the primary prompt. | Separate layouts, built-in context fields, and explicit terminal-width accounting. The editor receives text and styles as separate values. [Interactive Shell Behavior](https://www.gnu.org/software/bash/manual/html_node/Interactive-Shell-Behavior.html) · [Bash Reference Manual, §6.9](https://www.gnu.org/software/bash/manual/bash.pdf) |
| Zsh | Prompt expansion supports conditionals, colors, and path shortening. `RPROMPT` provides a right-side prompt, and `vcs_info` can populate repository context from `precmd`. | Conditional segments, short paths, a right-side layout, and an optional VCS provider. [Prompt Expansion](https://zsh.sourceforge.io/Doc/Release/Prompt-Expansion.html) · [Parameters](https://zsh.sourceforge.io/Doc/Release/Parameters.html) · [User Contributions](https://zsh.sourceforge.io/Doc/Release/User-Contributions.html) |
| fish | Prompt functions provide left, right, and vi-mode displays. `fish_config` can preview prompts and select color schemes. | Function-generated prompt segments, a live mode indicator, reusable styles, and a terminal preview. [Writing your own prompt](https://fishshell.com/docs/current/prompt.html) · [fish_config](https://fishshell.com/docs/current/cmds/fish_config.html) |

Theme code uses the active rc dialect. It can use variables, conditionals,
loops, command substitutions, and sourced files to build a layout. A function
segment calls rc code when prompting, so its output can depend on the current
directory, environment, shell state, or external commands.

## Selection and rc compatibility

- Define themes in the interactive rc startup file or source an ordinary
  rc script with `. /path/to/theme.rc`. The user chooses which scripts to
  source. A theme name matches `[a-z][a-z0-9_-]*`. The names `rc` and
  `workbench` are reserved for the built-ins.
- Interactive terminals in rcrs mode start with `workbench`. It shows the
  current directory and Git branch when available, plus the last failure,
  durations of at least two seconds, and stopped jobs when relevant. The
  legacy compatibility mode starts with `rc`.
- The interactive builtin `theme list` prints registered names in sorted
  order. `theme use NAME` validates and activates the current definition
  for the session. `theme use rc` restores the dialect prompt. Put the
  definition or source command and the selection in the startup file to
  select it on subsequent launches.
- `theme preview NAME` prints labeled examples of all three layouts. It
  uses the current context and runs the registered prompt functions once
  under the same limits as a live prompt. It does not select the theme or
  trigger the Rakitzis prompt hook.
- `theme browse` opens a terminal picker for the registered themes, with
  the current theme highlighted. Use Up and Down to scroll through the
  list and preview each theme using the shell context captured when the
  picker opened. Enter selects it for this session. Escape or Ctrl-C keeps the
  active theme. The preview shows the primary, right, and continuation
  prompts as space permits. Git and prompt function previews use the same
  asynchronous workers and limits as the live prompt.
- Press `/` in the picker for incremental search. Match each
  space-separated fragment anywhere in a theme name, ignoring case. Keep
  the highlighted theme when it still matches. Use the arrow keys to move
  among matches and Backspace to edit the query. Escape clears the filter.
  A second Escape closes the picker.
- Interactive sessions load the [bundled theme library](../theme-library/README.md)
  before startup configuration. The ports are native data, with pinned
  upstream attribution and per-theme differences. Run `theme licenses`
  to display the bundled notices.
- A successful definition or edit takes effect at the next prompt if that
  theme is active. A failed operation returns nonzero and preserves both the
  registered definition and the active layout. Function bodies are looked up
  at invocation time, so redefining a function also takes effect at the next
  prompt. Batch execution and parse-only mode perform no implicit theme
  loading or rendering.
- In `rc` mode, honor the dialect's defaults, handling of missing list
  elements, and normal output for `$prompt`. In a themed layout,
  `rc_prompt` inserts the current `$prompt(1)` or `$prompt(2)` as styled text
  in the primary or continuation prompt, respectively. An explicitly empty
  element stays empty. `$prompt` remains an ordinary rc list regardless of the
  active theme.
- In classic Rakitzis compatibility mode, run `fn prompt` before a fresh
  primary prompt. Its output follows the usual shell output path, and
  changes it makes to `$prompt` are visible in the new layout. Snapshot command
  status for display before the hook and preserve the reference dialect's
  script-visible hook semantics. Continuation, redisplay, and preview do not
  trigger it. [plan9port rc(1)](https://9fans.github.io/plan9port/man/man1/rc.html) ·
  [Rakitzis prompt implementation](https://github.com/rakitzis/rc/blob/418fa950edc3584d7be01c8cb982c39c933bee93/input.c#L281)

## Define a theme from data

`theme define NAME [RECORDS ...]` takes the expanded elements of an ordinary
rc list. Assign the data to a variable and pass it as `$layout`, pass an inline
list, or combine flat record lists as in `theme define my-workbench $base $extras`.
In this flat layout, each record starts with the word `--`. Line breaks and
indentation keep the source readable. Record starts survive list expansion and
composition.

| Record | Effect |
| --- | --- |
| `-- style STYLE [KEY VALUE ...]` | Define or replace a named style. |
| `-- segment SLOT KIND [KEY VALUE ...]` | Append a segment to a slot. |
| `-- role ROLE STYLE` | Assign a style to an editor role. |
| `-- clear SLOT` | Set a slot to an explicitly empty layout. |

The parser expects a record start before the first record and between records.
In records with options, it recognizes `--` in the next-key position.
When a key needs a value, the next word is the value even if it is `--`.
For example, `-- segment primary text value --` renders the text `--`.
An empty string, a value containing spaces, and a literal `--` each occupy
one list element. Layout definitions use ordinary `$layout` expansion, which
preserves those boundaries.

Apply records in order to an empty definition. Later style and role records
replace earlier mappings with the same name. Segments append in order, and a
clear record removes earlier segments from its slot. After applying the
records, validate style references in the resulting theme so a segment can
refer to a style declared later in the list. Register the whole theme only
after validation succeeds. A diagnostic identifies the theme and the offending
record or reference. An empty definition uses the slot defaults.

With [structured data](structured-values.md) enabled, `theme define NAME
$layout` can take one list of record dictionaries. A dictionary defaults
to a segment in the primary slot. Use `slot` to select another slot and
`record` to select a style, role, or clear record. The usual segment and
style options are dictionary keys. The lists `args` and `attrs` represent
repeated `arg` and `attr` options.

```rc
layout=(
    {{record style name accent fg cyan attrs (bold)}}
    {{kind cwd style accent}}
    {{kind text value ' % '}}
    {{slot continuation kind text value '> '}}
)
theme define example $layout
```

### Edit a registered theme live

The following commands apply one record to an existing user theme. Each
operation validates its result before publishing it, so define a style before
referencing it in an edit.

| Command | Equivalent record |
| --- | --- |
| `theme style NAME STYLE [KEY VALUE ...]` | `-- style STYLE [KEY VALUE ...]` |
| `theme segment NAME SLOT KIND [KEY VALUE ...]` | `-- segment SLOT KIND [KEY VALUE ...]` |
| `theme role NAME ROLE STYLE` | `-- role ROLE STYLE` |
| `theme clear NAME SLOT` | `-- clear SLOT` |

### Slots and segment options

Slots are `primary`, `continuation`, and `right`. An untouched primary or
continuation slot defaults to a single `rc_prompt` segment. An untouched right
slot is empty. Adding a segment to an untouched slot starts an explicit
layout. Unknown kinds, roles, options and unsupported kind/option combinations
are errors. Options use key/value pairs. Quote values containing whitespace
or rc metacharacters as ordinary rc words.

Every segment except `line_break` accepts `style STYLE`, `when PREDICATE`,
`prefix TEXT`, and `suffix TEXT`. Each key can appear once unless specified
as repeatable.
The predicates are `always` (default), `failure`, `vi`, `jobs`, and `git`.
They test the last command's failure, whether the editor is in vi mode, whether
there are active jobs, or whether Git data is available. The default at
startup is a successful status. Optional `prefix` and `suffix` text render in
the same style and only when the segment emits a nonempty value. Elements are
concatenated in declaration order, including the spaces the author supplies.

| Kind | Output and options |
| --- | --- |
| `text` | Required `value`, exactly as written after rc expansion and display escaping. |
| `line_break` | Structural break within the primary layout. Takes no options. |
| `rc_prompt` | The dialect prompt element for the active left layout. Valid in primary and continuation. |
| `cwd` | The shell's current directory with a leading home component replaced by `~` by default. Use `home_abbrev false` to keep the full path. Optional positive `components` retains that many trailing path components and uses `…/` when earlier components were dropped. Match home by whole path components. Root and home directories can render as `/` and `~`. |
| `user`, `host` | Username and short hostname from session context. `host` supports `full true`. A value unavailable on the host is omitted. |
| `status` | The status snapshot as a decimal number, using the core dialect's numeric exit conversion for pipelines and signals. Use `when failure` to suppress it on success. The visibility check uses the dialect's truth rule. |
| `duration` | Elapsed time of the last submitted command, measured by a monotonic clock. `min_ms` sets a nonnegative threshold in milliseconds and defaults to `2000`. Values below the threshold and unavailable durations are omitted. Examples include `2.3s`, `1m 03s`, and `1h 02m`. |
| `mode` | `INSERT` or `NORMAL` for the initial vi keymap. Empty in Emacs mode. |
| `jobs` | Count of running and stopped background jobs, including stopped foreground jobs that have returned control to the shell. Empty when the count is zero. |
| `stopped_jobs` | Count of stopped jobs, including stopped foreground jobs that have returned control to the shell. Empty when the count is zero. |
| `git` | Branch shorthand, or the first eight hexadecimal digits of the commit when detached. Append `*` for staged or unstaged tracked changes. Untracked files are ignored. Empty outside a repository or while data is unavailable. |
| `function` | Captured standard output from the rc function specified by `name FUNCTION`. Repeatable `arg VALUE` appends one positional argument per pair. Available in all three slots. |

Style options are `fg COLOR`, `bg COLOR`, and repeatable `attr ATTRIBUTE`.
Colors accept `default`, the eight ANSI names (`black`, `red`, `green`,
`yellow`, `blue`, `magenta`, `cyan`, `white`), their `bright-` variants, or a
quoted `#RRGGBB`. Attributes are `bold`, `dim`, `italic`, `underline`, and
`reverse`. An omitted style uses terminal defaults. Editor roles are
`command`, `quote`, `operator`, `diagnostic`, `completion_selected`, and
`completion_description`. Programmable menus can also use `completion_query`,
`completion_group`, `completion_match`, and `completion_mark`. An unmapped role
retains the editor's default
style. The editor applies roles using its token spans and selection state.

### Example

Add this to an interactive rc startup file or source it from an rc script.
The function reads `RCRS_WORKSPACE` each time a fresh primary prompt opens.
A single nonempty value produces a workspace badge.

```rc
fn prompt_workspace {
    if (~ $#RCRS_WORKSPACE 1)
        printf '%s' $RCRS_WORKSPACE
}

workbench_layout=(
    -- style directory fg cyan attr bold
    -- style error fg bright-red attr bold
    -- style muted attr dim
    -- style branch fg magenta
    -- style selection attr reverse

    -- segment primary mode prefix '[' suffix '] ' style muted
    -- segment primary function name prompt_workspace prefix '(' suffix ') ' style branch
    -- segment primary cwd components 3 style directory
    -- segment primary status when failure prefix ' !' style error
    -- segment primary text value ' % '
    -- segment continuation text value '… ' style muted
    -- segment right jobs suffix ' jobs ' style muted
    -- segment right git prefix 'git:' style branch

    -- role diagnostic error
    -- role completion_selected selection
    -- role completion_description muted
)

theme define my-workbench $workbench_layout
theme use my-workbench
```

Run `theme preview my-workbench` to inspect the layouts using the current
context. To change the directory color for the next prompt, run
`theme style my-workbench directory fg green attr bold`. With `RCRS_WORKSPACE=staging`, cwd `~/src/rcrs`, status 7, vi normal
mode, two jobs, and a dirty Git branch named `main`, a wide terminal could
show the primary and continued-input states below.

```text
[NORMAL] (staging) ~/src/rcrs !7 % echo 'hello'           2 jobs git:main*
… continued input
```

## Function segments

- Run the named function in an rc subshell using the core's evaluation and
  capture path. It inherits the current shell's variables, functions,
  environment and cwd, including variables that are local to the shell.
  Invoke the function by name with its configured arguments as `$*`, without
  constructing command text. For a fresh primary prompt, take the snapshot
  after the Rakitzis hook, if applicable, and seed the subshell's `$status`
  with the command status captured before the hook.
- Capture standard output as a single byte string, independently of `$ifs`.
  Remove one final newline if present. An empty result omits the segment and
  its affixes. Missing functions, nonzero status, timeout, or output overflow
  also omit the segment. Display escaping applies to the result, including
  embedded newlines. Use segment style options to set terminal colors.
- Start eligible primary and right function segments on each fresh primary
  prompt, and eligible continuation segments when a new continuation prompt
  opens. Continuation uses the same last-command status and starts a new
  function result cache. Within a generation, share results for identical function and argument lists,
  including pending results. If a predicate
  becomes true during a redraw, schedule the callback only if it has not
  been attempted for that generation. Resize and ordinary keypress redraws
  reuse completed results. Preview uses its own generation and deduplicates
  across all three layouts.
- Launch callbacks without terminal ownership, with closed stdin and stderr
  off the editing surface. Render the prompt immediately while callbacks
  run. Give a callback a proposed 500 ms deadline and 64 KiB stdout limit.
  Cancel the callback process group and reap the worker on timeout, overflow,
  or when leaving the prompt. Apply results only to the matching prompt and
  theme generation while the editor still owns the terminal. Preview waits
  within the same bounds and reports callback failures.
- A callback's assignments, directory changes, and exit status stay in its
  subshell. Prompt functions are ordinary trusted rc code. Their external
  commands can still change files or contact services, including in preview.

## Rendering and lifecycle

- The session snapshots directory, user/host, command status, editor mode and
  job count. Rendering returns styled runs for each slot. The line editor owns
  grapheme and cell measurement, terminal escape emission and clearing
  previously drawn cells. Reset style before the editable input and before
  handing the terminal to another process.
- Treat literal theme strings and runtime values as display text. Escape
  controls, including embedded newline, carriage return and terminal escape
  characters, into visible text before measuring. Display invalid UTF-8 bytes
  as byte escapes. The `line_break` segment supplies intentional newlines.
  Legacy `rc` mode keeps the dialect's prompt output path for compatibility
  with existing custom prompts.
- Draw the right prompt on the final primary row, ending at the viewport's
  right margin with one reserved trailing cell. Require at least one blank cell
  between it and the occupied left prompt/input. Hide it on collision, when
  input spans multiple display rows, and during continuation or an editor
  overlay. Recompute on resize and restore it when eligible again. The editor
  clears stale cells even when the new prompt is shorter. In themed layouts
  with a final left row too wide to leave an input cell, use `% ` for primary
  and a single space for continuation, shortening those to fit if necessary.
- Use terminal defaults for missing color capabilities. For an RGB color on a
  terminal with an indexed palette, select the nearest supported color using
  the palette's reference RGB values. Drop unsupported attributes. When color
  is disabled through a nonempty `NO_COLOR`, omit foreground and background
  colors. Plain terminals receive text without styling sequences.

### Git provider

Only schedule Git work for a layout containing a `git` segment or a
`when git` predicate.
The initial implementation uses Git porcelain v2, for example
`git --no-optional-locks -c core.fsmonitor=false status --porcelain=v2 --branch --untracked-files=no --ignore-submodules=dirty`.
Launch directly with the captured cwd, closed stdin and no terminal ownership.
Use one worker per session, coalescing pending work to the newest primary
prompt, with a proposed 200 ms deadline and a 256 KiB output limit. On either
limit, cancel and reap the provider process. Missing Git, a nonrepository
directory, provider failure, or a timeout yields an absent segment.

The initial prompt renders immediately. Refresh once when a fresh primary
prompt opens, including after a command that changes tracked files in place.
Reuse that result across continuation prompts for the same command. Preview can request
a one-shot result under the same limits.
Tag each request with cwd, theme and prompt generation. Apply a completed
result only if those still match and the editor still owns the terminal.
Resize and keypress redraws reuse the current result. Before starting a new
primary prompt, clear the previous result so it cannot appear under a
different prompt context.

## Implementation and acceptance

| Stage | Implementation | Acceptance |
| --- | --- | --- |
| 1. Prompt context and rc behavior | Define styled runs, slot selection, and status snapshots. Connect the dialect prompt path and hook timing to the interactive session. | Compare default and custom `$prompt`, empty elements, and Rakitzis hook timing with the pinned references. Confirm rendering, preview and continuation preserve the displayed command status and leave script-visible hook behavior to the core. |
| 2. Native rc configuration | Add a record decoder for an expanded rc list. Apply complete definitions and individual edits through the same record implementation. Add selection and preview. | Run the documented example through the core parser and theme builtin. Check list composition, argument boundaries for spaces and empty strings, literal `--` values, style references declared later, record order, and explicit empty slots. Reject malformed lists atomically, and verify a live edit becomes visible on the next prompt. |
| 3. Editor integration | Draw structured styles, the left layout and right prompt. Wire editor roles, mode changes and capability fallback. | Use Linux and macOS pseudo-terminals to check continuation, right-prompt collision and restoration, narrow windows, resize, combining marks and wide characters, configurable roles, control-byte escaping, and terminal attributes after foreground handoff. Compare styled and plain visible text. |
| 4. Git segment | Parse porcelain output and wire a replaceable asynchronous provider into the prompt lifecycle. | Test clean/dirty/detached branches, missing Git, nonrepositories, output limits, and timeout with a stub provider. Use a real temporary repo to exercise same-directory changes. Deliver delayed results after changing cwd, changing themes and handing off the terminal, then confirm the editor discards them. |
| 5. Function segments | Connect rc subshell capture, descriptor ownership, generation tracking, and redraw. | Set a shell-local workspace variable, change it between commands, and verify the next prompt reflects it. Exercise arguments containing spaces, current cwd, last status, function redefinition, primary/right deduplication, continuation and preview. Test empty output, embedded newlines, nonzero exit, timeout and stale results. Verify the parent cwd and shell variables survive callback execution unchanged. |
