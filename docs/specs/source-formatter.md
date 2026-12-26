# A bundled source formatter for rcrs

**Status: proposed.** Someone reviewing a shell script should be able to spend their attention on which command runs, what arguments it receives, and where its output goes. Running the formatter should settle routine layout decisions. The same release of rcrs should produce the same bytes in a terminal, an editor, and CI.

## What using it looks like

Suppose a helper has grown from a one-liner into a function with a comment and two commands:

```rc
fn show-names {
# Keep the input filename as one argument.
cfg={:read json $1}
:get names $cfg   |>   :to json
}
```

Formatting it produces:

```rc
fn show-names {
    # Keep the input filename as one argument.
    cfg={:read json $1}
    :get names $cfg |> :to json
}
```

Long pipelines should be easy to scan from top to bottom. For example, this input:

```rc
:read json jobs.json |> :filter lam{ :get enabled $1 } |> :map lam{ :select-keys {{team,name,status}} $1 } |> :to json
```

becomes:

```rc
:read json jobs.json |>
    :filter lam{ :get enabled $1 } |>
    :map lam{ :select-keys {{team, name, status}} $1 } |>
    :to json
```

The pipe ends each continued line. A newline there is already legal rcrs source. The formatter can make the stages visible without introducing backslash continuations. A narrow terminal can soft-wrap the result independently.

## Command-line contract

Use an inspection-mode flag alongside the existing `--check FILE` and `--analyze FILE`. This keeps `rcrs fmt` available to run a user's script named `fmt`. Ship the formatter in the rcrs binary.

| Invocation | Result |
| --- | --- |
| `rcrs --format helper.rc` | Write the formatted file to stdout. |
| `rcrs --format -` | Read one source from stdin and write formatted source to stdout. |
| `rcrs --format --diff helper.rc` | Write a unified diff to stdout. Already formatted input produces empty output. |
| `rcrs --format --check helper.rc profile.rc` | Report paths that would change, suitable for CI. The existing standalone `rcrs --check FILE` still checks syntax. |
| `rcrs --format --write helper.rc profile.rc` | Update each changed file in place. Already formatted files retain their timestamps. |
| `rcrs --rc-compat --dialect rakitzis --format old.rc` | Parse and print according to the explicitly selected classic dialect. |

Use the same dialect and language-mode resolution as syntax checking. Formatting reads source without loading a startup file or evaluating any part of the script. Accept explicit file paths, including an extensionless `rcrc`; support `--` before a filename beginning with a dash. In the first release, callers supply the files to check. Recursive discovery would need rules for distinguishing rcrs files from unrelated `*.rc` files.

Output mode defaults to stdout for a single input. Check and diff accept a list of files or a single stdin stream. Write requires file paths. Conflicting output modes, missing inputs, and a mixture of stdin and files are usage errors. Human diagnostics go to stderr and identify the input and location where available.

| Exit | Meaning |
| --- | --- |
| 0 | Formatting or writing succeeded, or check/diff found clean input. |
| 1 | Check/diff found differences and all inputs were processed successfully. |
| 2 | Usage, read, parse, formatting, or write error. Errors take precedence over differences. |

Finish parsing and verifying each file before producing its output or replacing it. For batch operations report failures by path; successful writes to other files may already have completed. A failed or interrupted write must leave that target complete. Preserve executable permissions. For the initial writer, diagnose symlinks and multiply linked files before replacement to avoid silently replacing a link or splitting a hard-link set. Stdout, diff, and check can read through symlinks. Document the write policy alongside the flag.

## Proposed default style

Start with a single style. Four spaces fit existing scripts in the checkout. A soft limit of 100 display columns leaves room for useful shell commands while keeping a nested pipeline readable. Use fixed display-width rules independent of locale or terminal size. These are draft choices to evaluate on real scripts.

- Indent block contents one level. Align a closing brace with the command that opened the block. Put a function body on its own lines. Keep a single-command lambda inline if it fits and carries no intervening comment. Align a braced `else` with its matching closing brace where the selected grammar permits it. Preserve the source's conditional form.
- Separate command words and infix operators by one space wherever the grammar treats that boundary as whitespace. Keep syntactic units such as `name=value`, `^suffix`, `$list(1)`, `lam{`, `*{`, `**{`, and `>[2=1]` intact. Use a space after a dictionary colon or collection comma. Retain the internal punctuation of existing collection syntax, including an optional trailing comma.
- Keep a short pipeline on one line. If a chain exceeds the width, or the author already split its stages across lines, lay out one stage per line with one continuation indent. Keep redirects with the command they belong to, in source order. Preserve grouping, pipe types, and precedence in mixed pipelines. Keep a trailing comment attached to its original command or stage even when that requires exceeding the width.
- Keep short collections inline. For a long or already vertically arranged collection, use one entry per line, indent nested entries one level, and align closing braces with the opening construct. Keep ordinary rc argument sequences distinct from structured collections.
- Preserve paragraph breaks between commands, collapsing runs of blank layout lines to one. Keep comments in source order and attached to the same construct; preserve comment text, shebangs, and quoted content. Strip trailing *layout* whitespace. Preserve an existing consistent line-ending convention for layout, and use LF for newly formatted mixed layout. End nonempty complete files with a line ending where grammatically safe. Empty input stays empty.
- An indivisible word, literal, here-document, or explanatory comment may exceed the width. Preserve user spelling for quotes, words, variable names, delimiters, explicit concatenation and redirections. Initial formatting focuses on whitespace and indentation. Lint fixes, rewrites of old grammar, and reorganizing commands are separate operations.

## Shell-specific preservation rules

| Construct | Why formatting needs special care |
| --- | --- |
| Adjacency and quoting | `f=lam{ ... }` constructs a callable. A space before the brace can turn it into a temporary assignment. Adjacent word fragments, quoted wildcard characters, doubled apostrophes, split-substitution separators, and empty words can all change argv. Preserve the boundaries recognized by the parser. |
| Context-sensitive punctuation | `{{...}}` can begin a collection or adjacent command groups. Commas and colons have different roles inside and outside collections. In classic rc, `\|>out` can introduce a byte pipe and redirection. Always use the selected parser mode. |
| Here-documents | Preserve delimiter spelling and quoting, body bytes, terminator placement, and the order of multiple pending bodies. Keep the initiating newline correctly associated with its redirects. Copy the region verbatim whenever relayout would alter any of these properties. |
| Multiline words and continuations | A newline inside quoted text is data. An escaped newline or a significant unescaped newline can change token boundaries or terminate a command. Only insert or remove layout at a grammar-approved break. |
| Profiles and arbitrary bytes | The parser handles a top-level `config preferences` declaration as a special embedded document. Preserve the declaration verbatim initially and format the surrounding executable source. The CLI must preserve accepted non-UTF-8 bytes inside words and comments. Report malformed input using the existing parser's diagnostics. |

## Engine and integrations

Use the parser's decisions and the original source bytes. The current lexer supplies token ranges, skips comments, collects here-document bodies when consuming a newline, and revisits ambiguous brace candidates. A plain AST walk cannot recover discarded comments or original spelling. Extend the shared parse path with the lossless information the formatter needs: original token slices, gaps containing comments and whitespace, and explicit spans for opaque regions. Group those slices using the parsed command and expression structure. Retain an original-to-formatted position map, or equivalent edits, for editor clients. The existing stored-function printer serves function inspection and export and can continue to produce normalized source for those callers. [Parser](../../src/core/syntax.rs) · [Stored-function printer](../../src/core/format.rs)

A formatter call takes source bytes and explicit syntax options and returns a candidate layout or a diagnostic. Reparse the candidate in the same mode before exposing it. Compare executable structure while ignoring source positions and layout-only separators, retaining word kinds, grouping, argument boundaries, redirects, and literal data. Check preserved spans separately since structural equality omits comments. On a mismatch, report an internal formatting error and preserve the input. Test idempotence independently: formatting the result a second time must produce identical bytes.

| Surface | Behavior |
| --- | --- |
| CLI | Full-document formatting is the first deliverable. Print, diff, check, and write call one engine. |
| Language server | Whole-document formatting returns edits against the supplied editor buffer. Clean or incomplete input produces no edits; syntax diagnostics remain available. Editors such as Emacs and VS Code can use the standard formatting request. |
| Interactive editor | An explicit format-draft action applies one undoable edit, maps the cursor and selection, and never submits the draft. Incomplete input stays editable. |
| Agent panel | Preview may use the layout engine to display stages. Keep exact proposed source available. Insertion uses the source the user reviewed; applying source formatting is an explicit edit. A preview must never execute substitutions or redirects. |

The CLI and editor features can land independently. No change to lint findings or the agent reply schema is required.

## Acceptance and design review

1. Publish before/after fixtures for the two examples above, a function with a conditional and inline comments, a mixed byte/data pipeline, a nested dictionary, and a classic rc script. Include CRLF layout, non-UTF-8 text, two here-documents on one command, a quoted delimiter, and a shebang. Assert preservation of opaque bytes and comments as well as parse equivalence and idempotence.
2. Run the engine twice over copies of bundled completions, menu and theme scripts, plugin examples, and the sample profile. Exercise native Plan9Port and Rakitzis and use separately labeled valid classic fixtures. Compare actual argv, stdout, status, and file effects for a small set of *trusted test fixtures* before and after formatting. Formatting arbitrary user input itself never invokes the evaluator.
3. Check stdin/stdout and exit statuses, parse-error locations, unchanged files and permissions, failures in a batch, and path/link handling. Use a source containing a substitution and a redirect to a sentinel file to demonstrate that every formatter mode leaves the sentinel untouched.
4. Review a representative diff before adopting the style in this repository. Pay particular attention to how deeply nested callbacks and long pipelines read at the proposed width. A project-wide reformat would be a separate change.
5. For editor integration, verify Unicode positions, one-step undo, and preservation of an incomplete multiline command. For the panel, verify that narrow-screen wrapping never changes the executable text.

## Precedents and trade-offs

- **gofmt** demonstrates how a shared formatter reduces style negotiation. Its stdin/stdout, diff, and explicit write workflows cover both experimentation and adoption. Borrow that small everyday interface. [gofmt manual](https://pkg.go.dev/cmd/gofmt)
- **rustfmt** treats checking formatting in CI and style stability across toolchain evolution as first-class concerns. Tie rcrs formatting to the shipped version and call out intentional style changes in release notes. [rustfmt](https://github.com/rust-lang/rustfmt)
- **Ruff** integrates formatting and linting into one distribution and documents their distinct jobs, exit statuses, and a best-effort line width. Use a soft width and keep formatting available independently of lint policy. [Ruff formatter](https://docs.astral.sh/ruff/formatter/)
- **shfmt** is the Bash-family counterpart. Its dialect-aware parsing and separate read, diff, and write modes are the closest shell precedent. Borrow the workflow and its attention to shell syntax; implement the printer against rcrs's grammar. [shfmt project](https://github.com/mvdan/sh) · [shfmt manual](https://manpages.debian.org/unstable/shfmt/shfmt.1.en.html)
