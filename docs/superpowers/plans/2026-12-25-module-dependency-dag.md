# Library Module Dependency DAG Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Eliminate all five direct and transitive module dependency cycles in `src/lib.rs` (`core ↔ data`, `analysis ↔ completion`, `completion ↔ editor`, `editor ↔ themes`, and `editor ↔ help_catalog` + its 4-module transitive loop) and lock in the zero-cycle DAG with an automated regression test.

**Architecture:** Place each misplaced type with its natural semantic owner (`src/core/cursor.rs` for cursor-context/quoting, `src/completion.rs` for completion DTOs, `src/themes/` for `PromptNode`, pure in-memory `src/data/` with `:read` I/O in `src/core/eval/structured.rs`), add one tiny internal leaf `src/actions.rs` for static `EditorAction`/`ACTIONS` metadata so `help_catalog` never imports `editor`, and preserve existing public import paths via `pub use` re-exports.

**Tech Stack:** Rust (edition 2024), zero new dependencies, Cargo unit & integration tests, `explainer/lab` WASM parser check.

**Spec:** [docs/superpowers/specs/2026-12-25-module-dependency-dag-design.md](../specs/2026-12-25-module-dependency-dag-design.md)

## Global Constraints

- Dependencies: `Cargo.toml` unchanged (zero new normal or dev dependencies).
- WASM lab compatibility: `src/core/syntax.rs` must remain completely untouched so `explainer/lab/src/lib.rs` (`#[path = "../../../src/core/syntax.rs"]`) builds cleanly without new parent-module adapters.
- Public import stability: preserve `pub use` re-exports at `rcrs::editor::{ACTIONS, EditorAction, Choice, Completion, CategorizedCompletion, PromptNode}` and `rcrs::completion::{Context, Position, context, context_with_mode, quote, picker_replacement}`. Only `rcrs::data::operations::{as_value, evaluate}` are removed (internal callers migrate to `core::Argument::to_value` / `core::eval::structured`).
- Behavior preservation: zero user-visible changes to shell evaluation, `:read`, completion, analysis, LSP, themes, help, or editing.
- DAG invariant: across all non-test `.rs` files in `src/lib.rs`'s top-level modules, zero direct or transitive cycles; zero outgoing internal edges from `data`; zero incoming internal edges to `editor`; zero edges from `analysis` to `completion` or `editor`.
- Verification baseline: `cargo test --locked`, `cargo test --locked -- --test-threads=1`, `tests/run-rakitzis.sh target/debug/rcrs`, and `cargo check --manifest-path explainer/lab/Cargo.toml` (when toolchain target is available) must pass.

## Review Focus

- **`:read` with structured string/bytes paths, non-UTF-8 paths, stdin `"-"`, and invalid args:** Moving `:read` I/O from `data::operations` into `core/eval/structured.rs` must keep supporting both `Argument::Word` and `Argument::Value(Value::String | Value::Bytes)` paths and preserve error handling on bad format/path/arity (pinned in Task 1).
- **Re-export compatibility across CLI and integration tests:** Every existing `rcrs::editor::*` and `rcrs::completion::*` import must keep compiling via `pub use` re-exports without silent type mismatch (pinned in Tasks 2–4).
- **`explainer/lab` WASM parser seam:** `src/core/syntax.rs` must not gain any dependency on `core::cursor` or new parent items (pinned in Tasks 2 and 5).
- **`EditorAction` exhaustive split between `src/actions.rs` and `src/editor/mod.rs`:** `ACTIONS`, `EditorAction::parse`, `EditorAction::maps`, and `help_catalog` action entries must remain identical (pinned in Task 4).
- **DAG scanner accuracy on `#[cfg(test)] mod tests;` vs inline `#[cfg(test)] mod tests { ... }` and comments/strings:** The module-graph regression test must not skip `src/help_catalog.rs` after line 5's `#[cfg(test)] mod tests;` declaration and must self-test detection of both direct and 3+ node transitive cycles (pinned in Task 5).

---

## File Map

- **Modify:** `src/core/eval.rs` — Add `pub fn to_value(&self) -> Value` on `Argument`.
- **Modify:** `src/core/eval/structured.rs` — Handle `b"read"` file/stdin reading via `process::read_pipeline_input` + `data::parse_document`; migrate `operations::as_value` calls to `Argument::to_value`.
- **Modify:** `src/core/eval/namespaces.rs`, `src/completion/catalog.rs`, `tests/data_formats.rs`, `tests/native_namespaces.rs` — Migrate `operations::as_value` callers to `Argument::to_value`; add `:read` regression tests.
- **Modify:** `src/data/operations.rs` — Remove `use crate::core::Argument`, `as_value`, `evaluate`, and `read_file`; make `operate(b"read", _)` return `Err("read requires a shell evaluator".into())`.
- **Create:** `src/core/cursor.rs` — Syntax-oriented cursor context and shell word quoting (`Position`, `Context`, `context`, `context_with_mode`, `quote`, `picker_replacement`, `quote_candidate`, `candidate_edit`).
- **Modify:** `src/core/mod.rs` — Export `pub mod cursor;`.
- **Modify:** `src/completion.rs` — Re-export cursor items from `crate::core::cursor`; own `Choice`, `Completion`, `CategorizedCompletion`, and `From<Completion>`.
- **Modify:** `src/analysis.rs` — Import `Context`, `Position`, `context_with_mode`, `candidate_edit` from `crate::core::cursor` instead of `crate::completion`.
- **Modify:** `src/editor/mod.rs` — Import `Context`/`context` from `crate::core::cursor`; re-export `Choice`/`Completion`/`CategorizedCompletion` from `crate::completion`; re-export `ACTIONS`/`EditorAction` from `crate::actions` while retaining `impl EditorAction { pub fn maps(...) }`.
- **Modify:** `src/themes/mod.rs`, `src/themes/program.rs`, `src/editor/prompt.rs` — Move `PromptNode` into `src/themes/mod.rs`, import via `super::PromptNode` in `src/themes/program.rs`, and `pub use crate::themes::PromptNode;` in `src/editor/prompt.rs`.
- **Create:** `src/actions.rs` — Pure leaf defining `EditorAction`, `ACTIONS`, and `EditorAction::parse`.
- **Modify:** `src/lib.rs` — Declare `mod actions;`.
- **Modify:** `src/help_catalog.rs` — Replace `crate::editor::ACTIONS` with `crate::actions::ACTIONS`.
- **Create:** `tests/module_graph.rs` — Automated zero-cycle DAG and layer-boundary regression test with scanner self-tests.

---

### Task 1: Break `core ↔ data` cycle (pure leaf `src/data/`)

**Files:**
- Modify: `src/core/eval.rs`
- Modify: `src/core/eval/structured.rs`
- Modify: `src/core/eval/namespaces.rs`
- Modify: `src/data/operations.rs`
- Modify: `src/completion/catalog.rs`
- Test: `tests/data_formats.rs`, `tests/native_namespaces.rs`

**Interfaces:**
- Produces (`rcrs::core::Argument`): `pub fn to_value(&self) -> Value`
- Removes (`rcrs::data::operations`): `as_value`, `evaluate`, private `read_file`
- Updates (`rcrs::data::operations::operate`): `(b"read", _) => Err("read requires a shell evaluator".into())` (keeps `"read"` in `OPERATIONS` and `LIBRARY_SPELLINGS`)

- [ ] **Step 1: Write failing tests in `tests/data_formats.rs` for pure `operate(b"read", ...)` and structured-value `:read` paths**

Add two tests in `tests/data_formats.rs`:
1. `operate_read_requires_shell_evaluator`: asserts `rcrs::data::operations::operate(b"read", vec![Value::String("json".into()), Value::String("-".into())], |_, _| unreachable!()) == Err("read requires a shell evaluator".into())`.
2. `read_accepts_structured_string_path_and_rejects_non_string_path`: launches `CARGO_BIN_EXE_rcrs` with `--structured-data -c` against a temporary JSON file `{"ok":true}`:
   - `p={:parse json '"<path>"'}; :read json $p |> :to json` outputs `{"ok":true}\n` and exits 0.
   - `:read json 42` fails with non-zero status.

- [ ] **Step 2: Run the new test to verify `operate_read_requires_shell_evaluator` fails (RED)**

Run: `cargo test --locked --test data_formats operate_read_requires_shell_evaluator`
Expected: FAIL (current `operate(b"read", ...)` invokes `read_file` instead of returning `"read requires a shell evaluator"`).

- [ ] **Step 3: Add `Argument::to_value` in `src/core/eval.rs` and move `:read` file/stdin I/O into `src/core/eval/structured.rs`**

- In `src/core/eval.rs`: add `impl Argument { pub fn to_value(&self) -> Value { ... } }` matching the prior `as_value` conversion (`Argument::Value(v) => v.clone()`, `Argument::Word(w) => match w.to_str() { Some(t) => Value::String(t.into()), None => Value::Bytes(w.as_bytes().to_vec()) }`).
- In `src/core/eval/structured.rs`:
  - Replace `operations::as_value(arg)` calls (and `arguments_to_values`) with `arg.to_value()`.
  - Replace the `if command == b"read"` branch (`operations::evaluate(...)`) with a helper `read_document(args: &[Argument]) -> Result<Value, String>` that:
    - Requires `[format, path]` (returning `"invalid arguments to read"` otherwise).
    - Extracts UTF-8 `format` from `format.to_value()` (matching `data::operations::string` error semantics) and raw `path` bytes from `path.to_value()` (`Value::String(s) => s.as_bytes()`, `Value::Bytes(b) => b.as_slice()`, rejecting other types with a clear error).
    - Reads stdin (`b"-"`) or `std::fs::File::open(OsStr::from_bytes(path_bytes))` using `super::process::read_pipeline_input(..., crate::data::MAX_INPUT_BYTES + 1)` and decodes via `crate::data::parse_document(format, &input)`.

- [ ] **Step 4: Remove `core` coupling from `src/data/operations.rs` and update remaining callers**

- In `src/data/operations.rs`: remove `use crate::core::Argument;`, unused `AsRawFd`/`OsStrExt` imports (if unused), `pub fn as_value`, `pub fn evaluate`, and `fn read_file`. Change the `(b"read", [format, path])` arm in `operate` to `(b"read", _) => Err("read requires a shell evaluator".into())`.
- Update callers of `operations::as_value` to `Argument::to_value()` in:
  - `src/core/eval/namespaces.rs`
  - `src/completion/catalog.rs`
  - `tests/data_formats.rs` (`shell_strings_preserve_non_utf8_bytes_until_serialization`)
  - `tests/native_namespaces.rs` (`value` helper)

- [ ] **Step 5: Verify zero `data -> core/jobs/unix` edges and run tests**

Run:
1. `grep -rn "crate::core\|crate::jobs\|crate::unix" src/data/` — Expected: empty output.
2. `cargo test --locked --test data_formats && cargo test --locked --test data_runtime && cargo test --locked --test structured_cli && cargo test --locked --test native_namespaces && cargo test --locked --test completion_catalog -- --test-threads=1`
Expected: all PASS, `rustfmt --edition 2024 --check` clean.

- [ ] **Step 6: Commit**

```bash
git add src/core/eval.rs src/core/eval/structured.rs src/core/eval/namespaces.rs src/data/operations.rs src/completion/catalog.rs tests/data_formats.rs tests/native_namespaces.rs
git commit -m "Break core-data cycle by moving Argument conversion and read IO to core"
```

---

### Task 2: Break `analysis ↔ completion` and `completion ↔ editor` cycles (`src/core/cursor.rs` + completion DTOs)

**Files:**
- Create: `src/core/cursor.rs`
- Modify: `src/core/mod.rs`
- Modify: `src/completion.rs`
- Modify: `src/analysis.rs`
- Modify: `src/editor/mod.rs`

**Interfaces:**
- Produces (`rcrs::core::cursor`):
  - `pub enum Position { Command, Argument, Redirect, Variable }`
  - `pub struct Context { pub cursor: usize, pub replace: Range<usize>, pub command: Option<String>, pub arguments: Vec<String>, pub position: Position, pub prefix: String, pub quoted: bool }`
  - `pub fn context(source: &str, cursor: usize, dialect: Dialect) -> Option<Context>`
  - `pub fn context_with_mode(source: &str, cursor: usize, dialect: Dialect, structured: bool) -> Option<Context>`
  - `pub fn quote(value: &str) -> String`
  - `pub fn picker_replacement(source: &str, cursor: usize, dialect: Dialect, structured: bool) -> Option<Range<usize>>`
  - `pub(crate) fn quote_candidate(value: &str, position: Position, home_path: bool) -> String`
  - `pub(crate) fn candidate_edit(value: &str, position: Position, trailing_space: bool) -> String`
- Produces (`rcrs::completion`):
  - Re-exports `pub use crate::core::cursor::{Context, Position, context, context_with_mode, picker_replacement, quote};`
  - Owns `pub struct Choice`, `pub struct Completion`, `pub struct CategorizedCompletion`, and `impl From<Completion> for CategorizedCompletion`
- Produces (`rcrs::editor`):
  - Re-exports `pub use crate::completion::{CategorizedCompletion, Choice, Completion};`

- [ ] **Step 1: Create `src/core/cursor.rs` and expose `pub mod cursor;` from `src/core/mod.rs`**

Move `Position`, `Context`, `tolerant`, `word`, `context`, `context_with_mode`, `quote`, `picker_replacement`, `quote_candidate`, and `candidate_edit` verbatim from `src/completion.rs` into `src/core/cursor.rs`, importing only `super::{Dialect, syntax::{Op, RedirectKind, Token, TokenKind, lex_with_data, var_byte}}` and `std::ops::Range`. Leave `src/core/syntax.rs` completely untouched.

- [ ] **Step 2: Move completion DTOs into `src/completion.rs` and update re-exports**

- In `src/completion.rs`:
  - Remove `use crate::editor::{Choice, Completion};` and all `crate::editor::CategorizedCompletion` references.
  - Define `Choice`, `Completion`, `CategorizedCompletion`, and `impl From<Completion> for CategorizedCompletion` directly in `src/completion.rs` (keeping exact `#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]` and field names).
  - Add `pub use crate::core::cursor::{Context, Position, context, context_with_mode, picker_replacement, quote};` and `use crate::core::cursor::quote_candidate;`.
- In `src/editor/mod.rs`:
  - Replace `Choice`, `Completion`, `CategorizedCompletion` definitions with `pub use crate::completion::{CategorizedCompletion, Choice, Completion};`.
  - Update `word_context` (`src/editor/mod.rs:421-422`), `delete_path_component` (`:709`), and inline test (`:2682`) to use `crate::core::cursor::{Context, context}` instead of `crate::completion`.
- In `src/analysis.rs`:
  - Replace `use crate::completion::{self, Context, Position};` with `use crate::core::cursor::{self, Context, Position};`, updating `completion::context_with_mode` and `completion::candidate_edit` calls to `cursor::context_with_mode` and `cursor::candidate_edit`.

- [ ] **Step 3: Verify cycle removal, untouched `syntax.rs`, and tests**

Run:
1. `git diff -- src/core/syntax.rs` — Expected: empty output.
2. `grep -rn "crate::completion" src/analysis* src/editor*` and `grep -rn "crate::editor" src/completion*` — Expected: empty output (except `editor/mod.rs`'s downward `pub use crate::completion::{CategorizedCompletion, Choice, Completion};`).
3. `cargo test --locked --test analysis && cargo test --locked --test lsp && cargo test --locked --test completion && cargo test --locked --test completion_catalog -- --test-threads=1 && cargo test --locked --test editor -- --test-threads=1`
Expected: all PASS, `rustfmt --edition 2024 --check` clean.

- [ ] **Step 4: Commit**

```bash
git add src/core/cursor.rs src/core/mod.rs src/completion.rs src/analysis.rs src/editor/mod.rs
git commit -m "Break analysis-completion-editor cycles via core::cursor and completion DTOs"
```

---

### Task 3: Break `editor ↔ themes` cycle (move `PromptNode` into `src/themes/`)

**Files:**
- Modify: `src/themes/mod.rs`
- Modify: `src/themes/program.rs`
- Modify: `src/editor/prompt.rs`

**Interfaces:**
- Produces (`rcrs::themes`): `pub enum PromptNode { Text(StyledRun), LineBreak, Fill { glyph: String, style: Style }, Separator { glyph: String, fallback: String } }`
- Produces (`rcrs::editor::prompt` / `rcrs::editor`): `pub use crate::themes::PromptNode;` (preserves `rcrs::editor::PromptNode`)

- [ ] **Step 1: Move `PromptNode` into `src/themes/mod.rs` and update imports**

- Define `pub enum PromptNode` in `src/themes/mod.rs` right below `pub struct StyledRun`.
- In `src/themes/program.rs`: replace `use crate::editor::PromptNode;` with `PromptNode` imported from `super`.
- In `src/editor/prompt.rs`: remove the duplicate `pub enum PromptNode` definition and add `pub use crate::themes::PromptNode;`. Keep `PromptLayout` and `render_prompt_nodes` in `src/editor/prompt.rs`. (`src/editor/mod.rs` already has `pub use prompt::{PromptLayout, PromptNode, render_prompt_nodes};`.)

- [ ] **Step 2: Verify zero `themes -> editor` references and run tests**

Run:
1. `grep -rn "crate::editor" src/themes/` — Expected: empty output.
2. `cargo test --locked --lib editor::render && cargo test --locked --test themes && cargo test --locked --test prompt_ports -- --test-threads=1 && cargo test --locked --test editor -- --test-threads=1`
Expected: all PASS, `rustfmt --edition 2024 --check` clean.

- [ ] **Step 3: Commit**

```bash
git add src/themes/mod.rs src/themes/program.rs src/editor/prompt.rs
git commit -m "Break editor-themes cycle by moving PromptNode into themes"
```

---

### Task 4: Break `editor ↔ help_catalog` cycle and transitive loop (`src/actions.rs`)

**Files:**
- Create: `src/actions.rs`
- Modify: `src/lib.rs`
- Modify: `src/editor/mod.rs`
- Modify: `src/help_catalog.rs`

**Interfaces:**
- Produces (`crate::actions`): `pub enum EditorAction`, `pub const ACTIONS: &[(&str, &str)]`, `impl EditorAction { pub fn parse(name: &OsStr) -> Option<Self> }`
- Produces (`rcrs::editor`): `pub use crate::actions::{ACTIONS, EditorAction};` plus inherent `impl EditorAction { pub fn maps(self) -> &'static [BindingMap] }` in `src/editor/mod.rs`

- [ ] **Step 1: Create `src/actions.rs` and declare `mod actions;` in `src/lib.rs`**

- Move the `editor_actions!` macro definition and invocation from `src/editor/mod.rs` verbatim into `src/actions.rs` (importing only `use std::ffi::OsStr;`).
- Add `mod actions;` to `src/lib.rs`.
- In `src/editor/mod.rs`: add `pub use crate::actions::{ACTIONS, EditorAction};` and retain `impl EditorAction { pub fn maps(self) -> &'static [BindingMap] { ... } }`.
- In `src/help_catalog.rs`: replace `crate::editor::ACTIONS` (at `subtopics` and `entries`) with `crate::actions::ACTIONS`. Leave `rank()` in `src/help_catalog.rs` and `crate::editor::DEFAULT_CHORD_TIMEOUT` in `src/help_catalog/tests.rs` untouched.

- [ ] **Step 2: Verify zero non-test `help_catalog -> editor` references and run tests**

Run:
1. `grep -rn "crate::editor" src/help_catalog.rs src/help_catalog/topics.rs` — Expected: empty output.
2. `cargo test --locked --lib help_catalog && cargo test --locked --test help && cargo test --locked --test keymaps && cargo test --locked --test analysis && cargo test --locked --test lsp && cargo test --locked --test editor -- --test-threads=1`
Expected: all PASS, `rustfmt --edition 2024 --check` clean.

- [ ] **Step 3: Commit**

```bash
git add src/actions.rs src/lib.rs src/editor/mod.rs src/help_catalog.rs
git commit -m "Break editor-help_catalog cycle via internal actions leaf module"
```

---

### Task 5: Add automated zero-cycle DAG regression test (`tests/module_graph.rs`) and full verification

**Files:**
- Create: `tests/module_graph.rs`

**Interfaces:**
- Consumes: `src/lib.rs` and all `.rs` source files under `src/` belonging to `src/lib.rs`'s top-level modules
- Produces: automated regression test enforcing zero direct or transitive cycles and the `data`/`editor`/`analysis` layer invariants

- [ ] **Step 1: Write `tests/module_graph.rs` with scanner self-tests and real library DAG assertions**

Implement in `tests/module_graph.rs`:
- `lib_modules(lib_rs: &str) -> BTreeSet<String>`: parses top-level `mod <name>;` / `pub mod <name>;` declarations from `src/lib.rs` (handling attributes such as `#[doc(hidden)]` above `pub mod unix;`, while skipping `#[cfg(test)]` declarations).
- `extract_edges(source: &str, owner: &str, modules: &BTreeSet<String>) -> Vec<(usize, String)>`:
  - Strips `//` line comments, nested `/* ... */` block comments, raw/normal string literals, and char literals so comments/strings never create false edges.
  - Skips inline `#[cfg(test)]` items (`#[cfg(test)] mod tests { ... }` or `#[cfg(test)] fn ... { ... }` tracked by brace depth), while **not** skipping the rest of a file after an external `#[cfg(test)] mod tests;` semicolon declaration (critical for `src/help_catalog.rs`!).
  - Captures every `crate::<target>` where `target != owner` and `target` is in `modules`, recording `(line_number, target)`.
- `find_cycle(nodes: &BTreeSet<String>, edges: &BTreeMap<String, BTreeMap<String, Vec<String>>>) -> Option<Vec<String>>`: DFS cycle finder returning the exact cycle path (e.g., `["a", "b", "c", "a"]`) when any direct or transitive cycle exists.
- Two tests inside `tests/module_graph.rs`:
  1. `scanner_detects_direct_and_transitive_cycles_and_handles_cfg_test_forms`: verifies `extract_edges` ignores comments/strings and inline `#[cfg(test)] mod tests { ... }`, STILL scans lines *after* `#[cfg(test)] mod tests;`, and `find_cycle` detects both 2-node (`a <-> b`) and 3-node (`a -> b -> c -> a`) cycles while returning `None` on a DAG.
  2. `library_module_graph_is_acyclic_and_respects_layer_boundaries`: scans all non-test `.rs` files in `src/` belonging to `lib_modules("src/lib.rs")` (skipping `tests.rs` files), asserts:
     - `find_cycle(&modules, &edges)` is `None` (printing the cycle path and every offending `file:line` on failure).
     - `edges.get("data")` is empty (`data` is a pure Layer 0 leaf).
     - No module has an edge to `"editor"` (`editor` is a Layer 6 top module).
     - `"analysis"` has no edge to `"completion"` or `"editor"`.

- [ ] **Step 2: Run the new module-graph test**

Run: `cargo test --locked --test module_graph`
Expected: PASS (2/2 tests pass, zero warnings).

- [ ] **Step 3: Run full verification suite (parallel, serial, Rakitzis trip suite, WASM lab check)**

Run under clean environment (`/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}"`):
1. `cargo test --locked`
2. `cargo test --locked -- --test-threads=1`
3. `tests/run-rakitzis.sh target/debug/rcrs`
4. `cargo check --locked --manifest-path explainer/lab/Cargo.toml` (verifies `explainer/lab` compiles against untouched `src/core/syntax.rs`)
5. `rustfmt --edition 2024 --check tests/module_graph.rs`

Expected: all exit 0 with zero failures.

- [ ] **Step 4: Commit**

```bash
git add tests/module_graph.rs
git commit -m "Add automated library module dependency DAG regression test"
```
