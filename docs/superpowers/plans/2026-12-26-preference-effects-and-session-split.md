# Preference Effects & Session Controller Split Implementation Plan (M2b)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace bare `bool`/`()` preference results with structured `PreferenceEffects` and `PreferenceError`, eliminate `environment_generation` and the 6 manual before/after snapshots in `EditSession::refresh_preferences`, scope `reconfigure_preferences` and `preferences_browser` to affected domains, and split `src/session/preferences.rs` into four focused submodules.

**Architecture:** Task 1 defines `PreferenceEffects` (8 domain flags with `BitOr`/`BitOrAssign`, `NONE`, `any()`, `resets_editor_overlays()`) and `PreferenceError { message, effects }`, adds `Setting::effects(&self) -> PreferenceEffects`, threads effects through `observe_direct`, `apply_resolved`, `install`, `accept`, `refresh`, `edit`/`edit_many`, and `ensure_entry`, deletes `environment_generation` and the 6 manual snapshots in `src/session.rs`, scopes `EditSession::reconfigure_preferences`, updates `src/session/preferences_browser.rs`, and pins every invariant with unit tests. Task 2 mechanically splits `src/session/preferences.rs` into `src/session/preferences/{mod.rs, schema.rs, cli.rs, tests.rs}` with an acyclic internal dependency direction (`schema ← mod ← cli`).

**Tech Stack:** Rust 2024 edition (`cargo test --locked`, `rustfmt --edition 2024`), existing `rcrs` binary/library crates, zero external crate additions.

**Spec:** `docs/superpowers/specs/2026-12-26-preference-effects-and-session-split-design.md`

## Global Constraints

- Zero new Cargo dependencies (`Cargo.toml` and `Cargo.lock` untouched).
- `src/core/syntax.rs` untouched (`cargo check --locked --manifest-path explainer/lab/Cargo.toml` must pass).
- Zero library module dependency cycles (`tests/module_graph.rs` must pass).
- No changes to `src/config.rs`, saved profile format/versioning, `State` precedence rules, path-first external-editor validation, `plan_bindings` validation, or `src/editor/`.
- No `environment_generation` or manual 6-field snapshot remaining in `src/session.rs` or `src/session/preferences/`.
- Never touch unrelated untracked files in the working tree; stage and commit only explicit task paths.
- Never call `Capture::start_menu` / `fork_single_threaded` inside parallel Cargo unit tests.

## Review Focus

1. **Partial `observe_direct` effects preserved on BOTH failed `refresh` and failed `edit`:** A direct shell change (e.g., `rcrs_keymap=vi` or `rcrs_history_private=1`) occurring immediately before an invalid profile reload (`refresh`) or a failing `edit` (validation failure or stale save conflict) must be returned in `Err(PreferenceError { message, effects })` so `EditSession::refresh_preferences` and `Adapter::edit` never lose observed direct changes once `state.last` updates. *(Pinned in Task 1)*
2. **`history.persistence = true` retry when already `true`:** Explicitly setting/trying `history.persistence` to `Value::Bool(true)` when already `true` must still return `effects.history == true` and set `retry_history` so `reconfigure_preferences` runs `configure_history`. *(Pinned in Task 1)*
3. **Overlay-reset precision (`resets_editor_overlays`):** Changes to `editor.chord-timeout`, `editor.prefix-hints`, `abbreviation.*`, `history.*`, `appearance.theme`, and `navigation.autocd` must return `resets_editor_overlays() == false`; changes to `completion.*`, `editor.keymap`, `menu.route.*`, `picker.provider`, `binding.*`, and `environment.*` must return `resets_editor_overlays() == true`. *(Pinned in Task 1)*
4. **Legacy `rcrs_bindings` mutation and `plan_bindings` replacement setting `effects.bindings = true`:** Both a direct legacy `rcrs_bindings` mutation observed via `keys.sync_legacy(shell)` (comparing `bindings.generation()` before/after) and a `plan_bindings` replacement in `install` must set `effects.bindings = true`. *(Pinned in Task 1)*
5. **No-op `refresh` returning `PreferenceEffects::NONE` and `ensure_entry` forwarding direct effects:** Calling `refresh` with no changes returns `Ok(PreferenceEffects::NONE)`, while calling `ensure_entry` after an unobserved direct shell change returns `(row, effects)` carrying those effects. *(Pinned in Task 1)*

---

### Task 1: Structured `PreferenceEffects` / `PreferenceError` & Scoped Session Reconfiguration

**Files:**
- Modify: `src/session/preferences.rs` (add `PreferenceEffects`, `PreferenceError`, `Setting::effects`; return effects/errors from `observe_direct`, `apply_resolved`, `install`, `accept`, `refresh`, `edit`, `edit_many`, `ensure_entry`; remove `environment_generation`; add unit tests pinning all 5 Review Focus items)
- Modify: `src/session.rs` (update `Session::refresh_preferences`, narrow `EditSession::reconfigure_preferences(&mut self, effects: PreferenceEffects)`, replace the 6 manual snapshots in `EditSession::refresh_preferences`, remove redundant blind `reconfigure_preferences()` at end of `EditSession::browse_preferences`)
- Modify: `src/session/preferences_browser.rs` (forward exact `PreferenceEffects` in `Adapter::{edit, ensure_entry, edit_rc}`, combining `error.effects` with conflict-reload effects on failed `edit`)

**Interfaces:**
- Consumes: existing `Preferences`, `Setting`, `Kind`, `State`, `EditSession`, `preferences_browser::Adapter`.
- Produces:
  - `pub(super) struct PreferenceEffects { pub(super) prompt, keymap, bindings, completion, menus, environment, history, editor: bool }` with `NONE`, `any()`, `resets_editor_overlays()`, `BitOr`, `BitOrAssign`
  - `pub(super) struct PreferenceError { pub(super) message: String, pub(super) effects: PreferenceEffects }` with `Display` and `From<PreferenceError> for String`
  - `Preferences::refresh(...) -> Result<PreferenceEffects, PreferenceError>`
  - `Preferences::edit(...) -> Result<PreferenceEffects, PreferenceError>`
  - `Preferences::ensure_entry(...) -> Result<(PreferenceRow, PreferenceEffects), String>`
  - `EditSession::reconfigure_preferences(&mut self, effects: PreferenceEffects)`

- [ ] **Step 1: Write failing unit tests for `PreferenceEffects` and `PreferenceError` in `src/session/preferences.rs`**

Add unit tests in `src/session/preferences.rs` (`mod tests`) covering all spec requirements and all 5 Review Focus items:
1. `every_setting_declares_non_empty_domain_effects`:
   - Iterates every `Setting` in `SETTINGS` plus dynamic examples (`binding.emacs.ctrl-o`, `abbreviation.ll`, `menu.route.completion`, `environment.CUSTOM`, `environment.MANPATH`), asserts `setting.effects().any()` is `true`, and verifies exact domain flags + `resets_editor_overlays()` for each domain (`appearance.theme` → `prompt` only, `!resets`; `editor.keymap` → `keymap && prompt`, `resets`; `binding.emacs.ctrl-o` → `bindings`, `resets`; `completion.matching` → `completion`, `resets`; `menu.route.completion` & `picker.provider` → `menus`, `resets`; `environment.CUSTOM` & `environment.MANPATH` → `environment`, `resets`; `history.private` → `history`, `!resets`; `editor.chord-timeout`, `editor.prefix-hints`, `abbreviation.ll`, `editor.external-command`, `navigation.autocd` → `editor`, `!resets`).
2. `edits_and_refresh_report_exact_effects_retry_and_partial_errors`:
   - No-op `refresh` returns `Ok(PreferenceEffects::NONE)`.
   - Single-domain edits return exact flags (`completion.matching` → only `completion: true`, `resets_editor_overlays()`; `history.private` → only `history: true`, `!resets_editor_overlays()`; `appearance.theme` → only `prompt: true`, `!resets_editor_overlays()`; `editor.chord-timeout` → only `editor: true`, `!resets_editor_overlays()`).
   - Retrying `PreferenceEdit::Try("history.persistence", Value::Bool(true))` when already `true` returns `effects.history == true` and sets `prefs.take_history_retry() == true`.
   - Editing `binding.emacs.ctrl-o` (via `plan_bindings`) and a direct legacy `rcrs_bindings` mutation (via `keys.sync_legacy` in `observe_direct`) both set `effects.bindings == true`.
   - Direct shell change (`rcrs_keymap=vi`) followed by writing invalid syntax to the profile file causes `refresh` to return `Err(PreferenceError { message, effects })` with `effects.keymap && effects.prompt && effects.resets_editor_overlays()`.
   - Direct shell change (`rcrs_history_private=1`) followed by a failing `edit` (e.g., invalid `editor.chord-timeout` value `"0"` or stale save conflict) causes `edit` to return `Err(PreferenceError { message, effects })` with `effects.history == true`.
   - Direct shell change (`rcrs_keymap=emacs`) followed by `ensure_entry("environment.CUSTOM", ...)` returns `Ok((row, effects))` with `effects.keymap && effects.prompt`.

- [ ] **Step 2: Run targeted tests to verify RED (compile fail on missing `PreferenceEffects` / `PreferenceError`)**

Run:
```bash
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --bin rcrs session::preferences::tests
```
Expected: FAIL to compile because `PreferenceEffects`, `PreferenceError`, and `Setting::effects` do not exist yet.

- [ ] **Step 3: Implement `PreferenceEffects`, `PreferenceError`, `Setting::effects`, and wire `session.rs` and `preferences_browser.rs`**

1. In `src/session/preferences.rs`:
   - Define `PreferenceEffects` (`NONE`, `any()`, `resets_editor_overlays()`, `BitOr`, `BitOrAssign`) and `PreferenceError` (`Display`, `From<PreferenceError> for String`) matching Spec Section 4.1.
   - Implement `Setting::effects(&self) -> PreferenceEffects` matching Spec Section 4.1 verbatim.
   - Remove `environment_generation: u64` field and `Preferences::environment_generation(&self)` method.
   - Update `observe_direct`, `apply_resolved`, `install`, `accept`, `refresh`, `edit`, `edit_many`, and `ensure_entry` per Spec Section 4.1 (checking `bindings.generation()` around `keys.sync_legacy(shell)` in `observe_direct`, setting `effects.bindings = true` when `plan_bindings` returns `Some`, setting `effects.history = true` when `retry_history` is triggered, and preserving `observe_direct` `effects` in `PreferenceError` on any error path in `refresh` and `edit_many`).
   - Update `Fixture::refresh` / `Fixture::edit` and line ~3010 (`error.message.contains(...)`) in existing `mod tests`.
2. In `src/session.rs`:
   - Import `PreferenceEffects` and `PreferenceError` from `self::preferences`.
   - Update `Session::refresh_preferences(&self, shell: &mut Shell, force: bool) -> Result<PreferenceEffects, PreferenceError>`.
   - Narrow `EditSession::reconfigure_preferences(&mut self, effects: PreferenceEffects)` so prompt/appearance/`prompt_host`/`git_branch` run only when `effects.prompt || effects.environment`, and `configure_history` runs only when `effects.history && self.history_active`.
   - Replace the 6 manual before/after snapshots in `EditSession::refresh_preferences` with `effects.resets_editor_overlays()` (calling `reconfigure_preferences` when `effects.any()` on both `Ok` and `Err`).
   - Remove the redundant blind `self.reconfigure_preferences()` at the end of `EditSession::browse_preferences`.
3. In `src/session/preferences_browser.rs`:
   - Update `Adapter::edit`, `Adapter::ensure_entry`, and `Adapter::edit_rc` per Spec Section 4.1 (combining `error.effects` with forced conflict-reload effects on failed `edit`).

- [ ] **Step 4: Run targeted tests, verify zero `environment_generation` / snapshot leftovers, and check formatting**

Run:
```bash
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --bin rcrs session::preferences::tests
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" rustfmt --edition 2024 --check src/session/preferences.rs src/session.rs src/session/preferences_browser.rs
```
Expected: All `session::preferences::tests` pass with zero warnings; `rustfmt --check` exits 0; grep confirms `environment_generation` is gone from `src/`.

- [ ] **Step 5: Commit Task 1**

```bash
/usr/bin/git add -- src/session/preferences.rs src/session.rs src/session/preferences_browser.rs
/usr/bin/git commit -m "Return structured PreferenceEffects and scope session preference reconfiguration" -- src/session/preferences.rs src/session.rs src/session/preferences_browser.rs
```

---

### Task 2: Split `src/session/preferences.rs` into Focused Submodules

**Files:**
- Delete: `src/session/preferences.rs`
- Create: `src/session/preferences/mod.rs` (`PreferenceEffects`, `PreferenceError`, `Baseline`, `Source`, `State`, `Preferences` lifecycle/precedence/transactions/refresh, `pub(super)` re-exports)
- Create: `src/session/preferences/schema.rs` (`Kind`, `Setting`, `SETTINGS`, `LAUNCH_IDS`, dynamic `setting(id)`, value codecs, `launch_rows`/`launch_record`, `impl Setting`, `validate_profile`, completion helpers `preference_ids`/`preference_groups`/`writable_preference_ids`/`argument_choices`)
- Create: `src/session/preferences/cli.rs` (`Preferences::description`, `Preferences::record`, `Preferences::command`)
- Create: `src/session/preferences/tests.rs` (unit tests from `mod tests`)

**Interfaces:**
- Consumes from Task 1: exact `PreferenceEffects`, `PreferenceError`, `Preferences`, and `preference_ids` / `preference_groups` / `writable_preference_ids` / `argument_choices` signatures.
- Produces: identical `crate::session::preferences` interface (`src/session.rs`, `src/session/preferences_browser.rs`, and `src/session/completion_host.rs` require zero changes).

- [ ] **Step 1: Decompose `src/session/preferences.rs` into `src/session/preferences/{mod,schema,cli,tests}.rs`**

Move each cohesive section cleanly into its submodule with `pub(super)` internal visibility and acyclic internal dependencies (`schema ← mod ← cli`), preserving exact behavior:
- `mod.rs`: `mod cli; mod schema; #[cfg(test)] mod tests;`, `pub(super) use self::schema::{argument_choices, preference_groups, preference_ids, writable_preference_ids};`, `PreferenceEffects`, `PreferenceError`, `Baseline`, `Source`, `State`, and `Preferences` controller methods.
- `schema.rs`: `Kind`, `Setting`, `SETTINGS`, `LAUNCH_IDS`, prefixes, `environment_name`, `colon_separated`, `preference_ids`, `preference_groups`, `writable_preference_ids`, `argument_choices`, `setting`, value codecs, `launch_rows`, `launch_record`, `impl Setting`, `validate_profile`.
- `cli.rs`: `impl Preferences` (`description`, `record`, `command`).
- `tests.rs`: all unit tests (including Task 1's `PreferenceEffects` / `PreferenceError` tests).
Remove the old `src/session/preferences.rs`.

- [ ] **Step 2: Run full verification suite, module-graph check, Rakitzis trip, `explainer/lab`, and `rustfmt`**

Run:
```bash
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --bin rcrs session::preferences::tests
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --test module_graph
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked -- --test-threads=1
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" tests/run-rakitzis.sh target/debug/rcrs
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo check --locked --manifest-path explainer/lab/Cargo.toml
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" rustfmt --edition 2024 --check src/session.rs src/session/preferences_browser.rs src/session/preferences/mod.rs src/session/preferences/schema.rs src/session/preferences/cli.rs src/session/preferences/tests.rs
```
Expected: All unit tests, integration tests (serial and parallel), `tests/module_graph.rs` (zero cycles), Rakitzis `trip complete`, `explainer/lab` check, and `rustfmt --check` pass with zero failures and zero compiler warnings.

- [ ] **Step 3: Commit Task 2**

```bash
/usr/bin/git add -- src/session/preferences.rs src/session/preferences/mod.rs src/session/preferences/schema.rs src/session/preferences/cli.rs src/session/preferences/tests.rs
/usr/bin/git commit -m "Split session preferences controller into focused submodules" -- src/session/preferences.rs src/session/preferences/mod.rs src/session/preferences/schema.rs src/session/preferences/cli.rs src/session/preferences/tests.rs
```
