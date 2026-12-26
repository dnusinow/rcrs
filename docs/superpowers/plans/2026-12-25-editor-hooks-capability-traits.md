# Editor `Hooks` Capability Traits Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Partition the 44-method `rcrs::editor::Hooks` trait into six non-overlapping capability traits (`PromptHooks`, `MenuHooks`, `CompletionHooks`, `EditingHooks`, `BindingHooks`, `SessionHooks`) composed by a blanket-implemented `Hooks` supertrait, split `EditSession`'s `impl Hooks` to mirror the session hosts, and narrow internal editor bounds in `menu.rs`, `state.rs`, and `actions.rs`.

**Architecture:** Define all six capability traits and the blanket `pub trait Hooks` supertrait in `src/editor/hooks.rs` (re-exported at `rcrs::editor::*`), migrate the three `Hooks` implementors (`EditSession`, `TestHooks`, `StubHooks`) cleanly in Task 1 so every commit compiles and passes tests, then narrow `editor/menu.rs`, `editor/state.rs`, and `editor/actions.rs` to their minimal capability bounds in Task 2 with single-trait isolation unit tests.

**Tech Stack:** Rust (edition 2024), zero new dependencies, Cargo unit & PTY integration tests, `explainer/lab` WASM parser check.

**Spec:** [docs/superpowers/specs/2026-12-25-editor-hooks-capability-traits-design.md](../specs/2026-12-25-editor-hooks-capability-traits-design.md)

## Global Constraints

- Dependencies: `Cargo.toml` and `Cargo.lock` unchanged (zero new dependencies).
- WASM lab compatibility: `src/core/syntax.rs` untouched; `cargo check --locked --manifest-path explainer/lab/Cargo.toml` must pass.
- Module DAG invariant: `tests/module_graph.rs` must pass with zero cycles and unchanged layer boundaries.
- Exact method preservation: All 44 methods keep identical names, signatures, and default implementations; standalone `BrowserHooks` and `PreferencesHooks` remain untouched.
- Behavior preservation: Zero user-visible changes to editing, menus, completion, prompts, bindings, or browsers.
- Verification baseline: `cargo test --locked -- --test-threads=1`, `cargo test --locked`, `tests/run-rakitzis.sh target/debug/rcrs`, `cargo check --locked --manifest-path explainer/lab/Cargo.toml`, and `rustfmt --edition 2024 --check` must pass.

## Review Focus

- **All 44 methods preserved verbatim without accidental signature/default drift:** Every method from `src/editor/mod.rs` (`PromptHooks` 8, `MenuHooks` 8, `CompletionHooks` 8, `EditingHooks` 7, `BindingHooks` 6, `SessionHooks` 7 = 44) must retain exact types and default bodies (`close_menu` still calling `self.cancel_menu_callback()`, `complete_menu` still wrapping `self.complete`, `poll_menu_results` still wrapping `self.poll_completion`) (pinned in Task 1).
- **`preferences_browser.rs` UFCS and concrete-type method resolution:** `Hooks::chord_timeout` / `Hooks::binding_action` / `Hooks::run_binding` must resolve via `BindingHooks::*`, and concrete `self.edit` calls (`refresh_preferences`, `close_menu`, `cancel_completion`, `menu_frontend`, `active_keymap`) must import the defining capability traits without ambiguity (pinned in Task 1).
- **Blanket `Hooks` supertrait ergonomics:** `Editor::read`, `choose_preference`, `choose_preference_value`, `preview_menu`, and `ReadSession` must accept any type implementing the 6 capability traits without any manual `impl Hooks for T {}` (pinned in Task 1 via `EditSession` and `TestHooks`).
- **True compile-time narrowing in `menu.rs`, `state.rs`, and `actions.rs`:** `CompletionMenu::program_rows` must compile with a host implementing *only* `MenuHooks`, `History::move_to` / `insert_last_word` must compile with a host implementing *only* `EditingHooks`, and `StubHooks` in `actions.rs` must compile without implementing `BindingHooks` or `SessionHooks` (pinned in Task 2).
- **Zero regressions in `tests/editor.rs` PTY suite and `tests/module_graph.rs`:** All 62 PTY tests and 3 DAG tests must pass cleanly (pinned in Tasks 1 & 2).

---

## File Map

- **Create:** `src/editor/hooks.rs` — Six capability traits (`PromptHooks`, `MenuHooks`, `CompletionHooks`, `EditingHooks`, `BindingHooks`, `SessionHooks`) + blanket `pub trait Hooks`.
- **Modify:** `src/editor/mod.rs` — Declare `mod hooks;`, re-export all 7 traits, remove monolithic `pub trait Hooks` definition.
- **Modify:** `src/session.rs` — Split `impl Hooks for EditSession<'_>` into 6 focused capability impl blocks.
- **Modify:** `src/session/preferences_browser.rs` — Import capability traits and update `Hooks::*` UFCS calls to `BindingHooks::*`.
- **Modify:** `tests/editor.rs` — Split `impl Hooks for TestHooks` into `PromptHooks`, `EditingHooks`, `CompletionHooks`, plus empty 1-line `MenuHooks`, `BindingHooks`, `SessionHooks` impls.
- **Modify:** `src/editor/menu.rs` — Narrow `program_rows` to `&mut impl super::MenuHooks` + single-trait unit test.
- **Modify:** `src/editor/state.rs` — Narrow `History::insert_last_word` / `move_to` to `&mut impl EditingHooks` + single-trait unit test.
- **Modify:** `src/editor/actions.rs` — Narrow `submit`, `offer_menu_completion`, `apply_editor_action` bounds and update `StubHooks` to implement only `EditingHooks`, `PromptHooks`, `CompletionHooks`, `MenuHooks`.

---

### Task 1: Create `src/editor/hooks.rs` and migrate `Hooks` implementors

**Files:**
- Create: `src/editor/hooks.rs`
- Modify: `src/editor/mod.rs`
- Modify: `src/session.rs`
- Modify: `src/session/preferences_browser.rs`
- Modify: `src/editor/actions.rs` (only `StubHooks` in `#[cfg(test)]` so Task 1 compiles cleanly)
- Modify: `tests/editor.rs`

**Interfaces:**
- Produces (`rcrs::editor::*`, defined in `src/editor/hooks.rs`):
  - `pub trait PromptHooks` (8 methods; `prompt` required)
  - `pub trait MenuHooks` (8 methods; all defaulted)
  - `pub trait CompletionHooks` (8 methods; all defaulted)
  - `pub trait EditingHooks` (7 methods; `check` required)
  - `pub trait BindingHooks` (6 methods; all defaulted)
  - `pub trait SessionHooks` (7 methods; all defaulted)
  - `pub trait Hooks: PromptHooks + MenuHooks + CompletionHooks + EditingHooks + BindingHooks + SessionHooks {}` + blanket `impl<T: ...> Hooks for T {}`

- [ ] **Step 1: Create `src/editor/hooks.rs` with the 6 capability traits and blanket `Hooks`**

Move all 44 methods from `src/editor/mod.rs:125-318` verbatim into the 6 traits in `src/editor/hooks.rs` following spec §4, plus the blanket `pub trait Hooks`.

- [ ] **Step 2: Re-export all 7 traits in `src/editor/mod.rs` and remove the old trait block**

- Add `mod hooks;` and `pub use hooks::{BindingHooks, CompletionHooks, EditingHooks, Hooks, MenuHooks, PromptHooks, SessionHooks};` in `src/editor/mod.rs`.
- Remove the old `pub trait Hooks { ... }` definition and any now-unused imports (`RefCell`, `Duration`) from `src/editor/mod.rs`.

- [ ] **Step 3: Migrate `EditSession`, `preferences_browser.rs`, `StubHooks`, and `tests/editor.rs`**

- In `src/session.rs`: import `BindingHooks, CompletionHooks, EditingHooks, MenuHooks, PromptHooks, SessionHooks` from `rcrs::editor` (removing `Hooks`), and split `impl Hooks for EditSession<'_>` into 6 focused impl blocks matching spec §4.
- In `src/session/preferences_browser.rs`: import `BindingHooks, CompletionHooks, MenuHooks, SessionHooks` (replacing `Hooks`), and update `Hooks::chord_timeout` / `Hooks::binding_action` / `Hooks::run_binding` to `BindingHooks::*`.
- In `src/editor/actions.rs`: update `StubHooks` to implement the capability traits (Task 2 removes `BindingHooks`/`SessionHooks` once `apply_editor_action` is narrowed).
- In `tests/editor.rs`: split `impl Hooks for TestHooks` into `PromptHooks`, `EditingHooks`, `CompletionHooks`, plus empty 1-line `impl MenuHooks for TestHooks {}`, `impl BindingHooks for TestHooks {}`, `impl SessionHooks for TestHooks {}`.

- [ ] **Step 4: Verify compilation, DAG, formatting, and tests**

Run (clean env):
1. `rustfmt --edition 2024 --check src/editor/hooks.rs src/editor/mod.rs src/editor/actions.rs src/session.rs src/session/preferences_browser.rs tests/editor.rs`
2. `cargo test --locked --lib editor && cargo test --locked --test module_graph && cargo test --locked --test editor -- --test-threads=1`
Expected: `--lib editor` 51/51 PASS, `module_graph` 3/3 PASS, `editor` 62/62 PASS, zero warnings, `rustfmt` clean.

- [ ] **Step 5: Commit**

```bash
git add src/editor/hooks.rs src/editor/mod.rs src/editor/actions.rs src/session.rs src/session/preferences_browser.rs tests/editor.rs
git commit -m "Split editor::Hooks into six capability traits with blanket supertrait"
```

---

### Task 2: Narrow internal editor bounds (`menu.rs`, `state.rs`, `actions.rs`) with single-trait isolation tests & full verification

**Files:**
- Modify: `src/editor/menu.rs`
- Modify: `src/editor/state.rs`
- Modify: `src/editor/actions.rs`

**Interfaces:**
- Consumes (`src/editor/hooks.rs`): `MenuHooks`, `EditingHooks`, `PromptHooks`, `CompletionHooks`
- Produces:
  - `CompletionMenu::program_rows(..., hooks: &mut impl super::MenuHooks, ...)`
  - `History::insert_last_word(..., hooks: &mut impl EditingHooks)`
  - `History::move_to(..., hooks: &mut impl EditingHooks)`
  - `actions::submit(..., hooks: &mut (impl EditingHooks + PromptHooks))`
  - `actions::offer_menu_completion(..., hooks: &impl MenuHooks)`
  - `actions::apply_editor_action(..., hooks: &mut (impl EditingHooks + CompletionHooks + MenuHooks))`

- [ ] **Step 1: Narrow `src/editor/menu.rs` and add single-trait `MenuHooks` unit test**

- Change `CompletionMenu::program_rows`'s `hooks` parameter from `&mut impl super::Hooks` to `&mut impl super::MenuHooks`.
- Add unit test `program_rows_accepts_minimal_menu_hooks_only` in `src/editor/menu.rs` (`mod menu_tests`): define a tiny `struct OnlyMenuHooks` implementing *only* `super::MenuHooks` returning a rendered row vector from `menu_callback`, invoke `menu.program_rows(&state, &mut hooks, (80, 24))`, and assert the rendered span text matches.

- [ ] **Step 2: Narrow `src/editor/state.rs` and add single-trait `EditingHooks` unit test**

- Change `History::insert_last_word` and `History::move_to` from `&mut impl Hooks` to `&mut impl EditingHooks` (updating `use super::{Completion, EditingHooks, Keymap, Mode};`).
- Add unit test `history_navigation_and_last_word_accept_minimal_editing_hooks_only` in `src/editor/state.rs`: define a tiny `struct OnlyEditingHooks` implementing *only* `EditingHooks` with 2 history entries, verify `History::move_to` recalls entries and `History::insert_last_word` inserts the last argument.

- [ ] **Step 3: Narrow `src/editor/actions.rs` and drop `BindingHooks`/`SessionHooks` from `StubHooks`**

- Change `submit` to `hooks: &mut (impl EditingHooks + PromptHooks)`.
- Change `offer_menu_completion` to `hooks: &impl MenuHooks`.
- Change `apply_editor_action` to `hooks: &mut (impl EditingHooks + CompletionHooks + MenuHooks)`.
- Remove `impl BindingHooks for StubHooks {}` and `impl SessionHooks for StubHooks {}` (and unused `Hooks` import) from `src/editor/actions.rs`, proving at compile time that `actions.rs` never depends on bindings or session overlays.

- [ ] **Step 4: Run full verification suite**

Run under clean environment (`/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}"`):
1. `rustfmt --edition 2024 --check src/editor/menu.rs src/editor/state.rs src/editor/actions.rs src/editor/hooks.rs src/editor/mod.rs`
2. `git diff -- src/core/syntax.rs Cargo.toml Cargo.lock` — Expected: empty output.
3. `cargo test --locked --test module_graph` — Expected: 3/3 PASS.
4. `cargo test --locked -- --test-threads=1` — Expected: all PASS (474/474, zero warnings).
5. `cargo test --locked` — Expected: all PASS (474/474).
6. `tests/run-rakitzis.sh target/debug/rcrs` — Expected: `trip complete` (exit 0).
7. `cargo check --locked --manifest-path explainer/lab/Cargo.toml` — Expected: exit 0.

- [ ] **Step 5: Commit**

```bash
git add src/editor/menu.rs src/editor/state.rs src/editor/actions.rs
git commit -m "Narrow internal editor hooks bounds and add single-trait isolation tests"
```
