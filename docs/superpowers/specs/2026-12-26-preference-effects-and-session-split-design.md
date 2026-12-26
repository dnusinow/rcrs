# Preference Effects & Session Controller Split Design (M2b)

**Date:** 2026-12-26
**Status:** Draft (pending user approval)
**Scope:** Architecture review finding M2 — second half (structured `PreferenceEffects` for session/browser reconfiguration + decomposing the 4,327-line `src/session/preferences.rs` into focused submodules)
**Depends on:** M2a (`c2f3cde4`) and Slices 1–4 (`587d8568`, `7d3e9555`, `bc8fd600`, `5a10ce7f`, `07417c57`)

---

## 1. Intent & Why

With M2a complete, the editor preferences UI is now cleanly decoupled from setting IDs and split into focused submodules (`src/editor/preferences/{mod,widgets,browser,render,tests}.rs`). The second half of M2 addresses the session side:

1. **Opaque change results force manual state snapshotting and blind full reconfiguration:**
   - Today `Preferences::refresh` returns `Result<bool, String>` and `Preferences::edit` returns `Result<(), String>`.
   - Because callers only learn "something changed" (or nothing at all on `edit`), `EditSession::refresh_preferences` (`src/session.rs:703-741`) manually snapshots **6 pieces of state** before and after refreshing (`completion` modes, active `keymap`, `menus.route_generation()`, `keys.bindings.generation()`, `rcrs_picker_provider`, and a single-use `Preferences::environment_generation()` counter) solely to compute whether editor overlays need to reset.
   - `EditSession::reconfigure_preferences` (`src/session.rs:654-671`) unconditionally rebuilds prompt strings, `home`, `appearance`, `history` configuration, `prompt_host.reset()`, and `git_branch` on every change — and `preferences_browser::Adapter::edit` (`src/session/preferences_browser.rs:76-96`) and `EditSession::browse_preferences` (`src/session.rs:779`) call it unconditionally even after a failed edit or an edit that only touched completion/bindings.
2. **Monolithic 4,327-line controller file:**
   - `src/session/preferences.rs` currently mixes four distinct responsibilities in one file: the declarative setting schema + value codecs + read/validate/apply (~1,440 lines), precedence `State` + transactions + refresh controller (~1,050 lines), `config` CLI parsing & formatting (~440 lines), and inline unit tests (~1,480 lines).

This design replaces the bare `bool`/`()` preference results with a structured `PreferenceEffects` domain struct (plus a shared `PreferenceError` carrying any partial effects observed before a profile reload or edit error), deletes the single-use `environment_generation` counter and all 6 manual before/after snapshots in `EditSession::refresh_preferences`, scopes `EditSession::reconfigure_preferences` and `preferences_browser` to only the domains that changed, and splits `src/session/preferences.rs` into `src/session/preferences/{mod.rs, schema.rs, cli.rs, tests.rs}`.

---

## 2. Goals, Non-Goals, and Anti-Goals

### Goals
1. **Structured `PreferenceEffects` & `PreferenceError`:**
   - Define `PreferenceEffects` covering the 8 preference domains (`prompt`, `keymap`, `bindings`, `completion`, `menus`, `environment`, `history`, `editor`), with `BitOr` / `BitOrAssign`, `NONE`, `any()`, and `resets_editor_overlays()`.
   - Derive each setting's domain effect(s) directly from `Setting::effects(&self) -> PreferenceEffects` in `schema.rs` (so adding a new setting declares its domain once alongside its `Kind` and `PreferenceControl`).
   - Return `Result<PreferenceEffects, PreferenceError>` from **both** `Preferences::refresh` and `Preferences::edit` / `edit_many` so any partial effects mutated by `observe_direct` / `apply_resolved` before a profile reload error or edit failure are never dropped. *(Builder-check call: `edit_many` runs `observe_direct` before validation/save, so using `PreferenceError` on both `refresh` and `edit` guarantees `Adapter::edit` can OR `error.effects` with the conflict-reload effects without losing unobserved direct changes.)*
   - Ensure `plan_bindings` returning `Some(bindings)` sets `effects.bindings = true`, and explicit `history.persistence = true` retry sets `effects.history = true` (even when `history.persistence` was already `true` before retrying a failed journal).
   - Return `(PreferenceRow, PreferenceEffects)` from `Preferences::ensure_entry` (since `ensure_entry` runs `observe_direct`).
2. **Eliminate manual snapshots & scope reconfiguration in `src/session.rs` and `src/session/preferences_browser.rs`:**
   - Delete `Preferences::environment_generation` (its only caller was `EditSession::refresh_preferences`).
   - Replace the 6 manual before/after snapshots in `EditSession::refresh_preferences` with `effects.resets_editor_overlays()`.
   - Update `EditSession::reconfigure_preferences(&mut self, effects: PreferenceEffects)` so prompt/appearance/`prompt_host`/`git_branch` refresh only when `effects.prompt || effects.environment`, and `configure_history` runs only when `effects.history`.
   - Update `preferences_browser::Adapter::{edit, ensure_entry, edit_rc}` to pass the exact returned `PreferenceEffects` to `self.edit.reconfigure_preferences(effects)` (and on `Adapter::edit` error, OR `error.effects` with the forced conflict-reload's effects), removing the redundant blind `self.reconfigure_preferences()` call at the end of `EditSession::browse_preferences`.
3. **Split `src/session/preferences.rs` (4,327 lines) into 4 focused submodules:**
   - `src/session/preferences/mod.rs` — `PreferenceEffects`, `PreferenceError`, `Baseline`, `Source`, `State`, `Preferences` controller/precedence/transactions/refresh, and `pub(super)` re-exports (`preference_ids`, `preference_groups`, `writable_preference_ids`, `argument_choices`).
   - `src/session/preferences/schema.rs` — `Kind`, `Setting`, `SETTINGS`, `LAUNCH_IDS`, dynamic `setting(id)`, value codecs, `launch_rows`/`launch_record`, `impl Setting` (`control`, `effects`, `read`, `effective`, `validate`, `pending`, `apply`, `choices`, `parse_argument`), `validate_profile`.
   - `src/session/preferences/cli.rs` — `Preferences::description`, `Preferences::record`, `Preferences::command` (`config list/show/set/try/apply/follow/reset/refresh/file`).
   - `src/session/preferences/tests.rs` — all 20 existing unit tests + new unit tests verifying `PreferenceEffects` accuracy, `PreferenceError` partial effects on both failed `refresh` and failed `edit`, `retry_history` forcing `effects.history`, `plan_bindings` forcing `effects.bindings`, and `resets_editor_overlays`.

### Non-Goals
- **No per-domain registry adapter traits:** Keep `ThemeManager`, `MenuRegistry`, `Bindings`, and `completion::Registry` as the real state owners and keep `Setting`'s `match self.kind` methods (per M2's explicit advice and Approach 2).
- **No changes to `src/config.rs`, saved profile syntax/versioning, `State` precedence rules, path-first external-editor validation, or `plan_bindings` batch validation.**
- **No changes to `src/editor/` or any `tests/` integration behavior** (all existing 491 tests remain passing, plus new unit tests for `PreferenceEffects`).

### Anti-Goals
- Do **not** drop partial direct-observation effects when a profile reload fails — a broken edit to `rc` on disk must not hide a direct shell variable/binding/route change observed in the same tick.
- Do **not** skip `configure_history` when a user retries `history.persistence = true` after a journal error (where `before == after == Bool(true)`).

---

## 3. Approaches Considered

*(Selected in M2 brainstorming: Approach 2 — split M2 into M2a + M2b.)*

| Approach | Description | Tradeoffs | Decision |
| --- | --- | --- | --- |
| **1. Combined M2a + M2b in one branch** | Do both seams and both file splits together (~7,000 lines moved). | Single merge, but mixes UI contract changes with session lifecycle/transactions in one giant diff. | Rejected |
| **2. Sequential M2a then M2b** | M2a (`PreferenceControl` + `editor/preferences/` split, merged at `c2f3cde4`) followed by **M2b** (`PreferenceEffects` + `session/preferences/` split). | Cleanly isolates session-lifecycle effects and controller modularization with a focused, reviewable diff. | **Selected** |
| **3. M2b + per-domain registry adapter traits** | Also extract trait adapters for Theme/Menu/Binding/Env/History registries. | Premature indirection across `State` precedence and coordinated batch validation (`plan_bindings`, path-first editor validation). | Rejected |

---

## 4. Target Architecture

### 4.1 `PreferenceEffects` & `PreferenceError` (`src/session/preferences/mod.rs`)

```rust
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct PreferenceEffects {
    pub(super) prompt: bool,
    pub(super) keymap: bool,
    pub(super) bindings: bool,
    pub(super) completion: bool,
    pub(super) menus: bool,
    pub(super) environment: bool,
    pub(super) history: bool,
    pub(super) editor: bool,
}

impl PreferenceEffects {
    pub(super) const NONE: Self = Self {
        prompt: false,
        keymap: false,
        bindings: false,
        completion: false,
        menus: false,
        environment: false,
        history: false,
        editor: false,
    };

    pub(super) fn any(self) -> bool {
        self != Self::NONE
    }

    /// Domains whose changes invalidate active completion/menu/binding/keymap overlays.
    pub(super) fn resets_editor_overlays(self) -> bool {
        self.completion || self.keymap || self.menus || self.bindings || self.environment
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct PreferenceError {
    pub(super) message: String,
    pub(super) effects: PreferenceEffects,
}
```
With `BitOr` and `BitOrAssign` on `PreferenceEffects`, and `Display` on `PreferenceError` (printing `self.message`).

#### Authoritative Setting → Domain Mapping (`Setting::effects(&self) -> PreferenceEffects`)
| `Setting::kind` / `Setting::id` | `PreferenceEffects` fields set |
| --- | --- |
| `Kind::Theme`, `Kind::WordList` (`appearance.prompt`), `appearance.glyphs`, `appearance.color`, `system.terminal-integration` | `prompt: true` |
| `editor.keymap` | `keymap: true, prompt: true` *(prompt renders active vi/emacs mode)* |
| `Kind::Binding(_, _)` | `bindings: true` |
| `completion.matching`, `completion.option-prefix`, `Kind::TrustedDirectories` | `completion: true` |
| `Kind::Route(_)`, `Kind::PickerProvider` | `menus: true` |
| `Kind::EnvironmentWords`, `Kind::DelimitedEnvironment` | `environment: true` |
| `history.private`, `Kind::HistoryCapacity`, `Kind::HistoryRetention`, `history.persistence` | `history: true` |
| `Kind::ExternalEditor`, `navigation.autocd`, `Kind::Abbreviation(_)`, `Kind::PositiveInteger` (`editor.chord-timeout`), `editor.prefix-hints` | `editor: true` |

*(Builder-check call: keeping `bindings: true` strictly for `Kind::Binding(_, _)` and placing `editor.chord-timeout`, `editor.prefix-hints`, and `Kind::Abbreviation(_)` under `editor: true` preserves exact 1:1 parity with today's `EditSession::refresh_preferences` overlay-reset conditions, avoiding spurious overlay cancellations when those three settings change.)*

*(Every setting in `SETTINGS` and every dynamic `Kind` sets at least one flag — verified by unit test: `setting.effects().any() == true` for every setting!)*

#### Propagation Through `Preferences`
- `observe_direct(&mut self, ...) -> PreferenceEffects`: accumulates `effects |= setting.effects()` for every state whose `value != state.last`. Also checks `before_bindings != after_bindings` via `self.keys.bindings.borrow().generation()` around `self.keys.sync_legacy(shell)` so even a legacy `rcrs_bindings` mutation affecting a preset/removed binding sets `effects.bindings = true`.
- `apply_resolved(&mut self, ...) -> PreferenceEffects`: accumulates `effects |= preference.effects()` for every state where `state.apply_resolved(...)` returned `true`.
- `install(&mut self, ...) -> Result<PreferenceEffects, String>`: if `self.plan_bindings(&states)?` returns `Some(bindings)`, replaces `*self.keys.bindings.borrow_mut() = bindings` and sets `effects.bindings = true`; ORs in `self.apply_resolved(...)`.
- `accept(&mut self, ...) -> Result<PreferenceEffects, String>`: returns `self.install(...)`.
- `refresh(&mut self, ..., force: bool) -> Result<PreferenceEffects, PreferenceError>`:
  - `let mut effects = self.observe_direct(...);`
  - `effects |= self.apply_resolved(...);`
  - On profile reload `Ok(applied)`: `effects |= applied;`.
  - On profile reload `Err(error)` (when returning error): returns `Err(PreferenceError { message: error, effects })`.
- `edit(&mut self, ..., edit: PreferenceEdit) -> Result<PreferenceEffects, PreferenceError>` & `edit_many(...)`:
  - `let mut effects = self.observe_direct(...);`
  - Any subsequent failure (`validate`, `save_preferences_checked`, `validate_editors`, `install`, etc.) returns `Err(PreferenceError { message, effects })` so `observe_direct` effects are never lost.
  - On `install` success: `effects |= installed;`.
  - If `edits` contains `Set` or `Try` of `"history.persistence"` to `Value::Bool(true)`: sets `self.retry_history = true` AND `effects.history = true`.
- `ensure_entry(&mut self, ...) -> Result<(PreferenceRow, PreferenceEffects), String>`: captures `let effects = self.observe_direct(...);` and returns `(row, effects)`.

#### Consumers in `src/session.rs` & `src/session/preferences_browser.rs`
- `Session::refresh_preferences(&self, shell: &mut Shell, force: bool) -> Result<PreferenceEffects, PreferenceError>`: delegates to `prefs.refresh(...)` or returns `Ok(PreferenceEffects::NONE)` when `self.preferences` is `None`.
- `EditSession::reconfigure_preferences(&mut self, effects: PreferenceEffects)`:
  - When `effects.prompt || effects.environment`: refreshes `context.{primary, continuation, home}`, `self.appearance`, `self.prompt_host.reset()`, and `self.context.git = git_branch(&self.context.cwd)`.
  - When `effects.history && self.history_active`: calls `self.session.configure_history(self.shell, self.history)` (recording `self.preference_notice` on error).
- `EditSession::refresh_preferences(&mut self) -> bool`:
  - Calls `self.session.refresh_preferences(self.shell, false)`.
  - On `Ok(effects)`: calls `if effects.any() { self.reconfigure_preferences(effects); }` and returns `effects.resets_editor_overlays()`.
  - On `Err(error)`: sets `self.preference_notice = Some(format!("config: {}", error.message))`, calls `if error.effects.any() { self.reconfigure_preferences(error.effects); }`, and returns `error.effects.resets_editor_overlays()`.
  - **Note on non-preference `menu define` / direct `bind` in classic mode:** `EditSession::refresh_preferences` is only called during `Editor::read` idle ticks to detect external preference/profile changes; in classic mode (`self.preferences` is `None`), nothing can mutate preferences during `refresh_preferences`, so returning `Ok(PreferenceEffects::NONE)` → `false` is exact.
- `EditSession::browse_preferences(&mut self)`: removes the redundant unconditional `self.reconfigure_preferences()` call after `preferences_browser::browse(self, None)` (every mutation inside `Adapter` already forwards its exact `PreferenceEffects`).
- `preferences_browser::Adapter`:
  - `edit(&mut self, change)`: on `Ok(effects)` calls `if effects.any() { self.edit.reconfigure_preferences(effects); }`; on `Err(error)` starts with `let mut effects = error.effects;`, runs forced conflict-reload `session.refresh_preferences(self.edit.shell, true)`, ORs the reload's effects (whether `Ok` or `Err`), applies `if effects.any() { self.edit.reconfigure_preferences(effects); }`, and returns `Err(error.message)`.
  - `ensure_entry(&mut self, id)`: unpacks `(row, effects)`, calls `if effects.any() { self.edit.reconfigure_preferences(effects); }`, returns `Ok(row)`.
  - `edit_rc(&mut self)`: applies `effects` from `refresh_preferences(self.edit.shell, true)` (on both `Ok` and `Err`), returning `Err(io::Error::other(error.message))` on error.

---

### 4.2 Submodule Layout for `src/session/preferences/`

Replace `src/session/preferences.rs` (4,327 lines) with a directory module `src/session/preferences/`:

| File | Responsibility | Approx. Lines |
| --- | --- | ---: |
| `src/session/preferences/mod.rs` | `PreferenceEffects`, `PreferenceError`, `Baseline`, `Source`, `State`, `Preferences` lifecycle/precedence/transactions/refresh, `pub(super)` re-exports | ~1,100 |
| `src/session/preferences/schema.rs` | `Kind`, `Setting`, `SETTINGS`, `LAUNCH_IDS`, dynamic `setting(id)`, value codecs, `launch_rows`/`launch_record`, `impl Setting` (`control`, `effects`, `read`, `effective`, `validate`, `pending`, `apply`, `choices`, `parse_argument`), `validate_profile` | ~1,480 |
| `src/session/preferences/cli.rs` | `Preferences::description`, `Preferences::record`, `Preferences::command` (`config` subcommands) | ~440 |
| `src/session/preferences/tests.rs` | All 20 existing unit tests + new `PreferenceEffects` / `PreferenceError` unit tests | ~1,560 |

Internal dependency direction: `schema.rs` ← `mod.rs` ← `cli.rs` (strictly acyclic).

---

## 5. Constraints & Invariants

1. **Zero new Cargo dependencies:** `Cargo.toml` and `Cargo.lock` untouched.
2. **Untouched WASM parser seam:** `src/core/syntax.rs` untouched; `cargo check --locked --manifest-path explainer/lab/Cargo.toml` passes.
3. **Zero library module dependency cycles:** `tests/module_graph.rs` passes.
4. **No `environment_generation` or manual 6-field snapshot left in `src/session.rs`:** `EditSession::refresh_preferences` derives overlay resets and reconfiguration strictly from `PreferenceEffects`.
5. **Unit tests for `PreferenceEffects` and `PreferenceError`:**
   - Every static and dynamic setting returns `setting.effects().any() == true` and maps to its exact expected domain flag(s).
   - `Preferences::edit` returns exact single-domain effects (e.g., changing `completion.matching` sets only `completion: true` with `prompt: false, history: false`, `resets_editor_overlays() == true`; changing `history.private` sets only `history: true` with `resets_editor_overlays() == false`; changing `appearance.theme` sets only `prompt: true` with `resets_editor_overlays() == false`; changing `editor.chord-timeout`, `editor.prefix-hints`, or `abbreviation.*` sets `editor: true` with `resets_editor_overlays() == false`).
   - Retrying `history.persistence = true` when already `true` returns `effects.history == true` and sets `retry_history`.
   - `plan_bindings` mutation sets `effects.bindings == true`.
   - `Preferences::refresh` and `Preferences::edit` both return `Err(PreferenceError { message, effects })` preserving partial `effects` observed from direct changes when a concurrent profile edit on disk is invalid or when an edit fails validation/save.
6. **Full verification baseline:** `cargo test --locked -- --test-threads=1`, `cargo test --locked`, `tests/run-rakitzis.sh target/debug/rcrs`, `cargo check --locked --manifest-path explainer/lab/Cargo.toml`, and `rustfmt --edition 2024 --check` all pass with zero warnings.

---

## 6. Left to the Builder

- Exact helper constructors on `PreferenceEffects` (e.g., `const PROMPT`, `const HISTORY`, etc.).
- Task/commit ordering (recommended: Task 1 introduces `PreferenceEffects` & `PreferenceError`, deletes `environment_generation` and the 6 manual snapshots, wires `session.rs` + `preferences_browser.rs`, and adds the unit tests; Task 2 mechanically splits `src/session/preferences.rs` into `src/session/preferences/{mod,schema,cli,tests}.rs`).
