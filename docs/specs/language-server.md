# Language server and interactive analysis

The first release uses one Rust analysis library for `rcrs` source. The
interactive shell calls it in process. Editors and agents can start
`rcrs --lsp` as a separate process that uses the same library. The first
release focuses on diagnostics, documentation at the cursor, and jumping
to named function definitions. Reuse the [core grammar](core.md),
[completion context](completion.md), and [shared documentation](self-documenting-help.md).

## Architecture

Keep parser and source analysis code independent of the evaluator, terminal
editor, and Language Server Protocol. Begin with a library module in this
repository. The analyzers and protocol adapter ship from the same revision
as the shell so new syntax and dialect differences have one implementation.
A separately packaged server executable can use the same library if needed.
[Rust-analyzer architecture](https://rust-analyzer.github.io/book/contributing/architecture.html)

| Client | Entry point | Context it supplies |
| --- | --- | --- |
| Interactive `rcrs` | Rust API | Current draft bytes and cursor, dialect and compatibility mode, cwd, and a snapshot of the visible command and function names. |
| Editor or agent | `rcrs --lsp` over stdio | Versioned open documents, workspace roots, and explicit analysis settings. The server process has its own context. |
| Batch tool or agent | `rcrs --analyze FILE` | One file, or `-` for stdin. Use the same dialect and compatibility switches as `--check`. Return structured analysis on stdout. |

The library accepts a source snapshot and returns byte ranges, diagnostics,
symbol information, completion candidates, and references into the help
catalog. Context captured from a live shell is read-only and bounded to
the facts needed for resolution. The editor can attach the appropriate
keymap and shortcut information when it renders a help entry. Protocol
objects and terminal display formatting belong to the respective adapters.

## What analysis knows

Use the core lexer and grammar for complete code. Add a tolerant analysis
path for incomplete input. Recover at command boundaries where possible
and preserve spans for valid code on either side of an error. An unfinished
quote, group, data literal, or here-document in a live draft is pending
input. Explain what would complete it. At file EOF, report incomplete
syntax as a diagnostic. Keep `--check` and actual execution on their
existing strict grammar path.

- Index literal named `fn` definitions and calls. For straight-line
  top-level code, use the last preceding definition that reaches the call.
  A bodyless `fn NAME` removes that definition. For branch-dependent code,
  include the definitions that could reach the call and indicate when the
  function could be absent. For calls inside deferred function bodies, use
  possible definitions unless the calling context establishes a winner.
  Include literal assignments and variables as completion and hover support
  grows. Defer bulk rename and references through generated source.
- Treat dynamically chosen command names, computed functions, `eval`, and
  computed source paths as unknown when their targets cannot be established
  from the input. A missing external executable is contextual information.
  It does not make a syntactically valid script invalid.
- Follow literal `.` paths within roots supplied through `workspaceFolders`
  or `rootUri`. Set an absolute `cwd` and optional `path` list in the
  same client settings to model source lookup. By default the containing
  workspace root supplies the working directory. Plan9Port uses the
  configured `path` for lookups outside the direct-path forms. Rakitzis
  resolves relative filenames from the configured working directory.
  Prefer open buffers for sourced files. Stop on source cycles and leave
  computed paths unresolved.
- The shell can report that `cd` currently resolves to a user function and
  also has a builtin definition. The editor may only know about a definition
  written in the open `rcrc`. Label the origin of each result. Only offer
  go-to-definition when a source location is known. A live function defined
  at the prompt can still show its definition as text.
- Analyze files without sourcing startup configuration, evaluating buffers,
  or invoking embedded commands. Treat completion providers and prompt
  callbacks as runtime facilities. The analysis library can offer static
  candidates while the shell retains its existing live completion path.

## Documentation and completion

Resolve help from the shared catalog by command and subcommand, editor
action, setting name, or syntax token. Hover uses the same summary, usage,
examples, and related topics that the shell help browser uses. Completion
items can carry a reference to a topic and fetch its full documentation
on resolve. The LSP server includes source definitions where available.
Effective shortcuts and other live settings appear only when the requesting
client has an explicit session context for them. Shell clients can query
structured `help` in native rcrs mode and `bind` in an interactive session.

For document-independent access, the server advertises
`capabilities.experimental.rcrsHelp` with value `1`. The `rcrs/help` request
accepts either a `query` string or a `category` and canonical `name`. Both
forms return a list of catalog records. An exact lookup returns at most
one record and a query uses the same ranking as `help search`. No match
returns an empty list. Include the summary, usage, examples, and related
topic identifiers from the shared catalog, plus availability in the active
dialect and mode. Catalog lookups work before opening any document and
can describe topics unavailable under the selected compatibility mode.

```json
{"jsonrpc":"2.0","id":1,"method":"rcrs/help","params":{"category":"action","name":"editor push-line"}}
```

Useful early completions include an editor action after `bind emacs KEY
editor`, a function name in command position, and the `rcrs` and `json`
format names after `to`, `encode`, `read`, and `parse`. Use the parser's replacement spans and quote
state. Leave inference for dynamic list elements and dictionary keys to a
later milestone. Known usage such as `get PATH VALUE`, including the
implicit incoming value in `|>` stages, belongs in hover and later signature
help.

## Protocol and command line

- Start a local server with `rcrs --lsp`. Use LSP 3.17 over stdio and keep
  stdout reserved for protocol messages. Support initialization, shutdown,
  whole-document open/change/close synchronization, diagnostics, hover,
  definition, document symbols, and catalog lookup first. Use `rcrs` as
  the document language identifier. Add completion and completion resolve
  after the shared context returns stable replacement ranges.
- Advertise `documentFormattingProvider` and implement
  `textDocument/formatting` for open buffers. Use the shared source
  formatter with the server's active syntax settings and canonical
  indentation. Return UTF-16 edits relative to the supplied buffer,
  or an empty array if it is already formatted or cannot be parsed.
- Use UTF-16 positions for the initial LSP adapter. Translate them to
  zero-based, half-open byte ranges at the library boundary. Test conversions
  around non-BMP characters, combining characters, and CR, LF, and CRLF
  line endings. Reject source
  that cannot be represented as LSP text instead of returning misleading
  positions. The parser and `--check` continue accepting Unix source bytes.
- Use the selected dialect and native or classic mode throughout a request.
  By default use `rcrs`'s invocation settings. Editors can supply
  `dialect` (`plan9port` or `rakitzis`) and `rc_compat` in
  `initializationOptions` or in the `rcrs` settings object sent by
  `workspace/didChangeConfiguration`. Neither file extension nor a failed
  parse switches modes implicitly.
- Capture the latest document version known to the server when it receives
  a request. Drop canceled or stale work. Publish an empty diagnostic list
  when a document has no remaining problems or closes. The interactive
  adapter also discards results for drafts that changed during analysis.
- Batch `rcrs --analyze FILE` emits one JSON object with `version`, `dialect`,
  `rc_compat`, `diagnostics`, and `symbols`. Diagnostics include stable
  codes, severity, message, and byte range. Symbols include name, kind, and
  definition range where available. Use display-safe escapes in JSON for
  names that contain invalid UTF-8 and keep byte positions exact. Exit 0
  with no errors, 1 when analysis reports an error, and 2 for argument or
  input failures. The command emits the analysis object even when the
  source has a syntax error.

[Language Server Protocol 3.17](https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/)

## Advisory diagnostics

The shared analyzer reports these native-mode advisories in
`rcrs --analyze FILE` and the language server. `--check` remains parse-only.
Batch analysis returns a nonzero status for errors. It reports advisories
in the JSON output for consumers that want to apply their own thresholds.

| Code | Severity | Trigger |
| --- | --- | --- |
| `structured-command-application` | Warning | A recognizable structured value enters a stdout pipe or redirection as command words. |
| `structured-boolean-as-status` | Warning | A recognizable boolean result appears in a status-only condition. |
| `unused-structured-result` | Information | A recognizable value-only command result is discarded. |

Analysis uses literal and straight-line facts. It does not evaluate source,
read its data inputs, or resolve unknown dynamic callables.

The command-application warning follows the [native byte-pipe
behavior](../superpowers/specs/2026-12-21-rc-word-lists-and-structured-values-design.md#handoff-to-unix-byte-pipes-rc-06).
Report a warning when a structured value can enter `|` or an ordinary stdout
redirection in command position, causing the first recursively flattened word
to select the command. The rule covers recognizable structured producers, literal bindings,
qualified library names, and directly imported library aliases.
Make the risk especially clear for values read or parsed from external input.

```rc
:read json settings.json | wc -l
```

Example warning: Structured data entering `|` is flattened and executed.
Use `|> :to FORMAT` to serialize it, or pass the value as arguments to an
explicitly named word-oriented command using `**{...}` for a producing
call. An explicit choice of data consumer, such as `:to json`, resolves
this warning. Ordinary rc argument-list dispatch is
legal and retains its existing behavior. Run this rule only in dialect modes
that implement the revised structured-value semantics. When type or command
resolution is unknown, communicate the uncertainty; the absence of a warning
is insufficient to establish that an input cannot lead to command execution.

The unused-result and boolean rules apply to operations
with known value-only behavior, and for boolean values in status-only
conditions. A deliberate discard or a call for its ordinary side effects is
valid. Prefer precise findings over warnings on every structured call.

Acceptance cases include direct expansions, structured-returning calls,
file-backed data flowing through variables, explicit encoding and unpacking,
incomplete code, classic compatibility modes, matching batch/editor
diagnostics and analysis that never invokes a project command. Editor quick
fixes can offer explicit alternatives where the desired transformation is
clear; do not guess a serialization format on behalf of the author.

## Implementation and acceptance

1. Expose a shared analysis API and a batch command. Analyze complete and
   partial functions, both dialects, and a literal data pipe. Keep strict
   `--check` results intact. Check that analysis of a script containing
   writes, external commands, and command substitutions causes no side
   effects.
2. Connect interactive help and diagnostics. Inside a draft containing a
   conventional `cd` wrapper, show both the documented builtin and the
   currently resolved function where appropriate. Confirm that a continued
   heredoc stays pending and that editing a broken line leaves usable help
   on unrelated commands.
3. Add the stdio server and verify it from a protocol harness and Emacs.
   Open a test `rcrc`, hover on `bind`, and jump from a `cd` call to a literal
   `fn cd` definition. Test a redefinition followed by function removal.
   Verify document symbols and diagnostic ranges after edits before an
   emoji, document close, cancellation, and rapid changes. In a separate
   session with no open documents, verify exact catalog lookup and task
   search against the shell's help for the same topics.
4. Add completion and workspace context. Compare a shell completion and
   an LSP completion for `bind ... editor` and make their documentation
   agree. Analyze a workspace with literal and computed `.` paths. Confirm
   only permitted literal paths are followed and that a source cycle
   terminates cleanly.
