# Emacs package

The first release ships `rcrs-mode`, a major mode for editing rcrs
scripts and configuration in GNU Emacs 29.1 or newer. It provides syntax
highlighting, explicit commands to send source to a persistent rcrs
process, and Eglot integration with [the language server](language-server.md).
The mode and source navigation also work when the executable is missing
or Eglot is inactive.

## Package and file detection

Keep the first release in `editor/emacs/` in this repository under the
project license. Provide a loadable `rcrs-mode.el` with package metadata
and autoloads so users can install it from a checkout with
`M-x package-install-file` or load it from their Emacs configuration.
Document installation for stock Emacs and Doom Emacs. Keep the editing
commands available through `M-x` and the major-mode keymap so Evil users
can choose their own bindings.

Associate `rcrs-mode` with `*.rcrs`, `rcrc`, the configured rcrs startup
path, and shebangs that run `rcrs`, including `#!/usr/bin/env rcrs`.
Users can opt in for a project that uses `*.rc`. Preserve Emacs's existing
mode selection for generic `.rc` files and classic `rc` shebangs.

Expose `rcrs-program` for the executable, `rcrs-dialect` for `plan9port` or
`rakitzis`, and `rcrs-rc-compat` for the native and classic modes. Default
to native Plan9Port and pass the same explicit flags to analysis, the
inferior shell, and LSP. Support project-local values for the dialect and
compatibility mode. A project uses one language configuration per Eglot
session. Restart the server and inferior process when changing that
configuration, with a prompt before replacing a live inferior shell.
[Emacs mode selection](https://www.gnu.org/software/emacs/manual/html_node/emacs/Choosing-Modes.html)

## Highlighting and navigation

Derive `rcrs-mode` from `prog-mode`. Use Emacs syntax properties and Font
Lock with standard faces. Set `comment-start` to `#` and supply
syntax-aware function navigation and an Imenu index for literal `fn` names.
Use a buffer-local scanner for lexical context with checkpoints at
command boundaries. Extend a refontification region through an affected
multiline quote or heredoc and resume normal highlighting after its
delimiter. Use [the core grammar](core.md) and the Rust lexer tests as
references. [Emacs Lisp Font Lock and syntax tables](https://www.gnu.org/software/emacs/manual/html_mono/elisp.html)

| Element | Highlighting behavior |
| --- | --- |
| Comments and strings | Mark `#` where it starts a comment. Handle single-quoted strings, doubled apostrophes, multiline quotes, and quoted `#`. |
| Heredocs | Match the lexer’s literal terminator and quoting rules. Keep shell keywords and braces in the body from affecting navigation. Highlight variable references only where the selected dialect and delimiter allow expansion. |
| Names and control forms | Highlight literal `fn` names, assignment names, and control keywords recognized in their grammatical positions. Apply dialect and compatibility settings when deciding which forms are active. |
| Expansions | Identify variables and the `$#`, `$"`, and explicit `*{...}` and `**{...}` operators, with underscores in variable names. Recognize the classic Rakitzis spellings when selected. |
| Native forms and operators | Distinguish `|>` from a byte pipe, and recognize `{{…}}`, `lam{…}`, and result groups in their grammatical positions. Keep nested lists, command groups, and substitution bodies navigable. |

Use conservative indentation for multiline groups and lists if it falls
out of the scanner. Keep heredoc bodies and multiline strings unchanged
on indent. Derive syntax highlighting and navigation in Emacs so they
work immediately on incomplete text. Revisit Tree-sitter or semantic
tokens if the project later ships a maintained grammar or token service.

## Send source to an inferior shell

Use a persistent `rcrs -p -i` process with pipe-backed Comint. Every
evaluation in that process shares its variables, functions, and cwd.
Create one default session per Emacs project or, outside a project, per
directory. Let the user name extra sessions and explicitly select which
session receives code from a source buffer. Start in the project root
or the initiating buffer's directory. Subsequent sends use the shell's
current cwd. Display the destination in the mode line or minibuffer when
sending and expose the transcript in the process buffer.

The shell starts with an isolated configuration. A user may set an
explicit inferior startup file to source after the process is ready.
Visiting a file, starting Eglot, saving, and automatic mode selection
perform editing or analysis only. Sending code and starting the
configured inferior session are explicit actions. The first release
targets local Unix sessions. Programs that need a PTY or the full rcrs
line editor belong in a terminal session. [GNU Emacs Shell mode](https://www.gnu.org/software/emacs/manual/html_mono/emacs.html#Interactive-Shell)

| Command | Default key | Behavior |
| --- | --- | --- |
| `rcrs-run-shell` | | Start or show the selected inferior process. |
| `rcrs-switch-to-shell` | `C-c C-z` | Show the associated shell buffer. Offer to start it when absent. |
| `rcrs-send-region` | `C-c C-r` | Send the active region exactly as edited, including unsaved changes. |
| `rcrs-send-defun` | `C-M-x` | Send the literal named function at point, including the complete body. |
| `rcrs-send-region-or-defun` | `C-c C-c` | Send the active region or the function at point. Report when neither exists. |
| `rcrs-send-buffer` | `C-c C-b` | Explicitly send the current buffer. |
| `rcrs-select-shell` | | Select a live destination for the current source buffer. |
| `rcrs-restart-shell` | | Start a fresh session and keep the previous transcript. |

### Input and session lifecycle

1. Snapshot the selected text and its source buffer and line number.
   Preflight it asynchronously using `rcrs --analyze -` in the same mode.
   Encode the snapshot as UTF-8 with Unix newlines. Translate diagnostic
   byte offsets back into Emacs character positions within that snapshot.
   Show the first error at the corresponding buffer position and keep
   the source available for correction. A send whose source or destination
   changed during preflight can be retried explicitly. Report analysis
   process failures separately from syntax diagnostics.
2. Send one logical command to the inferior process using `builtin eval`
   and a single rc-quoted argument. Double every apostrophe in the source,
   preserve its newlines and trailing text, and append only the newline
   that submits the outer command. This preserves heredoc delimiters and
   lets the shell parse the whole payload before evaluating it. Display
   the original source excerpt in Comint history and the transcript.
3. During setup, install distinguishable primary and continuation prompts
   with a per-process marker. Match them across output chunks, hide the
   marker in the transcript, and mark the session ready again at the
   primary prompt. While a send is pending or the shell is busy, reject
   additional editor sends with a message. Keep ordinary manual input
   available in the shell buffer. If sent code changes prompt behavior,
   closes the shell, or leaves readiness unclear, report it and require
   explicit recovery before accepting more sends.
4. Report process exit in the transcript and clear its ready state. Require
   a fresh explicit start after exit and preserve the previous transcript.
   Avoid changing or mixing destinations when two projects have sessions.
   An interrupt uses normal Emacs process controls and readiness follows
   the shell's next primary prompt.

The transport can later support inserting a draft into an Emacs terminal
buffer with bracketed paste. Comint is the first backend because it lets
Emacs own the transcript and keep one persistent process per project.
The package leaves outside terminal sessions under the user's control.

## Eglot

Register `rcrs-mode` in `eglot-server-programs` with the explicit language
ID `rcrs` and an argument vector ending in `--lsp`. Respect an existing
user registration. Users can run `M-x eglot` or opt in to
`eglot-ensure` in a mode hook. Use Eglot's standard integrations for
Flymake diagnostics, ElDoc hover, Xref definitions, Imenu document
symbols when supplied by Eglot, and completion at point. Keep all buffer
positions in Emacs units until Eglot encodes them for the server.

Pass the project root through Eglot and allow users to set the server's
`cwd` and `path` through `eglot-workspace-configuration`. Server and
inferior processes remain independently scoped, so LSP reads source
snapshots without seeing the inferior shell's live state. Document how
to point Eglot at a locally built rcrs binary, and how to recover from
a missing binary or a server older than `--lsp`.
[GNU Emacs Eglot manual](https://www.gnu.org/software/emacs/manual/html_mono/eglot.html)

## Implementation and acceptance

1. Install the package into a clean Emacs profile. Check mode selection
   for the rcrs startup file, shebangs and extensions. Exercise Font Lock
   and Imenu with ERT fixtures covering here documents, doubled
   apostrophes, nested native forms, both dialects and classic mode.
   Edit an opening quote or heredoc terminator and check that highlighting
   recovers on following commands.
2. Launch a real inferior rcrs in batch Emacs. Send an unsaved region
   with apostrophes, non-ASCII text and a quoted heredoc, then send a
   second region that calls the first region's function and reads its
   variables. Exercise a directory change, separate project sessions,
   a rejected incomplete region, exit and explicit restart, and a
   command that reads stdin while an editor send is attempted.
3. Open a test `rcrc` with Eglot, hover on `bind`, use Xref to jump to a
   redefined `fn cd`, complete `bind emacs ctrl-o editor push-l`, and
   observe Flymake diagnostics updating after edits around an emoji.
   Test a literal project source path and verify that an Eglot connection
   works with the inferior shell stopped. Run the package's loading and
   byte-compilation checks on the minimum Emacs version and a newer
   release.
