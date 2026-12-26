# Editor `Hooks` Capability Traits Design

**Date:** 2026-12-25
**Status:** Draft (pending user approval)
**Scope:** Follow-up to Slice 3 (`bc8fd600`, Session & Editor Loop Modularity — Approach 2 from M4)

---

## 1. Intent & Why

Slice 3 decomposed `EditSession` into single-owner host modules (`prompt_host`, `menu_host`, `completion_host`, `help_host`) and split `src/editor/mod.rs` into `state.rs`, `actions.rs`, and `read_loop.rs`. However, the seam between the editor and its host is still a single 44-method `pub trait Hooks` in `src/editor/mod.rs`:
- Internal editor modules that only need one capability (e.g., `editor/menu.rs` only needs 3 menu callback methods; `editor/state.rs::History` only needs 2 history methods; `editor/actions.rs` never touches keybindings or external browsers) must still depend on all 44 methods.
- `EditSession` in `src/session.rs` implements all 44 methods in one ~350-line `impl Hooks` block rather than mirroring the separated session hosts.

Splitting `Hooks` into six non-overlapping capability traits with a blanket-implemented `Hooks` supertrait gives real compile-time capability isolation inside `src/editor/` and mirrors the session host boundaries 1-to-1, with zero runtime overhead and minimal churn.

---

## 2. Goals, Non-Goals, and Anti-Goals

### Goals
1. **Six non-overlapping capability traits in `src/editor/hooks.rs`** (re-exported at `rcrs::editor::*`), partitioning all 44 existing methods verbatim with identical signatures and default implementations.
2. **Blanket-implemented `pub trait Hooks` supertrait:** Keep `Editor::read`, `choose_preference`, `choose_preference_value`, `preview_menu`, and `ReadSession` taking `H: Hooks` so full editor hosts work identically with zero manual `impl Hooks for X {}` boilerplate.
3. **Narrow internal editor bounds:** Tighten `editor/menu.rs`, `editor/state.rs`, and `editor/actions.rs` to accept only the capability traits they actually call, and prove that narrowing with minimal single-trait test hosts.
4. **Mirror session host boundaries:** Replace `EditSession`'s monolithic `impl Hooks` block in `src/session.rs` with six focused `impl <Capability>Hooks for EditSession<'_>` blocks.
5. **Preserve all invariants:** Zero new dependencies, `src/core/syntax.rs` untouched, zero cycles (`tests/module_graph.rs`), and zero user-visible behavior changes.

### Non-Goals
- **No changes to standalone `BrowserHooks` / `PreferencesHooks`:** `help_browser.rs`, `theme_browser.rs`, `preferences.rs`, and `session/keymap.rs` remain untouched.
- **No changes to `Hooks` method signatures, names, or default behavior:** Every one of the 44 methods keeps its exact signature and default body.
- **No changes to `Session::new` host command registration (M1) or preferences (M2).**

### Anti-Goals
- Do **not** introduce `&mut dyn <Capability>Hooks` accessor methods on `Hooks` (fights `&mut Shell` ownership across session hosts and blocks simultaneous capability borrows).
- Do **not** duplicate methods across multiple capability traits.

---

## 3. Approaches Considered

| Approach | Description | Tradeoffs | Decision |
| --- | --- | --- | --- |
| **A. Supertrait Composition** | Define 6 capability traits in `src/editor/hooks.rs` + blanket `pub trait Hooks: PromptHooks + MenuHooks + CompletionHooks + EditingHooks + BindingHooks + SessionHooks {}`; narrow `menu.rs`, `state.rs`, `actions.rs`; split `EditSession` into 6 `impl` blocks. | Idiomatic zero-overhead Rust, real compile-time isolation inside `src/editor/`, 1-to-1 match with session hosts, tiny blast radius (`TestHooks` in `tests/editor.rs` just splits into 3 small impls + 3 empty one-liners). | **Selected** |
| **B. Accessor Sub-Objects (`hooks.menu() -> &mut dyn MenuHooks`)** | Have `PromptHost`/`MenuHost`/`CompletionHost` implement capability traits directly behind accessor methods on `Hooks`. | Fights Rust's borrow checker because all three hosts require `&mut Shell` at call time and `apply_editor_action` needs multiple capabilities simultaneously. | Rejected |
| **C. Option A + Unify `BrowserHooks` into `BindingHooks`** | Fold standalone `BrowserHooks` into `BindingHooks`. | Extra churn across 5 browser/session files and forces `Option<&RefCell<Bindings>>` into standalone browsers that currently guarantee non-optional bindings. | Rejected |

---

## 4. Capability Trait Partition (44 Methods Total)

All six traits and the blanket `Hooks` supertrait live in **`src/editor/hooks.rs`** and are re-exported from **`src/editor/mod.rs`** (`pub use hooks::{BindingHooks, CompletionHooks, EditingHooks, Hooks, MenuHooks, PromptHooks, SessionHooks};`).

1. **`PromptHooks` (8 methods — 1 required, 7 defaulted):**
   - `prompt(&mut self, continuation: bool, mode: Mode) -> Prompt` *(required)*
   - `prompt_open(&mut self, _continuation: bool)`
   - `prompt_viewport(&mut self, _viewport: (usize, usize))`
   - `redraw_primary(&mut self) -> Option<(String, String)>`
   - `semantic_prompt(&self) -> bool`
   - `notifications(&mut self) -> Vec<String>`
   - `style(&mut self, _role: &str) -> Option<String>`
   - `highlight(&mut self, _source: &str) -> Vec<Highlight>`

2. **`MenuHooks` (8 methods — all defaulted):**
   - `menu_frontend(&self, _context: &str) -> ResolvedMenu`
   - `open_menu(&mut self, _session_id: u64, _frontend: &ResolvedMenu)`
   - `close_menu(&mut self)` *(default calls `self.cancel_menu_callback()`)*
   - `menu_cwd(&self) -> crate::data::Value`
   - `menu_callback(&mut self, _session_id: u64, _name: &str, _snapshot: crate::data::Value) -> Option<Result<crate::data::Value, String>>`
   - `menu_callback_pending(&self) -> bool`
   - `cancel_menu_callback(&mut self)`
   - `run_menu_foreground(&mut self, _name: &str, _snapshot: crate::data::Value) -> io::Result<Option<crate::data::Value>>`

3. **`CompletionHooks` (8 methods — all defaulted):**
   - `complete(&mut self, _source: &str, _cursor: usize) -> Option<Completion>`
   - `complete_menu(&mut self, source: &str, cursor: usize) -> Option<CategorizedCompletion>` *(default wraps `self.complete`)*
   - `poll_completion(&mut self) -> Option<Option<Completion>>`
   - `poll_menu_results(&mut self) -> Option<Option<CategorizedCompletion>>` *(default wraps `self.poll_completion`)*
   - `cancel_completion(&mut self)`
   - `start_picker(&mut self, _kind: &PickerKind, _source: &str, _cursor: usize, _query: &str) -> bool`
   - `pick_directory(&mut self, _path: &str) -> io::Result<()>`
   - `picker_binding(&self, _words: &[OsString]) -> Option<OsString>`

4. **`EditingHooks` (7 methods — 1 required, 6 defaulted):**
   - `check(&mut self, source: &str) -> Validation` *(required)*
   - `history(&mut self) -> Vec<String>`
   - `history_argument<'a>(&self, source: &'a str) -> Option<&'a str>`
   - `argument_pair(&self, source: &str, cursor: usize) -> Option<(Range<usize>, Range<usize>)>`
   - `word_context(&self, source: &str, cursor: usize) -> Option<crate::core::cursor::Context>`
   - `abbreviation(&self, _source: &str, _cursor: usize) -> Option<(Range<usize>, String)>`
   - `suggestion(&self, _prefix: &str) -> Option<&str>`

5. **`BindingHooks` (6 methods — all defaulted):**
   - `bindings(&self) -> Option<&RefCell<Bindings>>`
   - `editing_map(&mut self, _map: BindingMap)`
   - `chord_timeout(&self) -> Duration`
   - `prefix_hints(&self) -> bool`
   - `binding_action(&self, words: &[OsString]) -> Option<EditorAction>`
   - `run_binding(&mut self, _words: &[OsString], _map: BindingMap) -> io::Result<BindingRun>`

6. **`SessionHooks` (7 methods — all defaulted):**
   - `refresh_preferences(&mut self) -> bool`
   - `active_keymap(&self) -> Option<Keymap>`
   - `edit_buffer(&mut self, _source: &str, _cursor: usize) -> io::Result<Option<String>>`
   - `help_at_cursor(&mut self, _source: &str, _cursor: usize) -> io::Result<()>`
   - `browse_help(&mut self) -> io::Result<()>`
   - `browse_preferences(&mut self) -> io::Result<()>`
   - `navigate_directory(&mut self, _older: bool) -> io::Result<bool>`

7. **Blanket Supertrait (`Hooks`):**
   ```rust
   pub trait Hooks:
       PromptHooks + MenuHooks + CompletionHooks + EditingHooks + BindingHooks + SessionHooks
   {
   }

   impl<T> Hooks for T where
       T: PromptHooks + MenuHooks + CompletionHooks + EditingHooks + BindingHooks + SessionHooks
   {
   }
   ```

---

## 5. Call-Site Narrowing & Updates

- **`src/editor/menu.rs`:** `CompletionMenu::program_rows` narrows `hooks: &mut impl super::Hooks` → `hooks: &mut impl super::MenuHooks`.
- **`src/editor/state.rs`:** `History::insert_last_word` and `History::move_to` narrow `hooks: &mut impl Hooks` → `hooks: &mut impl EditingHooks`.
- **`src/editor/actions.rs`:**
  - `submit`: `hooks: &mut (impl EditingHooks + PromptHooks)`
  - `offer_menu_completion`: `hooks: &impl MenuHooks`
  - `apply_editor_action`: `hooks: &mut (impl EditingHooks + CompletionHooks + MenuHooks)`
  - `StubHooks` test host implements only `EditingHooks`, `PromptHooks`, `CompletionHooks`, and `MenuHooks` (no `BindingHooks` or `SessionHooks`).
- **`src/editor/read_loop.rs` & `src/editor/mod.rs`:** Keep `H: Hooks` / `hooks: &mut impl Hooks` unchanged.
- **`src/session.rs`:** Replace `impl Hooks for EditSession<'_>` with six focused impl blocks (`PromptHooks`, `MenuHooks`, `CompletionHooks`, `EditingHooks`, `BindingHooks`, `SessionHooks`).
- **`src/session/preferences_browser.rs`:** Import `BindingHooks`, `CompletionHooks`, `MenuHooks`, `SessionHooks` (replacing `Hooks`) and update UFCS calls `Hooks::chord_timeout` / `Hooks::binding_action` / `Hooks::run_binding` → `BindingHooks::*`.
- **`tests/editor.rs`:** Split `impl Hooks for TestHooks` into `PromptHooks`, `EditingHooks`, `CompletionHooks`, plus empty 1-line `MenuHooks`, `BindingHooks`, `SessionHooks` impls.
- **Capability isolation unit tests:** Add minimal single-trait unit tests in `src/editor/state.rs` (`History::move_to` / `insert_last_word` with a struct implementing *only* `EditingHooks`) and `src/editor/menu.rs` (`program_rows` with a struct implementing *only* `MenuHooks`).

---

## 6. Left to the Builder

- Exact task ordering and commit boundaries (recommended: create `editor/hooks.rs` + update `editor/` & `session/` & `tests/editor.rs` in one clean atomic compile boundary, then add the single-trait isolation tests and run full verification, or split into trait creation + consumer narrowing).
- Exact helper/test struct names for the single-trait isolation unit tests in `src/editor/state.rs` and `src/editor/menu.rs`.
