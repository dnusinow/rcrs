# Bundled Source Formatter Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship one deterministic, byte-preserving formatter for rcrs scripts, with a CLI for review and CI, then expose the same engine to editors.

**Architecture:** Collect lossless ranges and layout boundaries from the successful parse. Generate whitespace edits over the original bytes, validate the resulting program, and expose the verified edits to the CLI, LSP, and interactive editor. Keep the stored-function serializer in `src/core/format.rs` on its existing path.

**Tech Stack:** Rust 2024, existing rcrs parser, unicode-width, Unix filesystem APIs, existing JSON-RPC/LSP server and editor action registry.

**Spec:** [Approved formatter design](../../specs/source-formatter.md). The two before/after pairs and the command and exit-status tables are acceptance fixtures.

## Global constraints

- Four spaces, a soft limit of 100 display columns, trailing pipe operators on continued lines. Source layout is independent of viewport and locale.
- Use the caller's dialect and structured-data mode. Work on bytes throughout the engine. Preserve comments, spelling, opaque data, and significant adjacency.
- Parse and verify without shell evaluation, startup, subprocess substitution, or redirect effects. Applying a draft edit never submits it.
- Empty input stays empty. Preserve consistent layout line endings; use LF for newly generated mixed layout. Formatting twice yields identical bytes.
- Check and diff return 1 for differences; errors return 2 and dominate differences. Write replaces each verified target independently.

## Review focus

- Parser ambiguity retries can leave obsolete spans in a lossless view. Test the final pass only in Task 1.
- A comment or here-document can survive byte-for-byte but attach to a different command. Test attachment and delimiter order in Tasks 1–2.
- A fixed-width line can change layout on a second pass, especially with Unicode or nested lambdas. Test widths and idempotence in Tasks 3–4.
- A failed write, duplicate operand, hard link, or replaced destination can lose another file's contents or permissions. Exercise filesystem behavior in Task 6.
- UTF-8 byte offsets, UTF-16 LSP positions, and editor selection direction differ. Test both endpoints in Tasks 7–8.

## Task 1. Capture a lossless view of the accepted parse

**Files:** `src/core/syntax.rs`, new `src/core/syntax/layout.rs`, parser unit tests there, existing `tests/data_parser.rs` and `tests/cli.rs`.

- [ ] Add a parser-level fixture combining quoted hashes, a real comment, a continuation, two queued here-documents, and a final command. Assert that the ordered source slices partition the original bytes exactly and identify each opaque body/terminator. Add separate fixtures for a top-level preferences declaration, adjacent ordinary groups, and chained path subscripts.
- [ ] Run `cargo test --locked --lib core::syntax::layout` and observe the missing formatting parse interface.
- [ ] Add `parse_for_format(source: &[u8], dialect: Dialect, structured_data: bool) -> Result<FormatParse, Error>` inside core. Return the accepted command tree, source ranges for original lexemes/trivia/opaque runs, and parser-identified groups and stage boundaries. Commands lack universal spans and simple-command ASTs separate redirects from words. Capture their original order while parsing; render from ranges, never by appending AST redirects after every word.
- [ ] Have the final disambiguation pass supply the annotations; discard annotations from retries. Reuse the existing passive-profile recognition/validation path for executable files containing that declaration. Keep its original statement slice, including the opening brace omitted by the synthetic argument token. Preserve existing strict check, recovery, migration, and function export behavior. Keep formatting bookkeeping off ordinary execution paths.
- [ ] Run the new unit tests and `cargo test --locked --test data_parser --test cli`. Commit the parser and its fixtures when green.

## Task 2. Establish a verified byte-edit API

**Files:** `src/core/mod.rs`, new `src/core/source_format.rs` and `src/core/source_format/verify.rs`, new `tests/source_formatter.rs`.

- [ ] Write tests for empty input, repeated spaces between ordinary arguments, quoted wildcards, invalid UTF-8 inside a word/comment, and diagnostics on incomplete source. In private verifier tests, inject candidates that move a trailing comment to the next command, change a redirect FD, or split `lam{`. Each must fail verification.
- [ ] Run `cargo test --locked --test source_formatter` and confirm the API is missing. Implement `format_source(source: &[u8], dialect: Dialect, structured_data: bool) -> Result<Formatted, Error>` in `core::source_format`. `Formatted` exposes output bytes and ordered, nonoverlapping edits with original byte ranges and replacement bytes. Identity has no edits.
- [ ] First implement normalization of an ordinary word separator. Reparse output with Task 1's options; compare trees exhaustively, omitting position fields and equivalent statement separators only. Include word flags, subscript variants, nested callable bodies, redirect order/FDs and here contents. Compare protected source slices and comment attachment to stable syntax boundaries separately. Fail closed before emitting a candidate.
- [ ] Test that applying the edits reproduces the output, and implement `Formatted::map_offset(original: usize) -> usize` for valid original boundaries. Map preserved tokens byte-for-byte; at replacement interiors clamp the relative distance to the replacement length. At an insertion anchor prefer the following token, keeping EOF mapped to EOF.
- [ ] Run `cargo test --locked --lib core::source_format` and `cargo test --locked --test source_formatter`. Commit the engine and verifier together.

## Task 3. Format commands, blocks, and comments

**Files:** `src/core/source_format.rs`, new `src/core/source_format/layout.rs`, `tests/source_formatter.rs`, new `tests/fixtures/formatter/`.

- [ ] Turn the spec's function pair into an exact-output fixture. Add pairs for a conditional with a trailing comment, a function written on one line, scoped assignments, switch/case, empty bodies, shebang, blank-line paragraphs and mixed layout endings. Add unchanged fixtures for quoted multiline text, substitutions, `>[2=1]`, and passive profile bytes. Run `cargo test --locked --test source_formatter` to see the layout failures.
- [ ] Emit layout edits only at classified boundaries. Use four-space block indentation and one separator between ordinary arguments. Keep source lexemes for operators and operands. Expand same-line statement separators where necessary to lay out functions, verifying the statement sequence afterward. Attach comments before choosing breaks. Count line endings in editable layout, excluding literals and opaque bodies. Remove trailing layout whitespace and add a safe final newline.
- [ ] Assert exact bytes, execution-tree verification, and an empty second-pass edit list for each fixture. Run the formatter and parser tests; commit block layout.

## Task 4. Lay out pipelines and collections, then exercise real scripts

**Files:** `src/core/source_format/layout.rs`, `tests/source_formatter.rs`, `tests/fixtures/formatter/`. Use existing scripts as read-only corpus inputs.

- [ ] Add the spec's long pipeline pair. Test a compact chain at 100 columns and one just over, wide and combining characters, short but manually vertical pipelines, a dictionary with a trailing comma, nested callbacks, ordinary rc sequences, and mixed `|` / `|>` with an intervening redirect. Run the formatter tests and confirm the new cases fail.
- [ ] Measure compact groups using the existing unicode-width crate (one column per undecodable byte for measurement; always copy its original byte). Break a long or previously vertical chain after its operator and indent continuation stages once. Expand vertical collections one entry per line. Preserve source precedence, optional commas, and internal spelling; never introduce a line break before a pending here-document body. Allow oversize indivisible groups.
- [ ] Run tests over copies or in-memory bytes from `src/completion/catalog/`, `examples/menus/`, `examples/themes/`, `examples/rcrc`, and plugin scripts. Run both native dialects on valid common fixtures, and explicitly labeled fixtures for each classic dialect. Report invalid corpus inputs by name/mode and determine if the file belongs in that mode. Each accepted script must format, reparse, and reach a fixed point. Use trusted before/after scripts in fresh directories to compare argv, stdout, status, and redirect results.
- [ ] Review representative diffs for a completion, a menu, and a theme; resolve unstable or unreadable layout on the branch before changing defaults. Run `cargo test --locked --test source_formatter --test module_graph`. Commit wrapping rules and corpus checks.

## Task 5. Expose print, check, and diff as inspection modes

**Files:** `src/main.rs`, new `src/formatter_cli.rs`, new `tests/formatter_cli.rs`; update `docs/man/rcrs.1`, `README.md`, `src/completion/catalog/rcrs.rc`. If using a diff crate, include its manifest and lockfile update here.

- [ ] Add integration tests for the spec's invocations: compare stdout bytes for a file/stdin, paths-only output for changed inputs in check mode, unified hunks for diff, and empty diff for clean input. Cover final-newline changes, invalid UTF-8 on stdout/diff, dash-prefixed operands after `--`, extensionless files, and mixed dirty/invalid batches. Assert statuses 0/1/2, stderr diagnostics, and that legacy `--check FILE` and a script named `fmt` retain their meaning.
- [ ] Run `cargo test --locked --test formatter_cli` and observe the unrecognized flag. Dispatch `--format` before shell construction, sharing resolved dialect/compatibility settings. Parse its own mutually exclusive mode flags; default print requires exactly one input. Check/diff accept multiple paths or a single stdin. Reject directories and mixed stdin/files. Continue batch processing and retain the highest exit status. Use original byte lines for diff hunk content; a byte-capable unified diff library is preferable to implementing a general diff algorithm.
- [ ] Document and complete the implemented flags. Add a sentinel command in both the startup file and the input script; all inspection modes must leave it untouched. Run `cargo test --locked --test formatter_cli --test cli --test completion_catalog --test documentation_examples`. Commit the CLI and documentation.

## Task 6. Write changed files safely

**Files:** `src/formatter_cli.rs`, `tests/formatter_cli.rs`, CLI documentation and completion from Task 5. Consult the same-directory temporary-file pattern in `src/config.rs`.

- [ ] Test executable bit preservation, clean-file mtime, a repeated operand, symbolic and hard links, invalid input followed by a valid file, and rejection of stdin. Force a failure before rename and assert the original bytes survive and a handled error removes the temporary file. Include a replaced destination in the pre-rename check. Run the formatter CLI suite and observe write-mode failures.
- [ ] Require regular single-link targets and inspect symlinks without following them for replacement. Format and verify each input before creating a same-directory exclusive temporary file. Write all bytes, copy permissions, close/flush successfully, recheck target identity and detect intervening changes before rename. Skip unchanged targets after link-policy validation. Document per-file atomicity; a portable rename alone cannot guarantee compare-and-swap against unrelated concurrent writers.
- [ ] Keep check/diff/read-through-link behavior. Add write mode to the no-execution sentinel test and the public CLI examples. Run `cargo test --locked --test formatter_cli --test documentation_examples`. Commit the writer.

## Task 7. Format the unsaved document through LSP

**Files:** `src/lsp.rs`, `src/lsp/text.rs` if needed, `tests/lsp.rs`, `docs/specs/language-server.md`.

- [ ] Send an initialize/open/format sequence against an unsaved buffer containing a non-BMP character and CRLF. Assert advertised formatting support and that applying returned UTF-16 edits yields the engine output. A clean or incomplete buffer returns an empty edit array and existing syntax diagnostics still work.
- [ ] Run `cargo test --locked --test lsp` to expose the missing capability. Register `documentFormattingProvider` and handle `textDocument/formatting` using the open document and its active syntax options. Use `Lines::range` over original text for edits; coalesce an edit spanning only part of a CRLF into representable LSP boundaries. Preserve canonical indentation regardless of client tab settings.
- [ ] Run LSP and formatter tests and commit whole-document formatting. No editor-specific extension is needed for clients that already request this standard method.

## Task 8. Offer an undoable format-draft action

**Files:** `src/actions.rs`, `src/editor/actions.rs`, `src/editor/hooks.rs`, `src/editor/state.rs`, `src/session.rs`, `tests/editor.rs`, `docs/specs/line-editing.md`.

- [ ] Test a backwards selection crossing a reindented region and a multibyte word. Verify the resulting draft, cursor, mark and one-step undo. For clean and incomplete buffers verify no undo entry and no submission. Exercise dispatch through a bound action as well as the state-level test.
- [ ] Run the editor tests to expose the missing action. Register `editor format-draft`. Expose formatting through the editing hook with the session's dialect and compatibility settings; use Task 2's result and offset map. Snapshot once on change, map both endpoints, keep editor mode and draft contents valid, and return to editing. Leave the binding programmable.
- [ ] Run `cargo test --locked --test editor --test keymaps --test help` plus library state tests. Commit the action. The future agent panel can request the same pure engine output for display while retaining original source bytes for insertion. Its viewport-wrapping and insert/execute tests belong with the panel when it exists.

## Release verification

- [ ] From this worktree, run `cargo fmt --all -- --check` and `cargo test --locked`. Exercise print, diff, check, and write against a temporary copy of a real script, then check the rewritten file again. Verify a clean working tree after the corpus trial.
- [ ] Review the spec examples against generated output. Record platform coverage and any intentional style decisions in the feature review. Leave repository-wide style adoption to a separate changeset.
