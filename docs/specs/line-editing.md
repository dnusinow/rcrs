# Line editing

Depends on the [incremental parser](core.md). The editor owns the editable buffer, cursor, keymap and rendering. It returns a submitted command, interrupt, or EOF to the session. The session owns evaluation and decides which prompts, [history](history.md), and [completion](completion.md) providers to use.

The [keymap and help spec](keymaps.md) covers command bindings, inspecting
effective maps, and suspending a draft while a bound command runs.

## Behavior

- Use UTF-8 byte indices for edit spans and grapheme boundaries for cursor motion and deletion. Measure terminal-cell width independently. Preserve original input across wrapping, terminal resize, wide characters, combining marks, and multiline edits. Define and test a fallback display for non-UTF-8 completion candidates.
- Enter submits a complete command. Incomplete input inserts a newline and shows the continuation prompt. A definite parse error reports its span without executing the command. On empty input Ctrl-D exits, while on a nonempty buffer it performs forward delete when possible. Ctrl-C clears pending input and gives the session an interrupt outcome.
- Support configurable Emacs and vi keymaps. Initial actions include word and line movement, insert/delete, kill/yank, undo, history navigation and incremental search. Vi mode includes insert and normal modes, mode indication, and modal movement/deletion. Paste inserts text without submission. Menus and search overlays can be canceled while preserving the edit.
- Bind `insert-last-word` to Alt-. in the base keymaps. Insert the last argument from the newest usable history entry using its original quoting, skipping redirection targets. Consecutive invocations replace the inserted argument with an older one.
- Bind `push-line` to Alt-Q in the base keymaps. Stash the draft, including its cursor, editing mode, and undo history. Start an empty edit and restore the latest stashed draft when the next prompt opens.
- Bind `editor format-draft` to format the current draft using the session’s syntax settings. Formatting preserves the cursor and selection through the edit and can be undone in one step. Clean or incomplete drafts stay as they are. The action leaves the draft open for editing.
- Alt-E invokes `editor edit-buffer`. Set `VISUAL` or `EDITOR` to an executable or an rc list of executable and arguments. The fallback is `vi`. Arguments may contain `{file}`, `{line}`, and `{column}` placeholders. The line and column are 1-based, and the temporary filename is appended when the arguments omit `{file}`. A successful edit returns to the prompt as one undoable change.
- Alt-H invokes `editor help-at-cursor`. Show a help page for the command in the active pipeline or block segment. Use `man` for external executables. Return to the draft with its cursor unchanged.
- In the Emacs map, Ctrl-T transposes neighboring graphemes and Alt-T transposes adjacent shell arguments with their original quoting and separators.
- Alt-/ cuts one component of a path, leaving its parent directory in the draft.
- Ctrl-Y inserts the latest cut. Alt-Y replaces it with an older entry from the session kill ring.
- Bind `browse-kill-ring` to open a searchable menu of cuts, newest first. Paste the selection as editable text. Immediately after a yank, replace the yanked span. Cancel preserves the draft and cursor.
- Alt-X in Emacs mode and `:` in vi normal mode open `browse-editor-actions`. Filter the available actions by name or description. An exact name is selected automatically, and Enter dispatches the selection against the current draft. Escape or Ctrl-G closes the picker. A colon in insert mode is ordinary text.
- Show the effective shortcuts and chords bound directly to each action in the current editing keymap. User overrides take precedence over presets.
- Alt-M sets a mark. Move the cursor to select text, then press Alt-Double Quote to quote the selection as one rc word.
- Acquire raw input mode only while editing, restore terminal settings on suspension, exit and foreground handoff, and redraw when [job notifications](job-control.md) arrive. Nonterminal invocation uses the script entry point. Consume styled [prompt segments](themes.md) and parser spans for syntax highlighting.

### Command abbreviations

Add trigger and expansion pairs to the interactive config. For example,
`rcrs_abbreviations=(gco 'git checkout' gst 'git status')` expands
`gco` to `git checkout` when you type Space after the command word.
The result remains editable. Undo restores the trigger, and Alt-Space
inserts a space without expanding it. Later pairs take precedence.

## Implementation and acceptance

1. Prototype a Rust editor library against multiline continuation, custom actions, async redraw, and terminal handoff. Adopt the library if it can meet those contracts, otherwise implement the missing interaction behind the editor interface.
2. Unit-test edit actions and viewport calculations, then add pseudo-terminal tests for resize, paste containing escape sequences and newlines, Emacs and vi actions, Ctrl-C, Ctrl-D, and clean restoration on exit.
3. In Linux and macOS pseudo-terminals, submit a multiline function, cancel a history search and a completion menu, then run an interactive child and verify the prompt is usable on its return.
