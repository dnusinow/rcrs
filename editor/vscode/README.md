# rcrs for Visual Studio Code

Syntax highlighting, snippets, diagnostics, hover, completion, and
go-to-definition for rcrs scripts and configuration. Send unsaved source to
a persistent rcrs console from the Command Palette or editor context menu.

## Install

Build and install rcrs from the repository root.

```sh
cargo install --path .
cd editor/vscode
npm ci
npm run package
```

In VS Code, run **Extensions: Install from VSIX…** and select the generated
package. Open an `rcrc` or `.rcrs` file. For a custom startup file, use
**Change Language Mode** or add a `files.associations` entry for `rcrs`.
If VS Code cannot find the binary, set **rcrs: Executable Path** to its
absolute path. To use **Send Function**, install a build with function
extents in the `--analyze` JSON response.

## Work with a shell

1. Run **rcrs: Start Console** from the Command Palette.
2. Select source in the editor and run **rcrs: Send Selection**. Use
   **rcrs: Send Function** for the named function at the cursor or
   **rcrs: Send File** for the entire buffer. The extension checks the
   selected code before running it, including unsaved edits.
3. The console retains the working directory and shell variables and
   functions. Use **rcrs: New Named Console** and **rcrs: Select Console**
   to keep independent sessions in one workspace folder.

If you prefer a keybinding, add this to **Preferences: Open Keyboard
Shortcuts (JSON)**.

```json
{
  "key": "shift+enter",
  "command": "rcrs.sendSelection",
  "when": "editorTextFocus && editorLangId == rcrs && editorHasSelection && isWorkspaceTrusted"
}
```

The console runs through a pipe. **rcrs: Open Terminal** starts the full
shell in a separate integrated terminal with the native line editor and job
control. Managed consoles do not load startup configuration by default.
Set `rcrs.console.startupFile` to source a file when starting a console.
Ctrl-C interrupts a foreground command. During a manual multiline
continuation, Ctrl-C closes the console to discard the pending input.
Restart it with **rcrs: Restart Console**.

## Language server

On macOS and Linux, VS Code starts `rcrs --lsp` when a trusted workspace
opens an rcrs file. Use the normal VS Code commands for Problems, hover,
Outline, and navigation. Use **rcrs: Restart Language Server** if needed
and check **rcrs Language Server** in the Output panel for startup errors.

Set `rcrs.dialect` or `rcrs.rcCompat` for a workspace folder. Literal source
lookup can use `rcrs.analysis.cwd` and `rcrs.analysis.path`. Process
features are available in local desktop VS Code on macOS and Linux.
TextMate highlighting is available in Restricted Mode and virtual
workspaces where the extension contributions load. Remote workspace
process integration is deferred.

## Development

With a local rcrs build, run the extension tests from this directory.

```sh
RCRS_TEST_PROGRAM="$PWD/../../target/debug/rcrs" npm test
```

The [VS Code spec](../../docs/specs/vscode.md) describes the package and
the managed console.
