# Keymaps and command help

Key bindings let users name a command to run when a key or key sequence is
pressed. The same registry should answer which maps exist, what a key does,
and what commands are available. Humans should be able to browse it, and
scripts and agents should be able to query it as structured data.

This proposal extends [line editing](line-editing.md). It takes key
descriptions and prefix sequences from Emacs, preset and user bindings from
Fish, and context-specific maps and shell-callable editor actions from Zsh.
[Emacs key help](https://www.gnu.org/software/emacs/manual/html_node/emacs/Key-Help.html) ·
[Fish bind](https://fishshell.com/docs/current/cmds/bind.html) ·
[Zsh Line Editor](https://zsh.sourceforge.io/Doc/Release/Zsh-Line-Editor.html)

## Configure a binding

Use `bind MAP KEYS COMMAND [ARG ...]` at the prompt or in the rcrs startup
file. `KEYS` is one shell word containing key names separated by spaces.
Use the existing `ctrl-` and `alt-` spellings and names such as `space`,
`escape`, `tab`, and `left`. The names refer to decoded key events. If the
terminal sends the same bytes for Ctrl-I and Tab, the two names identify
one binding. Inspection reports the canonical name and known aliases.

```rc
bind emacs ctrl-o editor submit
bind vi-normal H editor beginning-of-line
bind completion ctrl-s editor completion-filter
bind emacs 'ctrl-x ctrl-r' editor history-search

fn open-editor { $EDITOR }
bind emacs 'ctrl-x ctrl-e' open-editor
bind vi-normal V vi
```

Store the command name and argument words after ordinary expansion at
registration. Resolve the name again when the key is pressed. A redefined
function or a change to `$path` therefore takes effect without rebinding.
Quote arguments as for any shell command. Use an rc function for a pipeline,
a compound command, or expansion at keypress time. The binding invokes the
saved words directly through the evaluator.

Treat builtins, functions, and executables as commands in the same lookup
order as a typed command. `editor` is an ordinary builtin with subcommands
for editing a buffer. It can be invoked directly by a binding or from an
rc function called by a binding. `builtin editor ...` can reach the builtin
if a function shadows it. Editing actions require an active or suspended
line editor. Their help remains available from scripts.

## Maps and lookup

- Start with `emacs`, `vi-insert`, and `vi-normal`, selected by the existing
  `rcrs_keymap` and vi mode transitions. Use separate maps for completion,
  history search, the theme picker, and the help browser.
- Look in the active UI map first. If a key is absent there, use that UI's
  established fallback behavior. For example, an unhandled key can dismiss
  completion and reach the base map. Search keeps its text-entry behavior.
  Inspection shows which map would handle a key and where the binding came
  from.
- Within a map, a user binding replaces the preset for that key. Retain the
  existing `rcrs_bindings` triples as a compatibility input. Explicit
  `bind` entries take precedence over those triples. `bind reset MAP KEYS`
  removes the explicit override and reveals the next binding, usually the
  preset. `editor ignore` consumes a key and suppresses the fallback.
- An ordinary exact match runs immediately unless the key starts a timed
  chord. An ordinary prefix waits for additional keys.
  Reject a new entry that would make the same effective sequence both a
  complete command and a prefix. Escape cancels a pending sequence. An
  invalid continuation clears the prefix and processes the last key through
  the current map once. Reset pending state when the active map changes.
  Keep terminal escape decoding separate from keymap sequence matching.
- Preserve an interrupt and terminal-recovery path. Bracketed paste, EOF,
  resize, and job notifications enter the editor as events outside keymap
  matching. Keep the existing Ctrl-C interrupt and Ctrl-Z suspend behavior
  outside configurable lookup in the first release. Invalid key names,
  maps, or conflicting sequences leave the previous bindings in place.

## Timed key chords

Use `bind chord MAP 'FIRST SECOND' COMMAND [ARG ...]` for two keys pressed
in quick succession. The order matters, and both keys may be the same.
This follows the ordered pairs in Emacs's `key-seq` and Evil Escape.
[key-seq](https://github.com/vlevit/key-seq.el) ·
[Evil Escape source](https://github.com/syl20bnr/evil-escape/blob/master/evil-escape.el)

```rc
rcrs_keymap=vi
rcrs_chord_timeout_ms=120
bind chord vi-insert 'k j' editor vi-normal
```

The default timeout is 120 ms. `rcrs_chord_timeout_ms` can set a different
positive number of milliseconds for the session. `editor vi-normal` uses
the same mode transition as Escape. The example is opt-in.

- Hold the first decoded key until the next key arrives or the monotonic
  deadline expires. A matching second key before the deadline consumes
  both keys and invokes the command once. A successful chord inserts no
  text and creates no undo entry for the two keys.
- On timeout, send the first key through its ordinary binding or text
  insertion exactly once. If another key arrives before the deadline and
  the pair has no match, process the first key normally and then handle the
  second as fresh input. The second key may start a new chord. Enter sees
  the first key in the buffer before it submits, and Escape applies the
  first key before it changes modes or closes the active overlay.
- A chord can share its first key with a one-key binding. That binding
  supplies the fallback. Multiple chords can share a first key. Reject a
  chord whose first key is an ordinary longer-sequence prefix in the same
  effective map. Escape and the fixed interrupt and suspend keys are
  unavailable in chords and keep their existing control behavior.
- Match only decoded key events. Paste bypasses chord detection and first
  flushes pending input. Resize and job notifications leave the deadline
  running. Flush the first key through its ordinary action before changing
  maps or handing off the terminal. An interrupt that clears the draft also
  clears any pending key.
- `bind show` and `bind list` identify timed chords and their effective
  timeout. `bind reset MAP 'FIRST SECOND'` removes a chord just like an
  ordinary binding.

## Run a bound command

Dispatch native editor actions directly by name. Use the existing action
names as the starting vocabulary.
Include movement, editing, undo, submit, history, completion, suggestion
acceptance, and overlay navigation. `editor actions` lists available
actions and their descriptions.

For an ordinary shell command, suspend editing and run the command in the
live shell. Keep the draft, cursor, current mode, undo history, and kill
state. Restore normal terminal settings before yielding the foreground and
restore editing afterward. Use the same foreground job control, signal
handling, and terminal integration as for a command entered at the prompt.
A binding that launches an editor hands the terminal to that editor,
then resumes the shell draft when the editor exits. A launch failure or
an interrupt also resumes the draft.

The bound command can change shell state, such as the directory, just as
a typed command can. Refresh the prompt and invalidate completion results
that depend on the old state. Use ordinary command output and status for
the invocation. Running a binding leaves the draft out of command history.
A function can edit the suspended buffer through `editor` and explicitly
submit it. Apply deliberate edits through the normal undo path and handle
submission after the bound command returns.

The first release can launch any editor by name through ordinary command
dispatch. A future `editor edit-buffer` can open the draft in the user's
editor and read it back for review.

## Inspect bindings

| Command | Result |
| --- | --- |
| `bind maps` | Map names, their descriptions, and which map is active. |
| `bind list [MAP]` | Effective bindings in the specified map, or the current map when omitted. |
| `bind list all` | Effective bindings for every map in stable map and key order. |
| `bind show [MAP] KEYS` | The binding for one sequence, including command words, key aliases, source, and fallback when applicable. |
| `editor actions` | The named editing actions and where they can run. |

The current map is the map active when the binding or browser was invoked.
For a command typed at the prompt, use the editor mode at submission. Use
the configured initial mode when there is no active editor. Query results
are structured values suitable for `:to FORMAT`, `get`, or other data operations.

```rc
bind list
bind list all |> :to json
bind show 'ctrl-x ctrl-e' |> :to json
editor actions |> :to json
```

Share a customized layout as an rc file of `bind` commands. The structured
listing also gives scripts the information they need to generate or
compare layouts. User-named maps and a bulk map definition can build on
the same registry.

## Command help

The [self-documenting help spec](self-documenting-help.md) extends this
interface with task search, key inspection, and documentation shared with
the [language server](language-server.md).

Use a common command inventory for completion, help, and name resolution
metadata. Record the name, kind, summary, usage, and examples where they
exist. Include editor actions and commands such as `theme context` as
subtopics. For a shell function, show its name and any available definition
or documentation. For an executable on `$path`,
include its path and any documentation already available. Discovering a
command never runs it to harvest its help.

- `help browse` opens a searchable terminal browser of commands and
  subtopics. Reuse the theme browser's search and navigation conventions.
  Enter opens documentation or drills into a subtopic. Opening help never
  invokes the selected command.
- `help list` returns the command inventory as structured data. `help NAME
  [SUBTOPIC ...]` returns one topic and presents a readable page when the
  result reaches the interactive prompt. A data pipe receives the topic
  record. Show which definition wins when a name is shadowed, and make the
  other definitions discoverable from that entry.
- Support read-only help queries in scripts and `rcrs -c` through the same
  data pipe. Keep human-readable summaries, examples, and machine-readable
  names in the same source so the browser and agent-facing output agree.

```sh
rcrs -c 'help theme context |> :to json'
```

## Namespace and modules

Keep unqualified command lookup shared. `editor`, `bind`, and `help`
demonstrate grouping related operations under ordinary commands with
subcommands. They use the same call grammar as user functions and external
programs. Command bindings and help should rely on the ordinary resolver,
including when a user function shadows another command.

Give modules a separate language design. That design needs to settle
qualified names, explicit imports and exports, aliases, collisions,
and how the resolver exposes qualified commands to help and completion.
Existing unqualified scripts and bindings must keep working when modules
arrive.

## Acceptance

1. Rebind one key in each base mode and in completion, inspect its effective
   action, and reset it. Check legacy overrides, key aliases, prefix
   conflicts, escape, and invalid continuation.
2. Bind a builtin, an rc function, and a foreground executable. Rebind the
   function's name and check that the next keypress uses the new definition.
   Use a pseudo-terminal to verify terminal settings and exact draft recovery
   after normal return, an error, and an interrupt. Check cursor preservation,
   undo, status, directory changes, and completion invalidation.
3. List the current map and all maps, with matching output across repeated
   queries. Browse help for an editor action and a builtin subtopic. Verify
   structured help from a noninteractive invocation and confirm discovery
   does not launch executables.
4. Test chord matching with a controlled clock, including keys just below
   and at the deadline, mismatches, reversed pairs, and repeated keys. In a
   pseudo-terminal, verify that quick `k j` enters vi normal mode without
   inserting text and that slow typing and paste preserve the letters.
   Check that a first key followed by Enter is submitted exactly once and
   that interrupts clear a pending key.
