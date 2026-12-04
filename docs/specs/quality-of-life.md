# Shell quality of life

This proposal covers everyday navigation and command editing in `rcrs`.
It builds on [line editing](line-editing.md), [history](history.md),
[keymaps and command help](keymaps.md), and [completion](completion.md).
The existing `insert-last-word` and `push-line` actions stay available.
New editor actions should be named, rebindable, and discoverable through
`editor actions` and `help browse`. Default keys below are proposals.

## Home paths

Plan 9 and plan9port `rc` use `$home` as the default destination of bare
`cd`. Rakitzis `rc` also uses `$home` and documents Readline's interactive
tilde expansion as an optional shortcut. Neither implementation expands
`~` as a home path in the shell language. [plan9port `rc(1)`](https://9fans.github.io/plan9port/man/man1/rc.html) · [Rakitzis `rc(1)`](https://manpages.debian.org/unstable/rc/rc.byron.1.en.html#Tilde_Expansion)

Propose native expansion in default `rcrs` mode so `cd ~/src`, `work=~/src`,
and `cat ~/notes` behave the same at a prompt and in a script. An editor-only
action, like the Readline shortcut, would leave classic scripts portable and
make each substitution visible, with the tradeoff that it only works in an
interactive editor. The native proposal follows the familiar syntax while
leaving classic behavior available through `--rc-compat`.

- Bare unquoted `~` in a word position and a word starting with unquoted `~/`
  expand to the live shell `$HOME` plus any suffix. Use the first word of
  `$home`, the same value bare `cd` uses, when `$HOME` has no nonempty value.
  If neither supplies a home directory, keep the original spelling. A
  populated `$HOME` with multiple words or a non-string value produces an
  expansion error. Preserve the selected home path bytes
  as one word and treat them literally during globbing. A suffix can still
  contain glob patterns, as in `~/src/*.rs`.
- At command start, an unquoted leading `~/` takes precedence as a path.
  Preserve `~ subject pattern` and compact matches like `~$x pattern`.
  Write `~ /bin/tool pattern` to match an absolute path. Expand in
  ordinary word positions such as assignments, list elements, arguments,
  match operands, and file redirect targets. Quote a literal tilde pattern
  as in `~ $x '~'`. Preserve here-document delimiters. A leading bare
  `~` before explicit concatenation qualifies in word positions, as in
  `~^'/My Notes'`.
- Quoted paths (`'~/src'`), embedded tildes (`a/~`), and strings supplied by
  variables or substitutions keep their bytes. Leave `~user`, `~+`, `~-`,
  and numbered stack shorthand for a future decision.
- Completion for `~/…` searches the same home directory and keeps `~/` in
  the buffer. Quote or concatenate the suffix as needed so a path with
  spaces or apostrophes still expands when submitted.

[Bash tilde expansion](https://www.gnu.org/software/bash/manual/bash.html#Tilde-Expansion)

## Directory stack and directory history

Keep an explicit, session-local stack of saved paths. `dirs` shows the
current directory first, followed by saved paths from newest to oldest.

| Command | Proposed behavior |
| --- | --- |
| `pushd DIR` | Change to `DIR` using `cd` path resolution. Save the old working directory on success. |
| `pushd` | Swap the current directory with the newest saved path. Fail if the stack is empty. |
| `popd` | Change to the newest saved path and remove it on success. Fail if the stack is empty. |
| `dirs` | Print one `rc`-quoted absolute path per line. |

`pushd` and `popd` are silent on success, including when `pushd` resolves a
path through `$cdpath`. Use `dirs` to inspect the stack.
Resolve saved paths to absolute working directories before storing them.
On a failed directory change, including a saved directory that has since
disappeared, preserve the working directory and stack and report the failure.
Plain `cd` updates the current directory shown by `dirs`. Only explicit
stack operations change the saved entries. Subshells can use a copy of
the stack. Expose these built-ins in default `rcrs` mode through normal
command dispatch and help. Defer indexed rotation and stack mutation flags.

Provide a separate interactive Back/Forward trail, like fish. Seed it with
the starting directory and record successful changes in the interactive
shell, including from bound functions. Subshell-only changes stay out of
the parent trail. Repeated visits to the current
position add no entry. Traversal moves the trail cursor and leaves the saved
stack alone. A new directory change from an earlier position discards the
forward trail. Skip unavailable entries while traversing, preserving the
current position if no reachable entry exists. Offer Alt-Left and Alt-Right
on an empty buffer while retaining the existing editing and suggestion
keys on a nonempty buffer. Refresh the prompt and working directory report
and invalidate directory-sensitive completions after any successful move.

[Bash directory stack](https://www.gnu.org/software/bash/manual/bash.html#The-Directory-Stack) · [fish directory history](https://fishshell.com/docs/current/interactive.html#directory-history)

## History and draft actions

| Action | Proposed behavior |
| --- | --- |
| Browse history by prefix | At the top or bottom of a multiline draft, Up or Down can browse history when there is no further line to move to. Capture the exact, case-sensitive prefix from the buffer start through the cursor on the first browse action. Reuse it while cycling, with an empty prefix browsing all entries. Down past the newest match restores the original draft and cursor. Keep Ctrl-R fragment search available. [Zsh history widgets](https://zsh.sourceforge.io/Doc/Release/Zsh-Line-Editor.html) |
| Edit the draft externally | Use `$VISUAL`, then `$EDITOR`, with a documented fallback. Hand the foreground terminal to the editor using normal job control and collect the full multiline draft from a private temporary file. A successful edit returns to the prompt as one undoable change for review. Launch failure, interrupt, or a nonzero exit preserves the original draft. Prefer cursor-position support through configuration. [Nushell buffer editor](https://www.nushell.sh/book/config_reference.html) |
| Help at the cursor | Resolve the command in the pipeline or block segment under the cursor using the tolerant parser. Consult `rcrs` help for commands it documents and `man` for external commands. Return from the viewer with the same draft and cursor. An unresolved command produces a short diagnostic. [fish interactive bindings](https://fishshell.com/docs/current/interactive.html) |
| Run and load the next history entry | Offer an opt-in binding that submits the current buffer, including any edits, and loads the newer neighbor of the recalled entry. Capture the neighbor from the recall snapshot before submission records a new entry. The next command stays editable at the prompt and runs only on a separate submit action. If there is no neighbor, use the ordinary next prompt. [Zsh history widgets](https://zsh.sourceforge.io/Doc/Release/Zsh-Line-Editor.html) |

## Buffer edits

- **Transpose characters or arguments.** Swap neighboring grapheme clusters
  with a Ctrl-T-style action. A separate argument action swaps complete
  source spans in one simple command, preserving quoting and intervening
  spacing. Leave operators and redirections in place and require two
  adjacent arguments within the same run of arguments. [Zsh editing widgets](https://zsh.sourceforge.io/Doc/Release/Zsh-Line-Editor.html)
- **Delete one path component.** Cut back to the preceding slash within
  the word under the cursor. For example, shorten `src/editor/input.rs` to
  `src/editor/`. Treat the cut as a normal undoable edit and save the removed
  text to the kill ring. [fish interactive bindings](https://fishshell.com/docs/current/interactive.html)
- **Cycle through cut text.** Retain a bounded in-memory kill ring across
  prompts. After yank, `yank-pop` replaces the just-inserted span with the
  previous cut. Repeated presses cycle the ring. Each replacement is one
  undo step. Any intervening edit or cursor action ends the cycle.
  [Zsh `yank-pop`](https://zsh.sourceforge.io/Doc/Release/Zsh-Line-Editor.html)
- **Quote a selection.** Add a mark-and-cursor selection and replace the
  selected text with one `rc` word, doubling internal apostrophes. For
  example, `Sam's notes` becomes `'Sam''s notes'`. Keep the operation
  undoable and leave an empty selection alone. [Zsh `quote-region`](https://zsh.sourceforge.io/Doc/Release/Zsh-Line-Editor.html)
- **Expand visible abbreviations.** Define command-position abbreviations
  in the user's `rc` config. On typing a space after a complete unquoted
  trigger, replace it visibly, such as `gco` becoming `git checkout`. An
  undo restores the trigger and an alternate space action inserts a literal
  space. Keep the first version limited to literal triggers in typed input.
  Later, consider snippet cursor placement and function-backed expansion.
  [fish abbreviations](https://fishshell.com/docs/current/cmds/abbr.html)

## Pickers and extensions

Offer a searchable file picker that inserts one or more selected paths at
the cursor, individually quoted for `rc`. Insert the selection as one
undoable edit. Replace the whole active word, including its quotes, or
insert at the cursor between words. Separate multiple selections with
spaces and add separators at the edit boundaries where needed. Decline
insertion inside comments and here-document text. A directory-only action
changes the working directory through the shared navigation path. Escape
preserves the original draft. Use the
same matching and navigation conventions as the existing browsers. Permit
cancellation during a directory scan and cap the initial results. A Ctrl-T
file binding is familiar from fzf. If both picker and transpose are enabled,
reserve Ctrl-T for transpose in the default Emacs map and let users rebind
either action. [fzf shell integration](https://junegunn.github.io/fzf/shell-integration/#ctrl-t)

Once the two built-in pickers work, let `rcrs` functions supply candidates
to the same editor UI. A provider receives the draft, cursor byte offset,
working directory, and query. Return a list of records with a label, an
insertion value, and an optional description. The picker owns matching,
selection, and insertion. Insert provider values as literal shell arguments
by default. Keep directory changes and other actions explicit in the
binding. Candidates can represent Git branches, recent directories, or
project tasks. Reuse completion's cancellation and stale-result handling.
[Nushell user-defined menus](https://www.nushell.sh/book/line_editor.html#user-defined-menus)

## Implementation and acceptance

1. Implement home expansion and directory stack primitives first. Test
   both dialects with and without `--rc-compat`, including matching with
   `~`, quoted tildes, globs, completion, missing home variables, paths with
   spaces, nested pushes, swaps, empty stacks, disappeared paths, and
   isolation across subshells.
2. Add prefix history, external draft editing, and context help. Verify in
   PTYs that multiline motion and draft restoration work, a test editor can
   change text without submitting it, and help returns the terminal to the
   editor. Cover interruption, nonzero exits, and rebinding.
3. Add buffer edits, history replay, and directory Back/Forward. Test
   grapheme boundaries, `rc` quoting, undo, cancellation, traversal after a
   stack operation, and updates to the prompt and completion context.
4. Add pickers, then custom providers. Test escaping, multiselect, no
   results, cancellation, and providers that return stale results. Do a
   Ghostty smoke test for terminal handoff and working directory updates.
