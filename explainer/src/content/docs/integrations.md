---
title: Analysis, LSP, and editor clients
description: See how the same language analysis powers command-line JSON, live editor features, and code sending.
---

The language server and the editor consoles solve different problems. Analysis answers questions about source text. The managed console lets you explicitly send that text to a persistent shell, where it can update variables, define functions, and start processes.

```text
                   ┌─ --analyze → JSON with byte ranges
rcrs source → AST ─┤
                   └─ --lsp     → cached analysis → editor ranges

selected source → check → persistent rcrs console → evaluate
```

## One static analysis API

`analysis::analyze(source, options, input)` takes bytes plus dialect and compatibility options. It uses the recovering parser, indexes definitions, and builds a control-flow representation. The result contains diagnostics, symbols, and the facts used to resolve references at a cursor. An incomplete construct is a diagnostic in `Input::File`. In `Input::Draft`, an incomplete diagnostic goes into `pending`, which lets the interactive editor distinguish a continuation from an invalid line. [Analysis API](https://github.com/dnusinow/rcrs/blob/main/src/analysis.rs) · [Flow and resolution](https://github.com/dnusinow/rcrs/blob/main/src/analysis/flow.rs)

Try the JSON entry point from a native shell. The source declares a function and calls it, but the command prints analysis, with byte positions for the function symbol.

```sh
printf 'fn greet { echo hello }\ngreet\n' | rcrs --analyze -
```

## How the editor gets a definition

1. Your editor starts `rcrs --lsp`. The stdio transport reads and writes JSON-RPC messages framed by `Content-Length`.
2. Opening or replacing a document updates its text, line index, and cached `Analysis`. The server publishes diagnostics for that document.
3. A definition request supplies a document URI and an LSP position. `Lines` converts the UTF-16 position to a byte offset so analysis can find the token and its binding. The result goes through the reverse conversion on its way back to the client.
4. When the analysis encounters a literal source reference, the workspace resolver can inspect eligible files inside workspace roots. It prefers the editor's open buffer for a matching path, so unsaved edits can affect the answer.

[Server dispatch](https://github.com/dnusinow/rcrs/blob/main/src/lsp.rs) · [Position conversion](https://github.com/dnusinow/rcrs/blob/main/src/lsp/text.rs) · [Workspace source lookup](https://github.com/dnusinow/rcrs/blob/main/src/lsp/workspace.rs)

LSP completion uses `completion_context` and `static_completions` from analysis. The terminal session has access to live shell state and programmable completions, so its candidate list can differ. The custom `rcrs/help` request exposes catalog records on demand, even before a document is opened. [Language server contract](https://github.com/dnusinow/rcrs/blob/main/docs/specs/language-server.md) · [Terminal completion and help](../completion/)

## When you send code from an editor

| Client | Editing and inspection | Explicit execution |
| --- | --- | --- |
| Emacs | `rcrs-mode` supplies highlighting and integrates with Eglot. | Send a region or buffer to the inferior rcrs process. |
| VS Code | TextMate and snippets cover local editing. A trusted desktop workspace can start the language server. | Send a selection, function, or file to a managed console. Open Terminal starts a separate native interactive session. |

The editor integrations validate source before sending it. Execution then takes place inside the chosen console, so the same example can see the working directory, variables, and functions left by earlier sends. LSP diagnostics and hover never require that console state. [Emacs package](https://github.com/dnusinow/rcrs/blob/main/editor/emacs/README.md) · [VS Code extension](https://github.com/dnusinow/rcrs/blob/main/editor/vscode/README.md)
