# VS Code extension

The first release provides an `rcrs` language extension for Visual Studio
Code. It highlights scripts and configuration, sends unsaved code to a
persistent shell, and connects to the [rcrs language server](language-server.md).
Keep the source-selection and evaluation behavior consistent with the
[Emacs package](emacs.md). Use VS Code's editor, Problems panel, Outline,
Command Palette, and integrated terminal for the interface. See the [extension guide](../../editor/vscode/README.md) for installation.

## Package and activation

Keep the extension in `editor/vscode/` under the repository license. Use
a TypeScript extension host entry point, declarative language contributions,
and `vscode-languageclient/node` for stdio LSP. Package a VSIX that users can
install from a checkout. The extension uses the installed `rcrs` binary.
Pin the minimum VS Code version to the APIs and language client used and test
that version alongside current VS Code. Start with desktop VS Code on macOS
and Linux. Document setup for local development and installing the VSIX.
[Extension manifest](https://code.visualstudio.com/api/references/extension-manifest)

Register the language ID `rcrs` for `*.rcrs`, `rcrc`, the conventional
`rcrs/rc` startup path, and shebangs invoking `rcrs` directly or through
`env`. Preserve language detection for generic `.rc` files and classic
`rc` shebangs. Users can opt in through **Change Language Mode** or
`files.associations`. Match the standard startup path with a filename
pattern and document the association for custom startup paths.

Keep language contributions usable without the binary. Run language
services and shell commands in the workspace extension host. For SSH,
dev containers, and WSL, the binary and executable settings refer to that
host. The first release leaves remote process features disabled pending
verification of URI translation on a remote host. In browser and virtual
workspaces, declarative syntax support is available where the extension
contributes its grammar.
[Remote extension hosts](https://code.visualstudio.com/api/advanced-topics/remote-extensions)
[Virtual workspaces](https://code.visualstudio.com/api/extension-guides/virtual-workspaces)

## Editing

Use a TextMate grammar with the scope `source.rcrs` and standard VS Code
scopes so installed themes can color it. Add a language configuration
for `#` line comments, bracket matching and selection, and conservative
indentation of groups and lists. Skip smart single-quote pairing inside
strings because doubled apostrophes have meaning in rc. Where a grammar
rule cannot reliably distinguish dialects, show a shared lexical scope and
leave validity to the parser selected for the workspace.
[Syntax Highlight Guide](https://code.visualstudio.com/api/language-extensions/syntax-highlight-guide)

| Source | Expected highlighting |
| --- | --- |
| Comments and strings | Recognize a comment at a token boundary, single quotes, doubled apostrophes, and multiline strings. |
| Heredocs | Capture the literal terminator, including a quoted terminator or descriptor redirect. Treat the body as text and resume normal highlighting after the matching line. Highlight expansions for unquoted terminators where the grammar can identify them. |
| Names and keywords | Highlight literal `fn` names, assignment names, control forms, and expansion operators such as `$#`, `$"`, `*{`, and `*_{`. |
| Structured syntax | Recognize nested lists and dictionaries, `lam{...}`, `*{...}`, `*_{...}`, and the distinction between `|` and `|>`. |

Add small snippets for a named function, a heredoc, and a data pipeline.
Use Outline and **Go to Symbol** for navigation when the server is running.
Keep semantic tokens, formatting, and refactoring available as later
server capabilities.

## Language server and settings

Run `rcrs --lsp` over stdio in trusted workspaces with the `rcrs` selector.
Show syntax diagnostics in Problems, documentation in hover, document
symbols in Outline, and definitions and completions through the normal
editor commands. Offer **rcrs: Restart Language Server** and a dedicated
**rcrs Language Server** output channel for start failures and logs. Check
the initialize response for supported capabilities and present a single
actionable error if the binary is missing or too old.
[Language Server Extension Guide](https://code.visualstudio.com/api/language-extensions/language-server-extension-guide)

| Setting | Default | Behavior |
| --- | --- | --- |
| `rcrs.executablePath` | `rcrs` on the extension host's PATH | Overrides the executable for analysis, LSP, and consoles. |
| `rcrs.dialect` | `plan9port` | Selects Plan9Port or Rakitzis. |
| `rcrs.rcCompat` | false | Uses classic syntax when enabled. |
| `rcrs.analysis.cwd` | Owning workspace folder | Optional working directory for literal source resolution. |
| `rcrs.analysis.path` | Empty list | Optional Plan9Port source search directories. |
| `rcrs.console.startupFile` | Unset | Sources the selected file when the user starts a new managed console. |

Apply the same dialect and compatibility flags to all process types,
including an explicit native-mode flag when classic compatibility is off.
Use one server per workspace folder so two folders can have different
settings. Provide only that folder as the server's root and pass its
`cwd` and `path` in initialization options. Resolve relative configured
paths from that folder. A loose local file uses its containing directory
for process context and has no workspace sources by default. Restrict
each client to its documents so diagnostics appear once. Recreate the
affected server on settings changes and tell the user when an existing
console needs restarting to pick them up.

Declare limited support for Restricted Mode. Leave the grammar, snippets,
and editing configuration available. Gate executable launch, selected-code
execution, and startup files on Workspace Trust. Workspaces can set paths
in trusted windows. Pass executable paths and arguments as separate values
to the process API. Opening a file or starting LSP performs analysis.
Only explicit run commands evaluate source.
[Workspace Trust Extension Guide](https://code.visualstudio.com/api/extension-guides/workspace-trust)

## Run code from the editor

Use an extension-owned **rcrs Console** in the integrated Terminal panel.
A VS Code `Pseudoterminal` presents a pipe-backed `rcrs -p -i` process, with
basic line input, history, and an output transcript. Start one console per
workspace folder or loose-file directory. Allow extra named consoles and
show the chosen destination when sending. Subsequent sends share that
console's cwd, variables, and functions. Keep ordinary foreground program
input available in the console while editor sends are paused.
[VS Code Terminal and Pseudoterminal APIs](https://code.visualstudio.com/api/references/vscode-api#Pseudoterminal)

Also offer **rcrs: Open Terminal** to launch the full shell in a regular
integrated terminal. This is where users run full-screen programs and use
the native rcrs line editor and job control. The managed console owns the
send commands. A regular terminal may contain a draft or a running process,
so editor sends never target whichever terminal happens to be active.

| Command | Behavior |
| --- | --- |
| **rcrs: Start Console** | Start or show the associated console. |
| **rcrs: Select Console** | Pick a live destination by workspace and session name. |
| **rcrs: Send Selection** | Send the active selection from the editor, including unsaved changes. |
| **rcrs: Send Function** | Send the innermost complete named function at the cursor. |
| **rcrs: Send File** | Explicitly send the entire editor buffer, including unsaved changes. |
| **rcrs: Restart Console** | Confirm replacing a live console and preserve its old transcript. |

Put send commands in the Command Palette and the rcrs editor context menu.
Document an optional `Shift+Enter` binding for **Send Selection** scoped to
an rcrs editor with a selection. For multiple selections, require the
user to select a single span. Keep sending the entire file an explicit
choice.

1. Capture the document version, selected text, and destination. Check
   the exact source asynchronously with `rcrs --analyze -`. Convert its
   UTF-8 byte ranges to VS Code UTF-16 positions and show the first
   error in the editor and Problems. Scope send diagnostics separately
   from LSP and clear them on edit or retry. For **Send Function**, expose
   the analyzer's existing function extent as an additive batch field
   and use it to select the complete function in the unsaved snapshot.
   Recheck that selection independently. This also works with LSP off.
2. Send a single logical `builtin eval` command with the source as one
   rc-quoted word. Double apostrophes, preserve multiline input and heredoc
   boundaries, and add a newline to submit the outer command. Show the
   original source in the transcript. Install distinguishable primary
   and continuation prompt markers when starting the console, and
   recognize markers split across output chunks. Hide the markers from
   the transcript.
3. Accept an editor send only at a confirmed primary prompt with no
   pending manual input. Abort a pending send if the document changed,
   the destination changed, or the console accepted other input during
   analysis. Reject additional sends while a command is running. Keep
   interrupt and EOF controls scoped to the console's process. If prompt
   tracking breaks, request an explicit restart. On close or extension
   deactivation, stop managed processes and cancel outstanding checks.

## Implementation and acceptance

1. Build and install a VSIX in an Extension Development Host. Test file
   associations and tokenize fixtures with the VS Code TextMate engine.
   Inspect scopes in a stock light and dark theme. Edit an unfinished
   quote and a heredoc terminator and verify highlighting recovers.
2. Verify LSP hover on `bind`, editor-action completion, Outline, and a
   definition jump across a literal source path. Check diagnostics after
   editing text containing emoji and CRLF. Open two workspace folders
   with different dialects, test restart and missing-binary behavior,
   and verify Restricted Mode leaves editing available without launching
   processes.
3. Send an unsaved function and a quoted heredoc to a real console.
   Call that function and read its variables in a second send. Exercise
   cwd changes, a busy child reading stdin, a source edit during
   preflight, and a console exit and restart. Verify no code reaches
   another console or an unrelated integrated terminal.
4. Test a local release VSIX on macOS and Linux. For remote support,
   repeat the language-server and console smoke tests on one Unix
   remote extension host and verify child processes start on that host.
