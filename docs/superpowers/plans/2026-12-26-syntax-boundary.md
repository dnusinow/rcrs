# M6 (P2): Self-Contained Syntax Boundary Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make `src/core/syntax.rs` (and `src/core/syntax/layout.rs`) a 100% pure Rust `std` syntax boundary with its own `SyntaxError`, `Dialect`, `display_text`, `Scalar`, and injected profile-scanner hook, deleting all hand-mirrored shims from `explainer/lab/src/lib.rs` and locking the boundary in `tests/module_graph.rs`.

**Architecture:** Move `Dialect` and `display_text` under `src/core/syntax.rs` with `core` re-exports; introduce `SyntaxError` with `From<SyntaxError> for core::Error`; replace `WordKind::Data(data::Value)` with `WordKind::Scalar(Scalar)` backed by a pure-`std` RFC 8259 JSON number validator and execute redirected-child structured commands directly in `src/core/eval.rs`; inject a `ProfileScanner<'_>` callback into `syntax` and move native `config preferences` profile entrypoints to a new `src/core/profile.rs`. Keep the single root Cargo crate (M6 P3 separate crate deferred).

**Tech Stack:** Rust (edition 2024), Cargo, existing `rcrs` test suite (`cargo test --locked`), Rakitzis trip script (`tests/run-rakitzis.sh`), and `explainer/lab` WASM crate (`cargo check --locked --manifest-path explainer/lab/Cargo.toml`).

**Spec:** [docs/superpowers/specs/2026-12-26-syntax-boundary-design.md](file:///Users/david/src/rcrs/docs/superpowers/specs/2026-12-26-syntax-boundary-design.md)

## Global Constraints

- Zero new Cargo dependencies (`Cargo.toml`, `Cargo.lock`, and `explainer/lab/Cargo.toml` dependencies unchanged).
- Zero library module dependency cycles (`tests/module_graph.rs` passes, with `data` remaining a pure Layer 0 leaf and `editor` remaining a Layer 6 top module).
- `src/core/syntax.rs` and `src/core/syntax/layout.rs` must have zero non-test `crate::` references, zero non-test `super::` references in `syntax.rs`, and zero non-test `super::super::` references in `layout.rs`.
- `cargo check --locked --manifest-path explainer/lab/Cargo.toml` must pass with zero warnings.
- No parser behavior, error-message, Rakitzis syntax-context, profile-migration, source-formatter, or browser-lab trace-label regressions (`WordKind::Scalar` continues to render as `"Data"` in `explainer/lab/src/trace.rs`).
- Existing public `rcrs::core` paths (`Dialect`, `Error`, `check`, `display_text`, `syntax::{check, check_with_data, lex, lex_with_data, Token, TokenKind, Op, Redirect, RedirectKind, UnpackMode, ...}`) keep compiling with `SyntaxError` providing `span`, `message`, `is_incomplete()`, `rakitzis_message(bool)`, `Display`, `std::error::Error`, and `From<SyntaxError> for core::Error`.
- Never touch unrelated untracked files in the working tree (such as `docs/specs/agent-interaction.md`); always stage explicit paths in `git add -- <paths>`.
- Run Cargo/tests with a clean environment (`/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}"`) so host `RCRS_DIALECT` does not leak into tests.

## Review Focus

1. **Rakitzis syntax error context preservation:** Converting `SyntaxError` to `core::Error` (and calling `rakitzis_message(true/false)` directly or through `core::Error`) must preserve exact `"syntax error"` (interactive) and `"line N: syntax error near TOKEN"` (non-interactive) output. (Pinned by Task 1 Step 1.)
2. **RFC 8259 JSON number parity with `data::typed_scalar`:** Edge cases (`-0`, `1e400`, `1e-400`, `01`, `-01`, `+1`, `.5`, `1.`, `1e`, `1e+`, `-`, leading/trailing whitespace, `NaN`, `inf`, `true1`) must classify identically between pure-`std` `syntax::parse_scalar` and `data::typed_scalar`. (Pinned by Task 2 Step 1.)
3. **Rakitzis redirected child with non-scalar structured argument:** Executing a redirected command (e.g. `:to json {{a: 1}} >out`) in Rakitzis native mode when `redirect_runs_in_child` triggers must run in the forked child and write the expected output with exit status 0 without re-packing `Argument::Value` into an AST. (Pinned by Task 2 Step 1.)
4. **Profile migration non-fallback on compound/nested valid AST:** `core::profile::migration_profile_declaration` must return the standalone/duplicate validation error directly when current grammar produces a valid AST with a non-standalone or duplicate `config preferences` block, without falling back to legacy or classic grammar. (Pinned by Task 3 Step 1.)
5. **Browser WASM lab compilation & trace output stability:** Deleting all 88 lines of shims from `explainer/lab/src/lib.rs` must still compile cleanly with `cargo check --locked --manifest-path explainer/lab/Cargo.toml` (zero warnings) and preserve `"Data"` in `explainer/lab/src/trace.rs`. (Pinned by Task 1 Step 4, Task 2 Step 5, and Task 3 Step 5.)

---

### Task 1: Own `Dialect`, `SyntaxError`, and `display_text` in `src/core/syntax.rs`

**Files:**
- Modify: `src/core/syntax.rs`
- Modify: `src/core/syntax/layout.rs`
- Modify: `src/core/mod.rs`
- Modify: `src/core/source_format/verify.rs`
- Modify: `src/analysis.rs`
- Modify: `src/main.rs`
- Modify: `explainer/lab/src/lib.rs`
- Test: `src/core/mod.rs` (inline `#[cfg(test)]`)

**Interfaces:**
- Consumes: existing `src/core/mod.rs` `Error` struct fields and `src/core/syntax.rs` parser/lexer routines.
- Produces:
  - In `src/core/syntax.rs`:
    - `pub enum Dialect { #[default] Plan9Port, Rakitzis }`
    - `pub struct SyntaxError { pub span: Range<usize>, pub message: String, ... }` with `pub fn new(span: Range<usize>, message: impl Into<String>) -> Self`, `pub fn is_incomplete(&self) -> bool`, `pub fn syntax_context(&self) -> Option<(usize, &str)>`, `pub fn rakitzis_message(&self, interactive: bool) -> String`, `impl fmt::Display`, `impl std::error::Error`
    - `pub fn display_text(bytes: &[u8]) -> String`
    - `lex`, `lex_with_data`, `check`, `check_with_data`, `profile_declaration`, `migration_profile_declaration`, `parse`, `parse_with_data`, `parse_for_analysis`, `parse_for_format` returning `SyntaxError`
  - In `src/core/mod.rs`:
    - `pub use syntax::{Dialect, SyntaxError, check, display_text};`
    - `impl From<SyntaxError> for Error` preserving `span`, `message`, `incomplete`, and `syntax_context`

- [ ] **Step 1: Write failing unit tests for `SyntaxError` and `From<SyntaxError> for core::Error`**

In `src/core/mod.rs`, add a `#[cfg(test)] mod tests` block with:
- `syntax_error_preserves_display_incomplete_and_rakitzis_context`:
  - Verify `SyntaxError::new(4..7, "bad token").to_string() == "byte 5: bad token"` and `SyntaxError::new(0..0, "plain").to_string() == "plain"`.
  - Verify `syntax::check(b"echo (", Dialect::Plan9Port).unwrap_err()` is a `SyntaxError` with `is_incomplete() == true`, and `Error::from(err.clone())` preserves `span`, `message`, and `is_incomplete() == true`.
  - Verify `syntax::check(b"echo )", Dialect::Rakitzis).unwrap_err()` has `syntax_context() == Some((1, ")"))`, `rakitzis_message(true) == "syntax error"`, `rakitzis_message(false) == "line 1: syntax error near )"`, and `Error::from(err)` returns identical `rakitzis_message(true)` and `rakitzis_message(false)`.

- [ ] **Step 2: Run the new test to verify it fails**

Run: `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --lib core::tests::syntax_error_preserves_display_incomplete_and_rakitzis_context`
Expected: FAIL to compile (`SyntaxError` not found).

- [ ] **Step 3: Move `Dialect` and `display_text` and introduce `SyntaxError` in `src/core/syntax.rs`, update `src/core/mod.rs` and callers**

- In `src/core/syntax.rs`:
  - Remove `use super::{Dialect, Error};`. Add `use std::fmt;`.
  - Define `pub enum Dialect`, `pub struct SyntaxError` (with `pub span: Range<usize>`, `pub message: String`, private `incomplete: bool`, `syntax_context: Option<(usize, String)>`, methods `new`, `incomplete`, `is_incomplete`, `syntax_context`, `rakitzis_message`, `Display`, `std::error::Error`), and `pub fn display_text(bytes: &[u8]) -> String` (moved verbatim from `src/core/mod.rs`).
  - Replace every `Error` type/constructor in `src/core/syntax.rs` with `SyntaxError` (replacing `Error::eval("eof-marker not a single literal word")` with `SyntaxError::new(0..0, "eof-marker not a single literal word")`) and replace `super::display_text(&marker)` with `display_text(&marker)`.
- In `src/core/syntax/layout.rs`:
  - Replace `Error` with `SyntaxError` in imports and `parse_for_format`'s return type.
- In `src/core/mod.rs`:
  - Re-export `pub use syntax::{Dialect, SyntaxError, check, display_text};` and remove the duplicate `Dialect` and `display_text` definitions.
  - Implement `From<SyntaxError> for Error`, copying `span`, `message`, `incomplete` (`error.is_incomplete()`), and `syntax_context` (`error.syntax_context().map(|(line, token)| (line, token.to_owned()))`).
- Update callers where `SyntaxError` is passed to functions expecting `Error`:
  - `src/analysis.rs`: update `Diagnostic::from_error(error: SyntaxError)` (removing unused `Error` import if unused).
  - `src/main.rs`: in `run_stdin`, pass `error.into()` to `shell_error(shell, error.into(), false)`.
  - `src/core/source_format/verify.rs`: `parse_for_format` returns `SyntaxError` which maps cleanly into `Error::new(...)` via existing `.map_err(...)`.
  - `src/core/source_format.rs` and `src/core/eval.rs`: `?` automatically converts `SyntaxError` into `core::Error` via `From<SyntaxError>`.
- In `explainer/lab/src/lib.rs`:
  - Delete `enum Dialect`, `struct Error`, `impl Error`, and `fn display_text` (keep `mod data` until Tasks 2 & 3). Add `use syntax::Dialect;` so `classroom.rs` and `analyze_source` use `syntax::Dialect` and `syntax::SyntaxError` directly.

- [ ] **Step 4: Verify Task 1 tests and `explainer/lab` compile cleanly**

Run:
- `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --lib core::tests::syntax_error_preserves_display_incomplete_and_rakitzis_context`
- `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo check --locked --manifest-path explainer/lab/Cargo.toml`
- `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --test data_parser`
Expected: All PASS with zero warnings.

- [ ] **Step 5: Commit Task 1**

```bash
git add -- src/core/syntax.rs src/core/syntax/layout.rs src/core/mod.rs src/core/source_format/verify.rs src/analysis.rs src/main.rs explainer/lab/src/lib.rs
git commit -m "Own Dialect, SyntaxError, and display_text in core::syntax" -- src/core/syntax.rs src/core/syntax/layout.rs src/core/mod.rs src/core/source_format/verify.rs src/analysis.rs src/main.rs explainer/lab/src/lib.rs
```

---

### Task 2: Replace `WordKind::Data` with Syntax-Owned `Scalar` and Clean Up `eval.rs` Redirected Child

**Files:**
- Modify: `src/core/syntax.rs`
- Modify: `src/core/mod.rs`
- Modify: `src/core/eval.rs`
- Modify: `src/core/format.rs`
- Modify: `src/core/source_format/verify.rs`
- Modify: `src/analysis/flow.rs`
- Modify: `src/analysis/lint.rs`
- Modify: `explainer/lab/src/lib.rs`
- Modify: `explainer/lab/src/trace.rs`
- Test: `src/core/mod.rs` (inline `#[cfg(test)]`), `tests/data_parser.rs`

**Interfaces:**
- Consumes: `SyntaxError`, `Dialect` from Task 1.
- Produces:
  - In `src/core/syntax.rs`:
    - `pub enum Scalar { Null, Bool(bool), Number(String) }` with `pub fn as_rcrs_literal(&self) -> &str`
    - `pub fn parse_scalar(token: &str) -> Option<Scalar>`
    - `WordKind::Scalar(Scalar)` replacing `WordKind::Data(Value)` (no `use crate::data::Value;` or `crate::data::typed_scalar` in `src/core/syntax.rs`)

- [ ] **Step 1: Write failing parity and redirected-child structured-argument tests**

1. In `src/core/mod.rs` `#[cfg(test)] mod tests`, add `parse_scalar_matches_data_typed_scalar`:
   - For every token in `["null", "true", "false", "0", "-0", "42", "-123", "0.5", "-0.25", "1e10", "1E+10", "1.5e-3", "1e400", "1e-400", "01", "-01", "+1", ".5", "1.", "1e", "1e+", "-", " 1", "1 ", "NaN", "inf", "true1", ""]`:
   - Assert `syntax::parse_scalar(token)` converted (`Null => Value::Null`, `Bool(b) => Value::Bool(b)`, `Number(n) => Value::Number(n)`) equals `crate::data::typed_scalar(token)`.
2. In `tests/data_parser.rs` (running `CARGO_BIN_EXE_rcrs` as a subprocess so no `fork_single_threaded` call happens inside a multi-threaded Cargo test process), add `rakitzis_redirected_structured_command_executes_non_scalar_arguments`:
   - Create a unique temp file path under `std::env::temp_dir()` (cleaned up at the end of the test) and spawn `CARGO_BIN_EXE_rcrs` with `--clean`, `RCRS_DIALECT=rakitzis`, and `-c`: `":to json {{a: 1, b: {{2, 3}}}} > $1; cat $1"` passing the temp path as `$1`.
   - Assert exit status 0, empty stderr, and stdout equals `{"a":1,"b":[2,3]}\n`.

- [ ] **Step 2: Run the new tests to verify Step 1 test 1 fails**

Run: `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --lib core::tests::parse_scalar_matches_data_typed_scalar`
Expected: FAIL to compile (`parse_scalar` not found).

- [ ] **Step 3: Add `Scalar` / `parse_scalar` to `src/core/syntax.rs` and migrate all `WordKind::Data` consumers**

- In `src/core/syntax.rs`:
  - Remove `use crate::data::Value;`.
  - Define `pub enum Scalar { Null, Bool(bool), Number(String) }` with `pub fn as_rcrs_literal(&self) -> &str` (`Null => "null"`, `Bool(true) => "true"`, `Bool(false) => "false"`, `Number(n) => n.as_str()`).
  - Implement `pub fn parse_scalar(token: &str) -> Option<Scalar>` using a pure-`std` `is_json_number(token: &str) -> bool` implementing RFC 8259 Section 6 (`number = [ minus ] int [ frac ] [ exp ]`, consuming the full byte slice with no whitespace).
  - Replace `WordKind::Data(Value)` with `WordKind::Scalar(Scalar)` and update `fn typed_scalar(mut word: Word) -> Word` to call `parse_scalar(text)` and set `WordKind::Scalar(scalar)`.
- In `src/core/eval.rs`:
  - In `eval_word`: map `WordKind::Scalar(scalar)` to `Value::{Null, Bool(*b), Number(n.clone())}` via a small helper `scalar_to_value`.
  - Refactor `fork_eval_output` / `run_job_output` / `eval_redirected_child` onto a shared closure-based private helper (`fork_run_output` / `run_job_output_with` / `eval_redirected_child_with`) accepting `run: impl FnOnce(&mut Self, Option<&ByteOutputBoundary>) -> Result<(), Error>`:
    - `fork_eval_output` delegates to `fork_run_output` running the existing `Command` evaluation match.
    - In `eval_simple` (structured branch): when `!redirects.is_empty() && self.redirect_runs_in_child(bind_result)`, call `eval_redirected_child_with(output.is_some(), |shell, output| { let result = shell.execute_data(&args, output.is_none()); shell.finish_runtime_failure(result)?; if let Some(output) = output { let result = shell.apply_byte_result(output); shell.finish_runtime_failure(result)?; } shell.errexit(); Ok(()) })` (applying `finish_runtime_failure` + `finish_expansion` in the child wrapper identically to `Command::Simple`).
    - In `eval_simple` (classic branch): symmetrically call `eval_redirected_child_with(false, |shell, _| { let result = shell.execute(&args, true); shell.errexit(); result })`.
- In `src/core/format.rs`:
  - Replace `WordKind::Data(value) => self.append(crate::data::encode(...)...)` with `WordKind::Scalar(scalar) => self.append(scalar.as_rcrs_literal().as_bytes())`.
- In `src/core/source_format/verify.rs`:
  - Update `WordKind::Data(x) => matches!(b, Data(y) if x == y)` to `WordKind::Scalar(x) => matches!(b, Scalar(y) if x == y)`.
- In `src/analysis/flow.rs`:
  - Update `WordKind::Data(_)` to `WordKind::Scalar(_)`.
- In `src/analysis/lint.rs`:
  - Import `Scalar` from `crate::core::syntax` and remove `crate::data::Value` import if unused; update `word_kind`:
    - `WordKind::Scalar(Scalar::Bool(_)) => Some(Kind::Boolean)`
    - `WordKind::Scalar(Scalar::Null | Scalar::Number(_)) => Some(Kind::Value)`
- In `explainer/lab/src/trace.rs`:
  - Update `WordKind::Data(..) => "Data"` to `WordKind::Scalar(..) => "Data"`.
- In `explainer/lab/src/lib.rs`:
  - Delete `pub struct Value;` and `pub fn typed_scalar` from `mod data` (leaving only the two profile stubs for Task 3).

- [ ] **Step 4: Run parity test, redirected-child integration test, and `explainer/lab` check**

Run:
- `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --lib core::tests::parse_scalar_matches_data_typed_scalar`
- `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --test data_parser`
- `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo check --locked --manifest-path explainer/lab/Cargo.toml`
Expected: All PASS with zero warnings.

- [ ] **Step 5: Commit Task 2**

```bash
git add -- src/core/syntax.rs src/core/mod.rs src/core/eval.rs src/core/format.rs src/core/source_format/verify.rs src/analysis/flow.rs src/analysis/lint.rs explainer/lab/src/lib.rs explainer/lab/src/trace.rs tests/data_parser.rs
git commit -m "Replace WordKind::Data with pure-std Scalar and direct child execution" -- src/core/syntax.rs src/core/mod.rs src/core/eval.rs src/core/format.rs src/core/source_format/verify.rs src/analysis/flow.rs src/analysis/lint.rs explainer/lab/src/lib.rs explainer/lab/src/trace.rs tests/data_parser.rs
```

---

### Task 3: Decouple Profile Scanning into `src/core/profile.rs`, Remove Remaining `explainer/lab` Shims, and Lock Boundary in `tests/module_graph.rs`

**Files:**
- Create: `src/core/profile.rs`
- Modify: `src/core/mod.rs`
- Modify: `src/core/syntax.rs`
- Modify: `src/core/syntax/layout.rs`
- Modify: `src/core/source_format.rs`
- Modify: `src/core/source_format/verify.rs`
- Modify: `src/config.rs`
- Modify: `explainer/lab/src/lib.rs`
- Modify: `tests/module_graph.rs`

**Interfaces:**
- Consumes: `Dialect`, `SyntaxError`, `Scalar`, `ProfileDeclaration` from Tasks 1–2.
- Produces:
  - In `src/core/syntax.rs`:
    - `pub type ProfileScanner<'a> = &'a dyn Fn(&[u8]) -> Result<usize, String>;`
    - `pub enum ProfileProbe { Parsed { first_dictionary: Option<Range<usize>>, result: Result<Option<ProfileDeclaration>, SyntaxError> }, SyntaxError(SyntaxError) }`
    - `pub fn profile_declaration_with(source: &[u8], dialect: Dialect, structured_data: bool, scan_dictionary: ProfileScanner<'_>) -> Result<Option<ProfileDeclaration>, SyntaxError>`
    - `pub fn probe_profile_declaration(source: &[u8], dialect: Dialect, structured_data: bool, legacy_collections: bool, scan_dictionary: ProfileScanner<'_>) -> ProfileProbe`
  - In `src/core/syntax/layout.rs`:
    - `pub(crate) fn parse_for_format(source: &[u8], dialect: Dialect, structured_data: bool, profile_scanner: Option<ProfileScanner<'_>>) -> Result<FormatParse, SyntaxError>`
  - In `src/core/profile.rs`:
    - `pub(crate) fn scan_dictionary(bytes: &[u8]) -> Result<usize, String>`
    - `pub fn profile_declaration(source: &[u8], dialect: Dialect, structured_data: bool) -> Result<Option<ProfileDeclaration>, SyntaxError>`
    - `pub fn migration_profile_declaration(source: &[u8], dialect: Dialect) -> Result<Option<ProfileDeclaration>, SyntaxError>`

- [ ] **Step 1: Write failing structural boundary tests in `tests/module_graph.rs` and profile non-fallback unit test**

1. In `tests/module_graph.rs`, add two tests using the file's existing `tokenize_rust` + `strip_cfg_test_items`:
   - `syntax_boundary_scanner_detects_forbidden_crate_and_outer_super_paths`: synthetic unit test verifying a helper `syntax_boundary_violations(source: &str, allow_single_super: bool) -> Vec<(usize, String)>`:
     - Flags `crate::data::Value`, `use crate::core::Dialect;`, `super::Error` (when `allow_single_super == false`), `super::super::format::function_body` (even when `allow_single_super == true`), and `use super::{Error, super::Other};` (even when `allow_single_super == true`).
     - Allows `pub(crate) struct Word;`, `pub(super) fn parse()`, `use super::{Command, Dialect};` (when `allow_single_super == true`), comments, string literals, and `#[cfg(test)] mod tests { use crate::data::Value; use super::super::format; }`.
   - `syntax_module_has_no_internal_crate_dependencies`: reads `src/core/syntax.rs` (`allow_single_super = false`) and `src/core/syntax/layout.rs` (`allow_single_super = true`) and asserts `violations.is_empty()` for both.
2. In `src/core/profile.rs` `#[cfg(test)]` (or `src/core/mod.rs` tests once `src/core/profile.rs` is wired), add `migration_profile_declaration_does_not_fall_back_after_valid_nested_ast`:
   - Input: `b"if (true) { config preferences {{version: 2}} }\n"`.
   - Assert `profile::migration_profile_declaration(source, Dialect::Plan9Port)` returns `Err(error)` whose message contains `"config preferences must be a standalone top-level profile declaration"`.

- [ ] **Step 2: Run `module_graph` test to verify it fails on current `src/core/syntax.rs`**

Run: `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --test module_graph`
Expected: FAIL (`syntax_module_has_no_internal_crate_dependencies` reports the `crate::data::native_dictionary_prefix*` calls in `src/core/syntax.rs`).

- [ ] **Step 3: Inject `ProfileScanner<'_>` in `src/core/syntax.rs` and `layout.rs`, create `src/core/profile.rs`, and update callers + `explainer/lab`**

- In `src/core/syntax.rs`:
  - Define `pub type ProfileScanner<'a> = &'a dyn Fn(&[u8]) -> Result<usize, String>;` and `pub enum ProfileProbe`.
  - Replace `profile_declaration` and `migration_profile_declaration` with `profile_declaration_with` and `probe_profile_declaration`.
  - Update `lex_into` and `parse_source` to accept `profile_scanner: Option<ProfileScanner<'_>>` and call `(scan)(&source[start..])` instead of `crate::data::native_dictionary_prefix(&source[start..])`.
- In `src/core/syntax/layout.rs`:
  - Update `parse_for_format` to accept `profile_scanner: Option<ProfileScanner<'_>>` and forward it to `parse_source`.
  - In `layout.rs`'s `#[cfg(test)]`, replace `use crate::core::Dialect;` with `use super::Dialect;`, pass `None` for non-profile tests, and pass a tiny local `{{ ... }}` prefix scanner closure in `keeps_the_complete_passive_profile_statement`.
- Create `src/core/profile.rs` and declare `pub mod profile;` in `src/core/mod.rs`:
  - Implement `pub(crate) fn scan_dictionary(bytes: &[u8]) -> Result<usize, String>` wrapping `crate::data::native_dictionary_prefix(bytes).map(|(_, length)| length)`.
  - Implement `pub fn profile_declaration(source: &[u8], dialect: Dialect, structured_data: bool) -> Result<Option<ProfileDeclaration>, SyntaxError>`.
  - Implement `pub fn migration_profile_declaration(source: &[u8], dialect: Dialect) -> Result<Option<ProfileDeclaration>, SyntaxError>` using `syntax::probe_profile_declaration` and `crate::data::native_dictionary_prefix_versioned` with the exact 4-stage preference order (`current` when parsed & `!legacy_preferences` -> `legacy` -> `current` -> `classic` -> `current` error).
  - Include the `migration_profile_declaration_does_not_fall_back_after_valid_nested_ast` unit test.
- In `src/core/source_format.rs` and `src/core/source_format/verify.rs`:
  - Pass `Some(&super::profile::scan_dictionary)` (or `Some(&super::super::profile::scan_dictionary)` in `verify.rs`) to `parse_for_format`.
- In `src/config.rs`:
  - Import `rcrs::core::profile` and switch `syntax::migration_profile_declaration` / `syntax::profile_declaration` calls to `profile::migration_profile_declaration` / `profile::profile_declaration`.
- In `explainer/lab/src/lib.rs`:
  - Delete the entire remaining `mod data` shim block (including its comment). Only `#[path = "../../../src/core/syntax.rs"] #[allow(dead_code)] mod syntax;` and `use syntax::Dialect;` remain.

- [ ] **Step 4: Run full verification suite**

Run:
- `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --test module_graph`
- `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo check --locked --manifest-path explainer/lab/Cargo.toml`
- `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" rustfmt --edition 2024 --check src/core/syntax.rs src/core/syntax/layout.rs src/core/mod.rs src/core/profile.rs src/core/eval.rs src/core/format.rs src/core/source_format.rs src/core/source_format/verify.rs src/analysis.rs src/analysis/flow.rs src/analysis/lint.rs src/config.rs src/main.rs explainer/lab/src/lib.rs explainer/lab/src/trace.rs tests/module_graph.rs tests/data_parser.rs`
- `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked -- --test-threads=1`
- `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" tests/run-rakitzis.sh target/debug/rcrs`
Expected: Zero compiler warnings, `module_graph` passes (including the new syntax isolation guard), `explainer/lab` checks cleanly, `rustfmt --check` clean, full test suite 100% pass, and `trip complete`.

- [ ] **Step 5: Commit Task 3**

```bash
git add -- src/core/profile.rs src/core/mod.rs src/core/syntax.rs src/core/syntax/layout.rs src/core/source_format.rs src/core/source_format/verify.rs src/config.rs explainer/lab/src/lib.rs tests/module_graph.rs
git commit -m "Decouple profile scanning into core::profile and lock syntax boundary" -- src/core/profile.rs src/core/mod.rs src/core/syntax.rs src/core/syntax/layout.rs src/core/source_format.rs src/core/source_format/verify.rs src/config.rs explainer/lab/src/lib.rs tests/module_graph.rs
```
