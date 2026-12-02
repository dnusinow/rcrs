# rcrs specification, draft

## Detailed specifications

- [Shell core](specs/core.md)
- [Line editing](specs/line-editing.md)
- [Job control](specs/job-control.md)
- [History](specs/history.md)
- [Themes](specs/themes.md)
- [Completion](specs/completion.md)
- [Daily-driver roadmap](specs/daily-driver.md)
- [Structured values and data readers](specs/structured-values.md)
- [Data access, collection operations, and data pipes](specs/data-operations.md)
- [Type inspection and conversion](specs/data-types.md)

## Compatibility targets

The default language follows plan9port on Unix. Use Tom Duff's paper for the
language model and the pinned plan9port parser, manual, and runtime to resolve
observable details. Provide a selectable Rakitzis Unix rc dialect where the
implementations disagree. Both dialects share the Rust lexer, parser, evaluator,
and process runtime. The proposed selector is
`--dialect=plan9port|rakitzis`, with the selection propagated to child rcrs
invocations so upstream tests can launch nested shells.

| Feature | plan9port default | Rakitzis dialect |
| --- | --- | --- |
| Conditional alternative | `if not` | `else` |
| Flatten a list into one word | `$"name` | `$^name` |
| Basic command substitution | Backquote followed by a braced command | Also accepts a single command word |
| Source a file by name | Search `$path` | Open the supplied path |
| Command status | String status, with pipeline status encoded using separators | List of numeric or signal statuses |
| Rakitzis extensions | Follow plan9port's builtins and grammar | Cover `return`, `break`, `continue`, here strings, `bqstatus`, and the `prompt` function |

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
  An empty quoted word is a one-element list containing an empty string.
  Handle comments, escaped newlines, significant newlines, reserved words in
  context, and implicit concatenation according to the selected grammar.
- **Lists and expansion.** Variables and evaluated words are lists. Preserve
  element boundaries during variable and argument expansion, including spaces
  and empty elements. Implement assignments, temporary assignments, computed
  names, one-based subscripts, counts, and dialect-specific flattening.
  Concatenation pairs equal-length lists or broadcasts a singleton.
  Track wildcard eligibility so quoted metacharacters stay literal.
- **Substitution and patterns.** Implement command substitution with rc's
  `ifs` rules and dialect-specific explicit separators. Implement globbing
  and `~` matching with dialect-specific pattern behavior and preserve an
  unmatched filename pattern according to the reference.
- **Commands and scope.** Support sequences, groups, subshells, boolean
  operators, pipelines, asynchronous commands, functions and their positional
  parameters, sourced files, `if`, `for`, `while`, and `switch`/`case`.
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
are defined from ordinary rc lists, with individual commands for live edits.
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
