# Daily-driver rcrs

Status: proposed. Optimize for someone replacing Zsh with little custom
configuration. A fresh rcrs session should have useful completions, quick
command recall, a readable prompt, and terminal integration.

## First release

1. Ship the [bundled completion library](completion.md#bundled-library) with
   the shell. Start with Git and SSH. Expand the catalog from tested command
   workflows. Make large menus searchable and keep the editor responsive
   while a dynamic provider runs.
2. Add inline history suggestions. Give an exact prefix from the current
   directory preference when directory metadata is available, then fall back
   to global history. Accept the full suggestion or one word at a time.
   Add a searchable Ctrl-R list with visible deduplication. Selecting a
   result restores it to the buffer for editing. Provide a one-time Zsh
   history import and preserve multiline entries.
3. Ship a compact default prompt with the working directory, Git branch
   when available, and the last failure. Surface long command durations
   and stopped jobs when relevant. Keep slow lookups off the prompt's
   critical path.
4. Ship [Ghostty integration](#ghostty-integration) and the
   [daily-driver trial guide](trial.md).
   Start with a new terminal profile or a nested interactive session.
   Explain which environment settings carry over, how to import history,
   and how to translate common aliases and functions into rc.

## Ghostty integration

Implement terminal integration in the interactive session lifecycle so it
works with any theme. Initially send working directory updates and mark
prompt start, command execution, and command completion with its status.
Keep prompt redraws associated with the same command, including continuation
prompts and redraws after job notifications. Use current directory reporting
via OSC 7 and the prompt/command markers used by Ghostty. Keep control
sequences on the interactive terminal stream.

Verify that a new Ghostty tab inherits the current directory, prompt jumping
and command-output selection work, and resize and multiline redraw behave
correctly. Cover Ctrl-C during editing and in a foreground child, stopped
and resumed jobs, and nested shells. Use pseudo-terminal tests for byte
sequences and a real Ghostty session for behaviors that depend on the app.

Follow up with terminal close behavior at a prompt, cursor shape and
option-click cursor movement, and optional SSH integration where the
installed Ghostty version supports it. Use Ghostty's SSH workflow for
environment forwarding and terminfo setup.

[Ghostty shell integration](https://ghostty.org/docs/features/shell-integration) ·
[Working directory reporting](https://ghostty.org/docs/vt/osc/7) ·
[Ghostty SSH integration](https://ghostty.org/docs/features/ssh)

## Next releases

The [shell quality-of-life spec](quality-of-life.md) defines the next
navigation and editor features, including home paths and the directory stack.

- Add a file and directory picker that inserts an rc-quoted path into
  the buffer. Reuse the filtering and navigation interaction from history.
- Directory-change hook: run `rcrs_chpwd NEW_DIR` before the first prompt
  and before each prompt after the directory changed, preserving `$status`.
  The sample rcrc shows zoxide and direnv recipes. A hook that runs on every
  prompt, so direnv notices `.envrc` edits, is still open.
- Add [command bindings and searchable help](keymaps.md). Let rc functions
  invoke named editor actions and let bound commands use ordinary shell
  job control. Follow with editing the current draft in an external editor.
- Extend [static linting](language-server.md#advisory-diagnostics) to the shared
  analysis library, language server, and batch analysis command for editors,
  CI, and agents. Start with the implicit execution of structured values at
  Unix byte-pipe boundaries as the revised native language is implemented.
  Grow the rule set with documented, actionable diagnostics.

## Trial criteria

Start with an empty rcrs config and an existing Zsh environment. In both
Ghostty and a regular terminal, recall and edit a multiline command, paste
text without executing it, complete a Git branch and an SSH host, and
resume editing after a foreground editor or an interrupted command. Check
that the built-in completion catalog and default prompt work with no setup.
