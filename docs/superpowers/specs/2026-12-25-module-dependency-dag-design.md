# Library Module Dependency DAG Design

**Date:** 2026-12-25  
**Status:** Draft (pending review)  
**Scope:** Eliminate all direct and transitive module dependency cycles in `src/lib.rs`, consolidating [01-modularity.md](../../architecture-review/01-modularity.md) (M3) with two additional cycles uncovered in the current `v0.3.0` codebase (`analysis ↔ completion` and `core ↔ data`).

---

## Intent and Why

All core subsystems of `rcrs` live inside a single Rust library crate ([`src/lib.rs`](../../../src/lib.rs)). While Rust permits arbitrary mutual imports between modules in one crate, five bidirectional cycles have accumulated across top-level library modules:

1. **`core ↔ data`** — `core` depends on `data` (`Value`, format codecs, operations), while `src/data/operations.rs` imports `crate::core::Argument` (for `as_value`/`evaluate`) and calls `crate::core::process::read_pipeline_input` (which transitively drags `jobs` and `unix` into `data`).
2. **`analysis ↔ completion`** — `src/analysis.rs` imports `completion::{Context, Position, context_with_mode, candidate_edit}` solely to inspect the word at the cursor, while `src/completion.rs` calls `analysis::static_completions`.
3. **`completion ↔ editor`** — `src/editor/mod.rs` imports `completion::{Context, context}` for cursor-word editing (`delete_path_component`, `word_context`), while `src/completion.rs` imports three plain-data structs (`Choice`, `Completion`, `CategorizedCompletion`) from `editor`.
4. **`editor ↔ themes`** — `src/editor/prompt.rs` imports `themes::{ColorCapability, Style, StyledRun}`, while `src/themes/program.rs` builds `editor::PromptNode`.
5. **`editor ↔ help_catalog`** *(also creating a 4-module transitive loop: `editor → completion → analysis → help_catalog → editor`)* — `src/editor/help_browser.rs` and `src/editor/preferences.rs` call `help_catalog::rank`, while `src/help_catalog.rs` reads the static `editor::ACTIONS` slice.

These cycles make it harder to reason about change impact, force read-only source tooling (`analysis`, LSP) to depend on interactive completion and editor modules, prevent `data` from remaining a pure leaf module, and obscure where new types belong.

This design untangles all five cycles into a strict, zero-cycle layered DAG where every type sits with its natural semantic owner, `data` is a pure leaf module, `editor` sits cleanly at the top (imported by nothing below it), and an automated test prevents regressions.

---

## Goals, Non-Goals, and Anti-Goals

### Goals

1. **Pure leaf `data` module (break `core ↔ data`):** Remove all `crate::core` references from `src/data/` so `data` has zero internal dependencies on `core`, `jobs`, or `unix`.
2. **Syntax-owned cursor context & completion-owned DTOs (break `analysis ↔ completion` and `completion ↔ editor`):**
   - Move cursor-context extraction and shell word quoting (`Position`, `Context`, `context`, `context_with_mode`, `quote`, `picker_replacement`, `quote_candidate`, `candidate_edit`) out of `src/completion.rs` into `src/core/cursor.rs` (sibling to `src/core/syntax.rs`), re-exported from `src/completion.rs`.
   - Move `Choice`, `Completion`, and `CategorizedCompletion` out of `src/editor/mod.rs` into `src/completion.rs`, re-exported from `src/editor/mod.rs`.
   - Update `src/analysis.rs` and `src/editor/mod.rs` to consume cursor context directly from `crate::core::cursor`.
3. **Themes-owned `PromptNode` (break `editor ↔ themes`):** Move `PromptNode` from `src/editor/prompt.rs` into `src/themes/` right beside `Style`, `StyledRun`, and `ColorCapability`, re-exported from `src/editor/mod.rs` and `src/editor/prompt.rs`. Keep `PromptLayout` and ANSI prompt rendering (`render_prompt_nodes`) in `src/editor/prompt.rs`.
4. **Leaf-owned editor action metadata (break `editor ↔ help_catalog` and the transitive loop):** Extract the pure static `EditorAction` enum, `ACTIONS` slice, and `EditorAction::parse` into one tiny internal leaf module `src/actions.rs` (`mod actions;` in `src/lib.rs`), re-exported from `src/editor/mod.rs`. Keep `impl EditorAction { pub fn maps(self) -> &'static [BindingMap] }` in `src/editor/mod.rs`. Update `src/help_catalog.rs` to read `crate::actions::ACTIONS` instead of `crate::editor::ACTIONS`. Keep `rank()` in `src/help_catalog.rs`—`editor → help_catalog::rank` is now strictly downward and acyclic.
5. **Automated zero-cycle enforcement:** Add a fast unit/integration test that scans non-test `crate::<module>` references across `src/lib.rs`'s top-level modules and asserts:
   - Zero cycles (direct or transitive) across the entire library module graph.
   - `data` has zero outgoing edges to other internal library modules.
   - `editor` has zero incoming edges from other internal library modules.

### Non-Goals

- **No Cargo workspace or multi-crate split.** `rcrs` remains a single native Cargo package plus `explainer/lab`.
- **No redesign of `preferences`, `Session`, `EditSession`, `Hooks`, or host-command registration** (separate modularity slices).
- **No `explainer/lab` syntax-seam extraction** (separate M6 slice). `src/core/syntax.rs` stays untouched so `explainer/lab`'s `#[path = "../../../src/core/syntax.rs"]` continues compiling as-is.
- **No behavioral changes** to shell evaluation, structured data operations, completion, analysis, LSP, themes, help, or editing.
- **No removal of `#[cfg(test)]` cross-module assertions** such as `src/help_catalog/tests.rs` checking `crate::editor::DEFAULT_CHORD_TIMEOUT` (the DAG invariant covers non-test production code).

### Anti-Goals

- Duplicating `ACTIONS`, `PromptNode`, or cursor-context logic across modules to hide a cycle.
- Creating unnecessary one-function plumbing modules (e.g., separate `text.rs` or `presentation.rs`) when a natural existing owner already fits cleanly in the DAG.
- Breaking existing CLI (`src/session/*`, `src/lsp/*`, `src/help.rs`, `src/main.rs`) or test imports unnecessarily when clean `pub use` re-exports preserve them.

---

## Constraints

- **Dependencies:** `Cargo.toml` unchanged (zero new normal or dev dependencies).
- **WASM lab compatibility:** `src/core/syntax.rs` must not gain dependencies on `crate::core::cursor` or any new parent-module items; `explainer/lab/src/lib.rs` must continue building cleanly.
- **Public import stability:** Keep `pub use` re-exports at existing paths (`rcrs::editor::{ACTIONS, EditorAction, Choice, Completion, CategorizedCompletion, PromptNode}`, `rcrs::completion::{Context, Position, context, context_with_mode, quote, picker_replacement}`). The only intentional path change is removing `Argument`-taking helpers (`as_value`, `evaluate`) from `rcrs::data::operations`, because `data` cannot mention `core::Argument` without preserving the `core ↔ data` cycle; its few internal/test callers migrate to `core::Argument::to_value` (or `core::eval` / `data::parse_document`).
- **Verification baseline:** `cargo test --locked -- --test-threads=1`, `cargo test --locked`, `tests/run-rakitzis.sh target/debug/rcrs`, and `scripts/release/smoke.py` must pass.

---

## Approaches Considered

1. **Approach 1 — Minimal-footprint downward moves with one internal leaf (`src/actions.rs`) *(Selected)*:** Move each misplaced type to its natural existing owner (`core::cursor`, `completion` DTOs, `themes::PromptNode`, pure `data`), add only `src/actions.rs` so `help_catalog` does not depend on `editor`, and keep `rank()` in `help_catalog` as a downward dependency from `editor`. Produces a strict zero-cycle DAG with the smallest footprint and clearest domain ownership.
2. **Approach 2 — Explicit neutral-primitives layer (3 internal leaf modules: `presentation`, `actions`, `text`):** Also split `Style`/`StyledRun`/`ColorCapability`/`PromptNode` out of `themes` into `presentation`, and split `rank()` out of `help_catalog` into `text`. Rejected because `Style`/`StyledRun` naturally belong to `themes`, `rank()` naturally belongs to `help_catalog` (and `editor → help_catalog` is already strictly downward once `actions` is extracted), and extra plumbing modules add indirection without reducing cycles further.
3. **Multi-crate workspace split:** Dropped per the architecture review—getting a clean single-crate DAG first is the right prerequisite before ever considering separate crates.

---

## Target Module DAG

Every non-test `crate::` import in `src/lib.rs` flows strictly downward across these layers:

| Layer | Modules | Allowed internal dependencies |
| --- | --- | --- |
| 0 (pure leaves) | `unix`, `inspection`, `history`, `data`, `actions` | None |
| 1 (process jobs) | `jobs` | `unix` |
| 2 (shell language) | `core` (incl. `core::cursor`) | `unix`, `jobs`, `data` |
| 3 (catalog & themes) | `help_catalog`, `themes` | `help_catalog → actions, core, data`; `themes → core, data, inspection` |
| 4 (static analysis) | `analysis` | `core`, `data`, `help_catalog` |
| 5 (completions) | `completion` | `core`, `data`, `analysis`, `inspection`, `unix` |
| 6 (terminal editor) | `editor` | `actions`, `core`, `data`, `help_catalog`, `themes`, `completion` |

Notice:
- **Zero direct or transitive cycles** anywhere in `src/lib.rs`.
- `data` has **zero** outgoing internal edges (Layer 0 leaf).
- `editor` has **zero** incoming internal edges (Layer 6 top).
- `analysis` (and therefore `--analyze` and `--lsp`) no longer imports `completion` or `editor`.

---

## Detailed Design

### 1. Break `core ↔ data` (`src/data/operations.rs`, `src/core/eval/`, `src/completion/catalog.rs`)

Currently `src/data/operations.rs` has two couplings back to `core`:
- `pub fn as_value(argument: &Argument) -> Result<Value, String>` (which is actually infallible—every `Ok(...)` branch succeeds!)
- `pub fn evaluate(name: &[u8], args: &[Argument]) -> Option<Result<Value, String>>` and private `fn read_file(format, path)` calling `crate::core::process::read_pipeline_input(...)`.

**Changes:**
- Add `pub fn to_value(&self) -> Value` on `core::Argument` (in `src/core/eval.rs`, where `Argument` is defined) with identical semantics (`Argument::Value(v) => v.clone()`, `Argument::Word(w) => w.to_str().map(String).unwrap_or_else(Bytes)`).
- Move `read` file-reading dispatch into `src/core/eval/structured.rs` (where `b"read"` is already special-cased at line 1343): accept `[format, path]` (converting both via `Argument::to_value()`, supporting both `Argument::Word` and `Argument::Value(Value::String | Value::Bytes)` just as `evaluate` + `operate` do today), read stdin (`"-"`) or `std::fs::File::open(OsStr::from_bytes(path_bytes))` using `super::process::read_pipeline_input(..., crate::data::MAX_INPUT_BYTES + 1)`, and decode via `crate::data::parse_document(format, &input)`.
- Remove `use crate::core::Argument;`, `as_value`, `evaluate`, and `read_file` from `src/data/operations.rs`. In `pub fn operate`, replace the `(b"read", [format, path]) => read_file(...)` arm with `(b"read", _) => Err("read requires a shell evaluator".into())` (making `data::operations::operate` purely in-memory with zero `libc`/`std::fs`/`std::io` dependency while keeping `"read"` in `OPERATIONS` and `LIBRARY_SPELLINGS` for `core::eval::structured`, `analysis::lint`, and `help_catalog`). *(Design call: zero internal callers or tests call `operate(b"read", ...)` directly; this avoids duplicating `read_file` with divergent signal semantics and keeps `src/data/` 100% pure.)*
- Keep `OPERATIONS`, `LIBRARY_SPELLINGS`, `is_operation`, `operate`, `project`, `select_path_with`, `has_with`, etc. in `src/data/operations.rs`.
- Update callers of `operations::as_value`:
  - `src/core/eval/namespaces.rs`, `src/core/eval/structured.rs`, `src/completion/catalog.rs`
  - `tests/data_formats.rs` and `tests/native_namespaces.rs`
- Verify `grep -rn "crate::core\|crate::jobs\|crate::unix" src/data/` returns nothing.

### 2. Break `analysis ↔ completion` and `completion ↔ editor` (`src/core/cursor.rs`, `src/completion.rs`, `src/analysis.rs`, `src/editor/mod.rs`)

**A. Move cursor-context & shell word quoting into `src/core/cursor.rs`:**
- Create `src/core/cursor.rs` and expose `pub mod cursor;` from `src/core/mod.rs`.
- Move from `src/completion.rs` into `src/core/cursor.rs`:
  - `Position`, `Context`
  - `tolerant` (private), `word` (private)
  - `context`, `context_with_mode`
  - `quote`, `picker_replacement`
  - `pub(crate) fn quote_candidate(value: &str, position: Position, home_path: bool) -> String`
  - `pub(crate) fn candidate_edit(value: &str, position: Position, trailing_space: bool) -> String`
- `src/core/cursor.rs` depends only on `super::{Dialect, syntax::{Op, RedirectKind, Token, TokenKind, lex_with_data, var_byte}}` (no dependency on `completion`, `analysis`, or `editor`; `src/core/syntax.rs` is untouched).
- Re-export `pub use crate::core::cursor::{Context, Position, context, context_with_mode, picker_replacement, quote};` from `src/completion.rs` so existing callers (`src/session/*`, `tests/completion.rs`, etc.) keep working without churn.
- Update `src/analysis.rs` to import `crate::core::cursor::{self, Context, Position}` instead of `crate::completion`.
- Update `src/editor/mod.rs` (`word_context`, `delete_path_component`, tests) to import `crate::core::cursor::{Context, context}` instead of `crate::completion`.

**B. Move completion result DTOs into `src/completion.rs`:**
- Move `Choice`, `Completion`, `CategorizedCompletion`, and `impl From<Completion> for CategorizedCompletion` from `src/editor/mod.rs` into `src/completion.rs` (keeping their exact `#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]` attributes and fields).
- Re-export `pub use crate::completion::{CategorizedCompletion, Choice, Completion};` from `src/editor/mod.rs` so existing CLI/test imports (`rcrs::editor::{Choice, Completion, CategorizedCompletion}`) continue compiling unchanged.
- `src/completion.rs` no longer imports anything from `crate::editor`.

### 3. Break `editor ↔ themes` (`src/themes/mod.rs`, `src/themes/program.rs`, `src/editor/prompt.rs`, `src/editor/mod.rs`)

- Move `pub enum PromptNode` (which wraps `StyledRun` and `Style`) from `src/editor/prompt.rs` into `src/themes/mod.rs` (or `src/themes/style.rs`, re-exported as `pub use ...::PromptNode` at `src/themes/mod.rs`).
- Update `src/themes/program.rs` to import `super::PromptNode` instead of `crate::editor::PromptNode`.
- Update `src/editor/prompt.rs` to `pub use crate::themes::PromptNode;` (and keep `PromptLayout` and `render_prompt_nodes` in `src/editor/prompt.rs`). `src/editor/mod.rs` continues to `pub use prompt::{PromptLayout, PromptNode, render_prompt_nodes};`.
- `src/themes/` no longer imports anything from `crate::editor`.

### 4. Break `editor ↔ help_catalog` and the transitive loop (`src/actions.rs`, `src/lib.rs`, `src/editor/mod.rs`, `src/help_catalog.rs`)

- Create `src/actions.rs` containing the `editor_actions!` macro invocation defining `pub enum EditorAction`, `pub const ACTIONS: &[(&str, &str)]`, and `EditorAction::parse(name: &OsStr) -> Option<Self>` (zero dependencies outside `std::ffi::OsStr`).
- Declare `mod actions;` in `src/lib.rs`.
- In `src/editor/mod.rs`: `pub use crate::actions::{ACTIONS, EditorAction};` and keep `impl EditorAction { pub fn maps(self) -> &'static [BindingMap] { ... } }` right inside `src/editor/mod.rs` (valid inherent `impl` in the same crate).
- Update `src/help_catalog.rs` lines 731 and 778 to reference `crate::actions::ACTIONS` instead of `crate::editor::ACTIONS`.
- Leave `rank()` in `src/help_catalog.rs`; `editor/help_browser.rs` and `editor/preferences.rs` continue calling `crate::help_catalog::rank` (strictly downward from Layer 6 to Layer 3).

### 5. Automated Zero-Cycle DAG Regression Test

- Add a unit/integration test (e.g., in `src/lib.rs` `#[cfg(test)]` or `tests/module_graph.rs`) that reads all non-test `.rs` files under `src/` belonging to `src/lib.rs`'s top-level modules (`actions`, `analysis`, `completion`, `core`, `data`, `editor`, `help_catalog`, `history`, `inspection`, `jobs`, `themes`, `unix`):
  - Extracts top-level `crate::<module>` edges from non-test source lines (skipping `#[cfg(test)]` inline modules and `tests.rs` files, and ignoring string/comment false positives cleanly).
  - Runs a cycle check (e.g., DFS / Kahn's topological sort) and asserts **zero cycles** (direct or transitive).
  - Asserts `data` has **zero** outgoing internal module edges.
  - Asserts `editor` has **zero** incoming internal module edges.
  - Asserts `analysis` has **zero** edges to `completion` or `editor`.
  - Prints the exact offending `file:line` references if a future change ever violates the DAG.

---

## Left to the Builder

- Whether `PromptNode` lives directly in `src/themes/mod.rs` or in `src/themes/style.rs` (re-exported at `rcrs::themes::PromptNode` either way).
- Exact method name/signature on `core::Argument` (e.g., `pub fn to_value(&self) -> Value` vs. `pub fn into_value(self) -> Value` or both) as long as callers avoid `data -> core`.
- Exact location and Rust parser details of the automated module-graph DAG test (inline `#[cfg(test)]` in `src/lib.rs` vs. `tests/module_graph.rs`), provided it inspects real source files under `src/` and accurately handles comments, `#[cfg(test)] mod tests;` declarations vs. inline `#[cfg(test)] mod tests { ... }` blocks, and transitive cycles.
