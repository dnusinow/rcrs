# rcrs specification, draft

## Detailed specifications

- [Shell core](specs/core.md)
- [Command substitution](superpowers/specs/2026-12-12-command-substitution-design.md)
- [Line editing](specs/line-editing.md)
- [Keymaps and command help](specs/keymaps.md)
- [Self-documenting help](specs/self-documenting-help.md)
- [Live configuration](specs/live-configuration.md)
- [Preferences TUI](specs/preferences-tui.md)
- [Language server and interactive analysis](specs/language-server.md)
- [Emacs package](specs/emacs.md)
- [VS Code extension](specs/vscode.md)
- [Job control](specs/job-control.md)
- [History](specs/history.md)
- [Themes](specs/themes.md)
- [Programmable prompt themes](specs/programmable-themes.md)
- [Completion](specs/completion.md)
- [Daily-driver roadmap](specs/daily-driver.md)
- [Shell quality of life](specs/quality-of-life.md)
- [Structured values and data readers](specs/structured-values.md)
- [Proposed native argument and structured value revision](superpowers/specs/2026-12-21-rc-word-lists-and-structured-values-design.md)
- [Data access, collection operations, and data pipes](specs/data-operations.md)
- [Type inspection and conversion](specs/data-types.md)

## Compatibility targets

The default language builds on plan9port on Unix. The
[structured values revision](specs/structured-values.md) specifies the rcrs
extensions to assignment and expansion. Use `--rc-compat` for classic
behavior and test it against the pinned upstream implementations. The
dialect selector is
`--dialect=plan9port|rakitzis`, with the selection propagated to child rcrs
invocations so upstream tests can launch nested shells.

| Feature in `--rc-compat` | plan9port default | Rakitzis dialect |
| --- | --- | --- |
| Conditional alternative | `if not` | `else` |
| Flatten a list into one word | `$"name` | `$^name` |
| Basic command substitution | Backquote followed by a braced command | Also accepts a single command word |
| Source a file by name | Search `$path` | Open the supplied path |
| Command status | String status, with pipeline status encoded using separators | List of numeric or signal statuses |
| Rakitzis extensions | Follow plan9port's builtins and grammar | Cover `return`, `break`, `continue`, here strings, `$bqstatus`, and the `prompt` hook |

For corner cases, record the reference revision, dialect, input, argv, stdout,
stderr, and process exit status. Check host-dependent output against the
reference on the same OS. Plan 9 programs and namespaces are outside the Unix
runtime target. The language contract includes rc syntax used to invoke them.

References: [Duff's rc paper](https://9p.io/sources/plan9/sys/doc/rc.ms) ·
[Plan 9 rc(1)](https://9p.io/magic/man2html/1/rc) ·
[plan9port rc(1)](https://9fans.github.io/plan9port/man/man1/rc.html) ·
[Rakitzis rc(1) at the imported revision](https://github.com/rakitzis/rc/blob/418fa950edc3584d7be01c8cb982c39c933bee93/rc.1)

## Language contract

- **Tokens and words.** Preserve source spans and quoted fragments. Apostrophes
  quote literal text, with doubled apostrophes representing one apostrophe.
  Native rcrs also accepts double quotes for literal text, with doubled double
  quotes representing one double quote. For example, `git commit -m "Fix startup"`
  passes one message argument. Dollar signs and backslashes inside either kind
  of quotes are literal. The plan9port list join `$"name` keeps its meaning.
  To pass literal double quotes from older scripts, enclose them in apostrophes,
  as in `echo '"hello"'`. Classic mode keeps the original quoting rules.
  An empty quoted word is an empty string in rcrs and contributes one empty
  element to a classic rc word list.
  Handle comments, escaped newlines, significant newlines, reserved words in
  context, and implicit concatenation according to the selected grammar.
- **Lists and expansion.** In rcrs mode, use `=` to bind scalar or collection
  values, `()` for ordinary argument sequences, and `{{...}}` for structured
  lists and dictionaries. Preserve nested values. Use `*{...}` for one-level
  unpacking, `**{...}` for recursive word projection, or `$"` to project and
  join words. Classic mode retains flat word lists, temporary
  assignments, computed names, one-based subscripts, counts, dialect-specific
  flattening, and pairwise or singleton-broadcast concatenation.
  Track wildcard eligibility so quoted metacharacters stay literal.
- **Substitution and patterns.** In native mode a backquote captures
  stdout from a braced command and splits it on the bytes in `ifs`.
  Bind `ifs` in a scoped block (`ifs=$nl { ... }`, `ifs=$nul { ... }`,
  `ifs='' { ... }`) to choose separators for a capture without changing the
  caller's `ifs`. The default separators are space, tab, LF and CR. With
  `ifs=$nul`, the capture can decode NUL-delimited filenames. A failed
  producer stops the enclosing command unless `set -o rc-substitution` is
  active. `$bqstatus` records the producer's outcome. Double backquotes
  (` ``SEP{...} `), Rakitzis single-word substitutions, and `<<<` here
  strings belong to `--rc-compat`.
  Implement globbing and `~` matching with dialect-specific behavior.
- **Commands and scope.** Support sequences, groups, subshells, boolean
  operators, pipelines, asynchronous commands, functions and their positional
  parameters, sourced files, `if`, `for`, `while`, and `switch`/`case`.
  Both dialects in rcrs mode accept `} else {`, `if not`, `break`, `continue`,
  and `return [STATUS]`. The loop commands affect the innermost active loop.
  `return` ends the current function and preserves its status when omitted.
  In rcrs mode, `lam{ ... }` constructs an anonymous function and `|>` passes
  a structured result as the last argument of the next command. See
  [data operations](specs/data-operations.md) for their value and scope rules.
  Build precedence tests from the reference grammars, especially where
  assignment, negation, redirection, or control flow nest with a pipe.
- **Processes and I/O.** Implement ordered redirects, explicit descriptor
  selection, descriptor duplication and close, here documents, and
  process substitution. Preserve argv and path bytes at the Unix boundary.
  Match each dialect's environment encoding, command search, pipeline
  truth rules, signal status, background wait behavior, and numeric exit
  mapping at the process boundary.
- **Entry points.** Accept scripts, stdin, and `-c`; implement startup and
  positional arguments by dialect. Add a parse-only `--check FILE` entry
  point for syntax verification, with diagnostics on stderr and no command
  execution or startup scripts.

## Interactive design

Reuse the language parser for multiline input, highlighting, and completion
at the cursor. Ship editable history and incremental search, Emacs and vi
keymaps, primary and continuation prompts, foreground/background job control,
and terminal restoration after foreground jobs. Keep terminal editing behind
an interface so the choice of Rust line editor can follow a prototype. Themes
can use lists of dictionary records, with individual commands for live edits.
Segments can display built-in context, such as working directory and command
status, or the captured output of an rc function.

Use a native completion registry first. Providers receive the command,
arguments, cursor position, and replacement span. They return candidate values
with optional descriptions, grouping, and a suffix policy. The editor quotes
insertions for rc and offers command/path fallback, menu navigation, and
context-aware option and subcommand suggestions. Begin with static definitions
and opt-in executable providers. Keep candidates as data through insertion.

For reuse, import completion data and port high-value command definitions
first. Bash providers rely on `complete`, `compgen`, and `COMP_*` state.
Zsh providers rely on functions and completion widgets such as `compadd`,
with access to the active completion context. Prototype opt-in adapters
that run these scripts in their own shell and translate candidate data.
Evaluate Bash and Zsh independently, including fidelity, startup cost,
version dependencies, and handling of filenames containing spaces and
apostrophes. Completion definitions that execute code are trusted plugins
and should be explicitly configured by the user.

References: [Bash programmable completion](https://www.gnu.org/software/bash/manual/html_node/Programmable-Completion.html) ·
[Zsh completion system](https://zsh.sourceforge.io/Doc/Release/Completion-System.html)

## Implementation and acceptance

1. Build the lexer and parser. Exercise the complete plan9port corpus through the
   syntax-only entry point, accounting for parser acceptance versus later
   checks such as a missing first `case` in a nonempty `switch`. Add structural
   assertions for grammar ambiguities. Compare parse structure or behavior
   with the pinned upstream reference.
2. Implement list expansion, builtins, execution, descriptors, and status.
   Use the imported enzv/rc fixtures and reference comparisons to seed tests
   for shared semantics and dialect differences.
   Run the unmodified Rakitzis trip suite to completion as a release gate
   for its dialect.
3. Add terminal editing, job control, themes, and completion. Verify them
   in a pseudo-terminal on Linux and macOS, including interruption, multiline
   input, and selection of filenames with spaces or apostrophes.
