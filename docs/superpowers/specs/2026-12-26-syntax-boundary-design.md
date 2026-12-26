# M6 (P2): Self-Contained Syntax Boundary Design

## Intent & Why

[01-modularity.md](file:///Users/david/src/rcrs/docs/architecture-review/01-modularity.md) (Finding M6) notes that the shell parser in [src/core/syntax.rs](file:///Users/david/src/rcrs/src/core/syntax.rs) is shared by the evaluator, source formatter, static analyzer/LSP, and browser WASM lab ([explainer/lab/src/lib.rs](file:///Users/david/src/rcrs/explainer/lab/src/lib.rs)), yet reaches outside itself into runtime `core::Error`, `core::Dialect`, `core::display_text`, and `crate::data` (`Value`, `typed_scalar`, `native_dictionary_prefix*`). Because of that coupling, `explainer/lab` includes `src/core/syntax.rs` via `#[path = ...]` and hand-mirrors 88 lines of stub types and functions to make it compile.

The goal of this slice is to make `src/core/syntax.rs` (and its private submodule `src/core/syntax/layout.rs`) a **100% pure Rust `std` syntax boundary** inside the existing single Cargo crate. This removes the fragile hand-mirrored shims in `explainer/lab` immediately and makes future parser-embedding experiments—or an eventual P3 standalone syntax crate—a straightforward extraction rather than another architectural refactor.

## Goals

1. **Syntax-owned error & core syntax types:** Introduce `syntax::SyntaxError` (containing only syntax-relevant fields: `span`, `message`, `incomplete`, `syntax_context`), move `Dialect` and `display_text` under `syntax`, and re-export `Dialect` and `display_text` from `core` so existing callers keep working seamlessly. Convert `SyntaxError` into `core::Error` at the evaluator/core boundary via `From<SyntaxError>`.
2. **Pure-`std` syntax scalar representation:** Replace `WordKind::Data(crate::data::Value)` with `WordKind::Scalar(Scalar)` where `Scalar` is a syntax-owned enum (`Null | Bool(bool) | Number(String)`), parsed by a pure-`std` RFC 8259 JSON number recognizer inside `syntax`. Remove the synthetic-AST fork round-trip in `src/core/eval.rs` that was the sole reason `WordKind::Data` held arbitrary runtime `data::Value`s.
3. **Decoupled profile-declaration boundary:** Remove all direct `crate::data::native_dictionary_prefix*` calls from `src/core/syntax.rs`. Inject a lightweight profile-dictionary scanner callback into `syntax` and place the native `config preferences` profile entrypoints (`profile_declaration`, `migration_profile_declaration`) in a dedicated `core::profile` module.
4. **Delete mirrored shims in `explainer/lab`:** Remove the entire `mod data`, `enum Dialect`, `struct Error`, and `fn display_text` shim block from `explainer/lab/src/lib.rs` so the browser lab compiles directly against `syntax`'s real types.
5. **Lock in the boundary mechanically:** Extend `tests/module_graph.rs` with a structural assertion verifying that `src/core/syntax.rs` and `src/core/syntax/layout.rs` contain zero non-test `super::` or `crate::` references (no internal crate dependencies outside `#[cfg(test)]`).

## Non-Goals & Anti-Goals

- **No separate Cargo crate (M6 P3 is explicitly deferred):** Keep the single root Cargo package and zero new Cargo dependencies (`Cargo.toml` and `Cargo.lock` untouched).
- **No parser behavior or language changes:** Tokenization, AST structure (other than `WordKind::Data` → `WordKind::Scalar`), error messages, byte spans, Rakitzis syntax-error formatting, profile migration fallbacks, and source-formatter output must remain behaviorally identical.
- **No `data -> core` dependency:** `tests/module_graph.rs` enforces that `data` is a Layer 0 leaf with zero outgoing internal edges. `data::typed_scalar` stays in `src/data/mod.rs` rather than importing `core::syntax`; a unit test enforces scalar-recognition parity between `syntax::parse_scalar` and `data::typed_scalar`.
- **No generic AST (`Word<V>` / `Command<V>`):** Parameterizing every AST node over a value type would add complexity across every consumer solely to accommodate one synthetic fork path in `eval.rs`.

## Constraints

- Zero new Cargo dependencies (`Cargo.toml`, `Cargo.lock`, and `explainer/lab/Cargo.toml` dependencies unchanged; `explainer/lab/Cargo.toml` keeps `serde_json` for building its JSON report output).
- Zero library module dependency cycles (`tests/module_graph.rs` must pass, including `data` remaining Layer 0 leaf and `editor` remaining Layer 6 top).
- `cargo check --locked --manifest-path explainer/lab/Cargo.toml` must pass cleanly without warnings.
- Existing public `rcrs::core` paths used by integration tests and binary modules (`rcrs::core::Dialect`, `rcrs::core::Error`, `rcrs::core::check`, `rcrs::core::display_text`, `rcrs::core::syntax::{check, check_with_data, lex, lex_with_data, Token, TokenKind, Op, Redirect, RedirectKind, UnpackMode, ...}`) continue to compile and preserve behavior. Note: `syntax::check`, `syntax::check_with_data`, `syntax::lex`, `syntax::lex_with_data`, and `core::check` now return `Result<_, SyntaxError>` instead of `Result<_, core::Error>`—`SyntaxError` provides the exact same public fields (`pub span: Range<usize>`, `pub message: String`) and methods (`is_incomplete()`, `rakitzis_message(bool)`, `Display`, `std::error::Error`) plus `From<SyntaxError> for core::Error`.
- Never touch unrelated untracked files in the working tree.

## Approaches Considered

### Approach 1: Minimal seam (`SyntaxError` + profile hook, keep `WordKind::Data(data::Value)`)
- Extract `SyntaxError`, `Dialect`, `display_text`, and inject the profile dictionary scanner, but leave `WordKind::Data(crate::data::Value)` and `crate::data::typed_scalar` in `src/core/syntax.rs`.
- **Tradeoff:** Fewer edits in `eval.rs`, `format.rs`, and `analysis/lint.rs`, but `syntax.rs` still depends on `crate::data::Value` and `serde_json`, leaving a fake `mod data` shim in `explainer/lab/src/lib.rs` and postponing the hardest part of future embedding.

### Approach 2 (Selected): Full pure-`std` `syntax` boundary
- Everything in Approach 1, plus `WordKind::Scalar(Scalar)` with pure-`std` RFC 8259 scalar parsing, cleanup of the synthetic-AST fork path in `eval.rs`, deletion of all 88 lines of mirrored shims in `explainer/lab/src/lib.rs`, and a mechanical test lock in `tests/module_graph.rs`.
- **Why chosen:** Touches only four small consumer sites (`eval.rs`, `format.rs`, `analysis/lint.rs`, `explainer/lab/src/trace.rs`), eliminates all hand-mirrored shims in `explainer/lab`, and leaves `src/core/syntax.rs` 100% pure Rust `std` so future embedding or P3 crate extraction requires no further parser refactoring.

### Rejected: Generic AST (`Word<V>`, `Command<V>`)
- Parameterizing the entire AST over a value type would leak type parameters through `eval`, `format`, `source_format`, `analysis`, and `explainer/lab` for no reason once `eval.rs` stops round-tripping evaluated `Argument`s back through the AST.

---

## Detailed Design

### 1. Syntax-Owned Types in `src/core/syntax.rs`

Move or define the following pure-`std` types directly in `src/core/syntax.rs` (zero `super::` or `crate::` imports outside `#[cfg(test)]`):

- **`pub enum Dialect`**:
  ```rust
  #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
  pub enum Dialect {
      #[default]
      Plan9Port,
      Rakitzis,
  }
  ```
  Re-exported from `src/core/mod.rs` as `pub use syntax::Dialect;`.

- **`pub struct SyntaxError`**:
  ```rust
  #[derive(Clone, Debug, PartialEq, Eq)]
  pub struct SyntaxError {
      pub span: Range<usize>,
      pub message: String,
      incomplete: bool,
      syntax_context: Option<(usize, String)>,
  }
  ```
  Methods and trait impls:
  - `pub fn new(span: Range<usize>, message: impl Into<String>) -> Self`
  - `pub fn is_incomplete(&self) -> bool`
  - `pub fn rakitzis_message(&self, interactive: bool) -> String` (exact current logic: `(Some(_), true) => "syntax error"`, `(Some((line, token)), false) => format!("line {line}: syntax error near {token}")`, `(None, _) => self.message.clone()`)
  - Private/submodule helpers: `incomplete(offset: usize, message: impl Into<String>) -> Self` and `with_syntax_context(line: usize, token: String)` (or setting `self.syntax_context` directly inside `syntax.rs`).
  - `impl fmt::Display for SyntaxError`: matches `core::Error::fmt` identically (`span.is_empty()` -> `self.message`, otherwise `byte {}: {}` with `span.start + 1`).
  - `impl std::error::Error for SyntaxError {}`.
  - Replace the single `Error::eval("eof-marker not a single literal word")` call in `here_marker` (`src/core/syntax.rs:640`) with `SyntaxError::new(0..0, "eof-marker not a single literal word")` (identical span `0..0`, `incomplete: false`, `syntax_context: None`).
  - Re-exported from `src/core/mod.rs` as `pub use syntax::SyntaxError;`.

- **`core::Error` conversion (`src/core/mod.rs`)**:
  - Implement `From<SyntaxError> for Error`, preserving `span`, `message`, `incomplete`, and `syntax_context` (with `substitution_failure: None`, `runtime_failure: None`).
  - To avoid exposing `SyntaxError`'s private `syntax_context` field publicly, provide `pub(super) fn into_parts(self) -> (Range<usize>, String, bool, Option<(usize, String)>)` (or `pub fn syntax_context(&self) -> Option<(usize, &str)>`) on `SyntaxError`. Choosing `pub fn syntax_context(&self) -> Option<(usize, &str)>` keeps `SyntaxError` friendly to external embedders too (and works when `syntax.rs` is included in `explainer/lab` where `super` is the crate root!).
  - Note on `src/core/syntax.rs` visibility when included via `#[path]` in `explainer/lab`: avoid `pub(super)` items that refer to types outside `syntax` (using `pub` or `pub(crate)` is valid in both crates; `pub` is preferred for public boundary APIs like `SyntaxError`, `Dialect`, `Scalar`, `display_text`, `ProfileDeclaration`, `ProfileScanner`, `ProfileProbe`).
  - Call sites in `src/main.rs` (`run_stdin`: `shell_error(shell, error.into(), false)`), `src/analysis.rs` (`Diagnostic::from_error(error: SyntaxError)`), `src/core/eval.rs` (`?` converts `SyntaxError` to `core::Error` automatically; one match arm at `eval.rs:197` either uses `error` directly or converts), and `src/core/source_format.rs` (`?` converts `SyntaxError` to `core::Error` automatically).

- **`pub fn display_text(bytes: &[u8]) -> String`**:
  - Move the exact implementation from `src/core/mod.rs` into `src/core/syntax.rs` and re-export it in `src/core/mod.rs` via `pub use syntax::display_text;`.
  - Inside `syntax.rs:1151`, call `display_text(&marker)` directly instead of `super::display_text(&marker)`.
  - All existing callers (`rcrs::core::display_text`, `rcrs::themes::display_text`, `src/analysis/flow.rs`, etc.) continue working untouched.

- **`pub enum Scalar` & `pub fn parse_scalar(token: &str) -> Option<Scalar>`**:
  ```rust
  #[derive(Clone, Debug, PartialEq, Eq)]
  pub enum Scalar {
      Null,
      Bool(bool),
      Number(String),
  }
  ```
  - `parse_scalar(token: &str) -> Option<Scalar>`:
    - `"null"` => `Some(Scalar::Null)`
    - `"true"` => `Some(Scalar::Bool(true))`
    - `"false"` => `Some(Scalar::Bool(false))`
    - Otherwise, if `is_json_number(token)` => `Some(Scalar::Number(token.to_owned()))`
    - Otherwise `None`.
  - `is_json_number(token: &str) -> bool`: pure-`std` byte scanner implementing RFC 8259 Section 6 (`number = [ minus ] int [ frac ] [ exp ]`):
    1. Optional leading `b'-'`.
    2. `int`: either a single `b'0'`, OR `b'1'..=b'9'` followed by zero or more `b'0'..=b'9'`.
    3. Optional `frac`: `b'.'` followed by one or more `b'0'..=b'9'`.
    4. Optional `exp`: `b'e' | b'E'`, optional `b'+' | b'-'`, followed by one or more `b'0'..=b'9'`.
    5. Must consume the entire slice (`i == bytes.len()`).
  - Because `Cargo.toml` enables `serde_json`'s `arbitrary_precision` feature, `serde_json::from_str::<serde_json::Number>` implements this exact RFC 8259 grammar with no `f64` range limit.
  - Replace `WordKind::Data(Value)` with `WordKind::Scalar(Scalar)`.
  - `Scalar::as_rcrs_literal(&self) -> &str` (optional helper): returns `"null"`, `"true"`, `"false"`, or the number string `n.as_str()`.

### 2. Consumer Updates for `WordKind::Scalar(Scalar)`

1. **`src/core/eval.rs` (AST evaluation)**:
   - In `eval_word`:
     ```rust
     WordKind::Scalar(scalar) => vec![Field::typed(scalar_to_value(scalar))],
     ```
     where `scalar_to_value` maps `Scalar::Null => Value::Null`, `Scalar::Bool(b) => Value::Bool(*b)`, `Scalar::Number(n) => Value::Number(n.clone())`.
   - In `eval_simple` (Rakitzis redirected-child fork path):
     - Currently, both the structured branch (`eval.rs:1495-1505`) and the classic branch (`eval.rs:1525-1532`) re-pack already-evaluated arguments into a fake `Command::Simple(words, Vec::new())` (using `WordKind::Data(value)` for typed arguments) and call `self.eval_redirected_child(...)`.
     - Factor the fork/job dispatch helper into a private `eval_redirected_child_with` / `run_job_output_with` / `fork_run_output` that accepts a child closure `run: impl FnOnce(&mut Self, Option<&ByteOutputBoundary>) -> Result<(), Error>`:
       - Existing `eval_redirected_child(command, apply_output)` and `fork_eval_output(body, setup)` delegate to it with the exact existing `Command` evaluation logic.
       - Structured `eval_simple` redirected-child path passes a closure that runs `execute_data(&args, output.is_none())`, `finish_runtime_failure`, optional `apply_byte_result` + `finish_runtime_failure`, `errexit`, and `finish_expansion` directly in the child—preserving exact exit status, error formatting, and `ByteOutputBoundary::Redirect` behavior with zero synthetic AST construction.
       - Classic `eval_simple` redirected-child path can similarly run `execute(&args, true)` directly (keeping both branches symmetric and removing both synthetic `Command::Simple` constructions).
2. **`src/core/format.rs`**:
   - Replace `WordKind::Data(value) => self.append(crate::data::encode("rcrs", value)...)` with formatting `Scalar` directly (`"null"`, `"true"`, `"false"`, or `number.as_str()`). Produces identical bytes for all parsed ASTs without calling `crate::data`.
3. **`src/analysis/lint.rs`**:
   - Update `word_kind`:
     ```rust
     WordKind::Scalar(Scalar::Bool(_)) => Some(Kind::Boolean),
     WordKind::Scalar(Scalar::Null | Scalar::Number(_)) => Some(Kind::Value),
     ```
   - Drop unused `crate::data::Value` import from `src/analysis/lint.rs` if no longer referenced.
4. **`src/core/source_format/verify.rs`**:
   - Update `WordKind::Data(x) => matches!(b, Data(y) if x == y)` to `WordKind::Scalar(x) => matches!(b, Scalar(y) if x == y)`.
5. **`src/analysis/flow.rs`**:
   - Update `WordKind::Data(_)` to `WordKind::Scalar(_)`.
6. **`explainer/lab/src/trace.rs`**:
   - Update `WordKind::Data(..) => "Data"` to `WordKind::Scalar(..) => "Data"` (preserving the exact browser-lab trace output label `"Data"` so the explainer UI output does not change).

### 3. Profile-Declaration Decoupling (`syntax` Callback + `src/core/profile.rs`)

Remove both `crate::data::native_dictionary_prefix` and `crate::data::native_dictionary_prefix_versioned` from `src/core/syntax.rs`:

1. **In `src/core/syntax.rs`**:
   - Define the scanner callback alias:
     ```rust
     pub type ProfileScanner<'a> = &'a dyn Fn(&[u8]) -> Result<usize, String>;
     ```
     (Returns the byte length of the `{{ ... }}` dictionary prefix starting at byte 0, or an error string.)
   - Keep `pub type ProfileDeclaration = (Range<usize>, Range<usize>);`.
   - Define the probe result so the host's migration helper can distinguish a syntax-tree parse failure from a standalone-block validation error (preserving the exact invariant that migration never falls back after a valid syntax tree establishes a compound or nested declaration):
     ```rust
     pub enum ProfileProbe {
         Parsed {
             first_dictionary: Option<Range<usize>>,
             result: Result<Option<ProfileDeclaration>, SyntaxError>,
         },
         SyntaxError(SyntaxError),
     }
     ```
   - Expose two pure-`std` functions on `syntax`:
     - `pub fn profile_declaration_with(source: &[u8], dialect: Dialect, structured_data: bool, scan_dictionary: ProfileScanner<'_>) -> Result<Option<ProfileDeclaration>, SyntaxError>`
     - `pub fn probe_profile_declaration(source: &[u8], dialect: Dialect, structured_data: bool, legacy_collections: bool, scan_dictionary: ProfileScanner<'_>) -> ProfileProbe`
   - In `lex_into` and `parse_source`: replace `profile_blocks: Option<&mut Vec<ProfileDeclaration>>` with an option carrying both `scan: ProfileScanner<'_>` and `blocks: &mut Vec<ProfileDeclaration>` (passed only in `Format`, `Profile`, and `LegacyProfile` modes when a scanner is provided). Ordinary lexing/parsing/analysis passes `None`.
   - In `src/core/syntax/layout.rs`:
     - Update `parse_for_format` to accept `profile_scanner: Option<ProfileScanner<'_>>`:
       ```rust
       pub(crate) fn parse_for_format(
           source: &[u8],
           dialect: Dialect,
           structured_data: bool,
           profile_scanner: Option<ProfileScanner<'_>>,
       ) -> Result<FormatParse, SyntaxError>
       ```
     - Replace `use crate::core::Dialect;` in `layout.rs`'s `#[cfg(test)]` with `use super::Dialect;` so `layout.rs` has zero `crate::` references anywhere. In `keeps_the_complete_passive_profile_statement`, pass a tiny local test scanner (or test both `Some(...)` and `None`).

2. **New module `src/core/profile.rs`** (declared as `pub mod profile;` in `src/core/mod.rs`):
   - Owns the native profile-dictionary bridge between `core::syntax` and `crate::data`:
     - `pub(crate) fn scan_dictionary(bytes: &[u8]) -> Result<usize, String>`: wraps `crate::data::native_dictionary_prefix(bytes).map(|(_, length)| length)`.
     - `pub fn profile_declaration(source: &[u8], dialect: Dialect, structured_data: bool) -> Result<Option<ProfileDeclaration>, SyntaxError>`: calls `syntax::profile_declaration_with(source, dialect, structured_data, &scan_dictionary)`.
     - `pub fn migration_profile_declaration(source: &[u8], dialect: Dialect) -> Result<Option<ProfileDeclaration>, SyntaxError>`: implements the exact current 4-stage preference order (`current` -> `legacy` -> `current` -> `classic`, checking `crate::data::native_dictionary_prefix_versioned` on `first_dictionary` when `current` parsed cleanly, and never falling back past a valid syntax tree that rejected a non-standalone/duplicate declaration).
   - `src/config.rs` switches its 3 calls (`config.rs:69-72`) from `syntax::*profile_declaration` to `core::profile::*profile_declaration`.
   - `src/core/source_format.rs` and `src/core/source_format/verify.rs` pass `Some(&super::profile::scan_dictionary)` into `parse_for_format` (preserving `config preferences {{ ... }}` formatting untouched).

### 4. Simplifying `explainer/lab/src/lib.rs`

- Delete the entire mirrored shim block (`mod data`, `enum Dialect`, `struct Error`, `impl Error`, `fn display_text` — lines 6–86 of `explainer/lab/src/lib.rs`).
- Keep `#[path = "../../../src/core/syntax.rs"] #[allow(dead_code)] mod syntax;` and add `use syntax::Dialect;` (re-exported or imported by `classroom.rs`).
- Everything in `analyze_source` (`syntax::tokens_for_analysis`, `syntax::parse_for_analysis`, `error.message`, `error.span`, `error.is_incomplete()`) works directly against `syntax::SyntaxError` and `syntax::Dialect`.
- `explainer/lab/src/trace.rs` updates `WordKind::Data(..)` -> `WordKind::Scalar(..)`.

### 5. Mechanical Boundary Guard in `tests/module_graph.rs`

Add a test (or extend the existing graph test) in `tests/module_graph.rs` that inspects `src/core/syntax.rs` and `src/core/syntax/layout.rs` (excluding `#[cfg(test)]` blocks, using the existing Rust tokenizer/cfg-test stripper in `tests/module_graph.rs`) and asserts:
- Zero `crate::` paths in non-test code.
- Zero `super::` paths in `src/core/syntax.rs` non-test code.
- In `src/core/syntax/layout.rs`, zero `crate::` paths and zero `super::super::` paths in non-test code (single `super::` inside `layout.rs` refers only to its parent `syntax.rs`).

Note: `src/core/syntax.rs`'s existing `#[cfg(test)]` module still calls `super::super::format::function_body` for round-trip printing tests; excluding `#[cfg(test)]` matches how `tests/module_graph.rs` already analyzes production module edges and keeps test-only round-trip checks intact.

### 6. Testing Strategy

- **Scalar parity unit test** (in `src/core/mod.rs` or `src/core/syntax.rs` tests): verify `syntax::parse_scalar` and `crate::data::typed_scalar` agree across valid and invalid edge cases (`null`, `true`, `false`, `0`, `-0`, `42`, `-123`, `0.5`, `-0.25`, `1e10`, `1E+10`, `1.5e-3`, `1e400`, `1e-400`, `01`, `-01`, `+1`, `.5`, `1.`, `1e`, `1e+`, `-`, ` 1`, `1 `, `NaN`, `inf`, `true1`, `""`).
- **SyntaxError / `From<SyntaxError> for core::Error` unit tests**: verify `Display`, `is_incomplete()`, `rakitzis_message(true/false)` for both `SyntaxError` directly and converted `core::Error`.
- **Profile migration & standalone validation tests**: existing `src/config.rs` profile and migration test suite plus `src/core/source_format` tests verify identical behavior through `core::profile`.
- **Redirected child structured-argument execution test**: verify Rakitzis mode with a redirected command receiving a non-scalar structured value (e.g. dict or vector argument with `>` redirection) executes cleanly in the child without using `WordKind::Data`.
- **WASM lab check**: `cargo check --locked --manifest-path explainer/lab/Cargo.toml` (and check for zero warnings in `explainer/lab` as well as root crate).
- **Module graph check**: `cargo test --locked --test module_graph` passes with the new syntax-isolation assertion.
- **Full regression suite**: `cargo test --locked -- --test-threads=1` and `tests/run-rakitzis.sh target/debug/rcrs`.

## What's Left to the Builder

- Exact helper naming inside `src/core/eval.rs` for the closure-based redirected-child helper (`eval_redirected_child_with` / `fork_run_output` / `run_job_output_with`) and whether classic `eval_simple` also uses it directly (recommended for symmetry).
- Exact placement of the `parse_scalar` vs `data::typed_scalar` parity test (e.g., in `src/core/mod.rs` `#[cfg(test)]` so `src/core/syntax.rs` stays free of `crate::data` even inside its test module, or inside `syntax.rs`'s existing `#[cfg(test)]`).
- Exact helper structuring in `tests/module_graph.rs` for reusing its existing Rust tokenizer to check `src/core/syntax.rs` and `src/core/syntax/layout.rs`.
