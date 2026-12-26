# Preference Control Descriptors & Editor Browser Split Implementation Plan (M2a)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace hardcoded setting-ID inference in the preferences browser with a typed `PreferenceControl` descriptor on `PreferenceRow` populated from `src/session/preferences.rs`, fix the `completion.trusted-directories` word-list copy bug, and split `src/editor/preferences.rs` into five focused submodules.

**Architecture:** Task 1 introduces `PreferenceControl`, `PreferenceWordKind`, `PreferenceTextKind`, and `PreferencePreview` on `PreferenceRow` (re-exported from `rcrs::editor`), maps every `Setting` (and `launch_rows`) to its authoritative `PreferenceControl` in `src/session/preferences.rs`, and refactors all widget construction, picker dispatch, preview handling, and frame rendering in `src/editor/preferences.rs` to consume `row.control` with zero hardcoded setting-ID checks. Task 2 decomposes `src/editor/preferences.rs` into `src/editor/preferences/{mod.rs, widgets.rs, browser.rs, render.rs, tests.rs}` while preserving all public re-exports and the acyclic library module graph.

**Tech Stack:** Rust 2024 edition (`cargo test --locked`, `rustfmt --edition 2024`), existing `rcrs` library/binary crates, zero external crate additions.

**Spec:** `docs/superpowers/specs/2026-12-25-preference-controls-and-editor-split-design.md`

## Global Constraints

- Zero new Cargo dependencies (`Cargo.toml` and `Cargo.lock` untouched).
- `src/core/syntax.rs` untouched (`cargo check --locked --manifest-path explainer/lab/Cargo.toml` must pass).
- Zero library module dependency cycles (`tests/module_graph.rs` must pass).
- No fallback setting-ID guessing branches left in `src/editor/preferences/` widgets, event handlers, or renderer (dynamic entry wizard `AddEntry` and generic `exact_environment_name` search remain unchanged).
- No changes to saved profile format, preference IDs, `src/config.rs`, or `PreferencesHooks` method signatures.
- Never touch unrelated untracked files in the working tree; stage and commit only explicit task paths.
- Never call `Capture::start_menu` / `fork_single_threaded` inside parallel Cargo unit tests.

## Review Focus

1. **`PreferenceControl::Text` parsing driven by `value_kind` rather than `self.original`:** A `Text { value_kind: Number, .. }` control must reject non-numeric input (`"abc"`) with `"Enter a valid number"` and accept valid numbers (`"42"`) even if `original` is non-numeric; `Text { value_kind: String, .. }` must preserve text verbatim as `Value::String`; `Text { value_kind: Data, .. }` must parse native `rcrs` data literals. *(Pinned in Task 1)*
2. **Choice rows with missing `effective` value and `refresh_choices` preserving `Bool` choices:** `Pending::new` must prepend `row.effective` when absent from `row.choices` so `selected` stays valid; `refresh_choices` must update `Choice` options while keeping `Bool` fixed to `[false, true]`. *(Pinned in Task 1)*
3. **Preview & `Ctrl-T` gating strictly on `PreferencePreview` (never ID prefix):** A synthetic ID (`"custom.route"`) with `PreferencePreview::MenuRoute` must accept `Ctrl-T` and display the preview hint, while an ID literally named `"menu.route.fake"` with `PreferencePreview::None` must not trigger `Command::PreviewMenu` or show the preview hint; `Theme` and `Color` previews must invoke `theme_preview` / `color_preview_samples` strictly from `PreferencePreview`. *(Pinned in Task 1)*
4. **All 4 `PreferenceWordKind` variants, `escaped` flag, and `add_entry` un-inherit from `control`:** `Directories` must render `"Directory 1"` and `"Use passive completion only (no trusted directories)"`, `Environment` with `escaped: true` must enable escape decoding and hint even on a synthetic ID (not `"environment.ifs"`), and `Browser::add_entry` must un-inherit new `PreferenceWordKind::Environment` rows based on `row.control` rather than `row.group`. *(Pinned in Task 1)*
5. **`history.retention` with `path == None` vs. `ReadOnly` launch rows:** Without an active profile, `Preferences::rows` must emit `Text { value_kind: Number, .. }` with `writable: false` and `shared_only: true` for `history.retention` (refused by `open_edit`, displayed as `"Shared only"`), while launch rows emit `PreferenceControl::ReadOnly` with `writable: false` and `shared_only: false` (`"Launch only"`). *(Pinned in Task 1)*

---

### Task 1: Typed `PreferenceControl` Descriptor on `PreferenceRow` & Removal of ID-Guessing

**Files:**
- Modify: `src/editor/preferences.rs` (define `PreferencePreview`, `PreferenceWordKind`, `PreferenceTextKind`, `PreferenceControl`; add `pub control: PreferenceControl` to `PreferenceRow`; replace all hardcoded setting-ID branches in `Pending`, `Browser`, `choice_label`, and `frame`; update existing unit tests and add descriptor-driven synthetic-ID tests)
- Modify: `src/editor/mod.rs` (re-export `PreferenceControl`, `PreferencePreview`, `PreferenceTextKind`, `PreferenceWordKind`)
- Modify: `src/session/preferences.rs` (implement `Setting::control(&self) -> PreferenceControl`, set `control` in `Preferences::row` and `launch_rows`, add schema-to-control parity unit test covering persistent and profile-less sessions)

**Interfaces:**
- Consumes: existing `Setting`, `Kind`, `SETTINGS`, `launch_rows`, `Preferences::row`, `BindingMap`, `PreferencesHooks`.
- Produces:
  - `rcrs::editor::{PreferenceControl, PreferencePreview, PreferenceTextKind, PreferenceWordKind}`
  - `PreferenceRow { ..., pub control: PreferenceControl }`
  - `Setting::control(&self) -> PreferenceControl` in `src/session/preferences.rs`

- [ ] **Step 1: Write failing descriptor-driven unit tests in `src/editor/preferences.rs` and `src/session/preferences.rs`**

1. In `src/editor/preferences.rs` (`mod tests`), add unit tests pinning the spec and all 5 Review Focus items:
   - `synthetic_ids_drive_controls_pickers_previews_and_hints_without_id_matching`:
     - Constructs synthetic IDs (`"custom.route"`, `"menu.route.fake"`, `"custom.theme"`, `"custom.color"`, `"custom.provider"`, `"custom.bind"`, `"custom.abbr"`, `"custom.dirs"`, `"custom.esc"`, `"custom.num"`, `"custom.str"`, `"custom.data"`, `"custom.bool"`).
     - Verifies `"custom.route"` with `PreferenceControl::Choice { preview: PreferencePreview::MenuRoute, picker_context: "picker.preferences.menu", .. }` handles `Event::Ctrl(b't')` → `Command::PreviewMenu` and renders `"Preview"` in `frame`, while `"menu.route.fake"` with `PreferencePreview::None` ignores `Event::Ctrl(b't')` (`Command::None`) and omits `"Preview"`.
     - Verifies `"custom.theme"` (`PreferencePreview::Theme`) calls `theme_preview` without `color_preview_samples`; `"custom.color"` (`PreferencePreview::Color`) calls both `theme_preview` and `color_preview_samples`.
     - Verifies `"custom.provider"` with `empty_label: Some("None (require explicit provider)")` renders that label for `Value::String("")` and passes `"picker.preferences.provider"` to `choose_preference_value`.
     - Verifies `"custom.bind"` with `PreferenceControl::Binding { map: BindingMap::ViNormal }` filters actions to `BindingMap::ViNormal` without parsing `"binding."` from the ID.
     - Verifies `"custom.dirs"` with `PreferenceControl::Words { kind: PreferenceWordKind::Directories, escaped: false }` renders `"Use passive completion only (no trusted directories)"` when inherited and `"Directory 1"` when editing words.
     - Verifies `"custom.esc"` with `PreferenceControl::Words { kind: PreferenceWordKind::Environment, escaped: true }` decodes `\t` and renders the escape hint `"Use \\t, \\n, \\r, \\u0000, or literal characters."`, and that `Browser::add_entry` un-inherits a new `Words { kind: Environment, .. }` row even when `row.group != "environment"`.
     - Verifies `Text { value_kind: Number, hint: Some("ms hint") }` rejects `"abc"` (`"Enter a valid number"`), accepts `"42"` (`Value::Number("42")`), and renders `"ms hint"`; `Text { value_kind: String, .. }` returns `Value::String("42")` verbatim; `Text { value_kind: Data, .. }` parses `rcrs` data; `Bool { hint: Some("bool hint") }` renders `"bool hint"` at `height >= 10` and `refresh_choices` leaves its `[false, true]` choices untouched while updating a `Choice` row's options (and prepending an absent `effective` value).
2. In `src/session/preferences.rs` (`mod tests`), add `every_preference_row_emits_its_expected_control_descriptor`:
   - Inspects `Preferences::rows` with an active profile AND with `path == None` (including dynamic `binding.emacs.ctrl-o`, `abbreviation.ll`, `menu.route.completion`, `environment.CUSTOM`, and `environment.ifs`).
   - Asserts every static setting, dynamic setting, and launch row emits the exact `PreferenceControl` from Spec Section 4.2.
   - Asserts `PreferenceControl::ReadOnly` iff `row.timing == "launch"` (and every `ReadOnly` row has `!row.writable && !row.shared_only`).
   - Asserts that when `path == None`, `history.retention` emits `PreferenceControl::Text { value_kind: PreferenceTextKind::Number, hint: Some("journal entries · later compaction may discard older commands") }` with `!row.writable && row.shared_only`.

- [ ] **Step 2: Run targeted tests to verify they fail (compile fail on missing `PreferenceControl`)**

Run:
```bash
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --lib editor::preferences::tests
```
Expected: FAIL to compile because `PreferenceControl`, `PreferenceWordKind`, `PreferenceTextKind`, `PreferencePreview`, and `PreferenceRow::control` do not exist yet.

- [ ] **Step 3: Implement `PreferenceControl`, wire `src/session/preferences.rs`, and remove all hardcoded setting IDs in `src/editor/preferences.rs`**

1. In `src/editor/preferences.rs`:
   - Define `pub enum PreferencePreview`, `pub enum PreferenceWordKind`, `pub enum PreferenceTextKind`, and `pub enum PreferenceControl` matching Spec Section 4.1 verbatim.
   - Add `pub control: PreferenceControl` to `PreferenceRow` and `control: PreferenceControl` to `Pending` (with small helpers `fn picker_context(&self) -> &'static str`, `fn preview(&self) -> PreferencePreview`, `fn hint(&self) -> Option<&'static str>`).
   - Update `Pending::new`, `Pending::refresh_choices`, `Pending::value`, `Pending::search_choices`, `choice_label`, `Browser::add_entry`, `Browser::toggle`, `Browser::handle`, and `frame` to branch strictly on `PreferenceControl` / `PreferenceWordKind` / `PreferenceTextKind` / `PreferencePreview` with zero hardcoded setting-ID checks.
   - Update existing unit tests in `src/editor/preferences.rs` (`mod tests`) to populate `control` explicitly.
2. In `src/editor/mod.rs`:
   - Re-export `PreferenceControl`, `PreferencePreview`, `PreferenceTextKind`, `PreferenceWordKind` from `preferences`.
3. In `src/session/preferences.rs`:
   - Implement `Setting::control(&self) -> PreferenceControl` matching Spec Section 4.2 verbatim.
   - Populate `control: setting.control()` in `Preferences::row` and `control: PreferenceControl::ReadOnly` in `launch_rows`.

- [ ] **Step 4: Run tests, verify zero hardcoded setting-ID branches remain, and check formatting**

Run:
```bash
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --lib editor::preferences::tests
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --bin rcrs session::preferences::tests
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" rustfmt --edition 2024 --check src/editor/preferences.rs src/editor/mod.rs src/session/preferences.rs
```
Expected: All editor preference tests and session preference tests pass with zero warnings; `rustfmt --check` exits 0; grep over non-test lines of `src/editor/preferences.rs` shows zero hardcoded setting-ID checks (`appearance.`, `editor.`, `history.`, `system.`, `completion.`, `menu.route.`, `picker.provider`, `environment.ifs`, `starts_with("binding.")`, `starts_with("abbreviation.")`, `starts_with("environment.")`).

- [ ] **Step 5: Commit Task 1**

```bash
/usr/bin/git add -- src/editor/preferences.rs src/editor/mod.rs src/session/preferences.rs
/usr/bin/git commit -m "Drive preferences browser from typed PreferenceControl descriptors" -- src/editor/preferences.rs src/editor/mod.rs src/session/preferences.rs
```

---

### Task 2: Split `src/editor/preferences.rs` into Focused Submodules

**Files:**
- Delete: `src/editor/preferences.rs`
- Create: `src/editor/preferences/mod.rs` (public types + `browse_preferences` event loop + module declarations)
- Create: `src/editor/preferences/widgets.rs` (`Pane`, `Scope`, `Field`, `CommandWord`, `WordListInput`, `BindingInput`, `Input`, `Pending`, `record_field`, `flag`, `value_label`, `choice_label`)
- Create: `src/editor/preferences/browser.rs` (`Action`, `Undo`, `AddEntry`, `Overlay`, `Command`, `Browser`, `start_row`, `exact_environment_name`, `move_index`)
- Create: `src/editor/preferences/render.rs` (`Shortcuts`, `frame`, `action_key`, label/category/source/wrap/window helpers)
- Create: `src/editor/preferences/tests.rs` (unit tests from `mod tests`)

**Interfaces:**
- Consumes from Task 1: exact `PreferenceRow`, `PreferenceControl`, `PreferencePreview`, `PreferenceTextKind`, `PreferenceWordKind`, `PreferenceEdit`, `PreferencesHooks`, and `browse_preferences` signatures.
- Produces: identical public `rcrs::editor::preferences` module interface (`src/editor/mod.rs` requires zero changes).

- [ ] **Step 1: Decompose `src/editor/preferences.rs` into `src/editor/preferences/{mod,widgets,browser,render,tests}.rs`**

Move each cohesive group cleanly into its submodule with `pub(super)` internal visibility only:
- `mod.rs`: `mod browser; mod render; mod widgets; #[cfg(test)] mod tests;`, public enums/structs/trait (`PreferencePreview`, `PreferenceWordKind`, `PreferenceTextKind`, `PreferenceControl`, `PreferenceRow`, `PreferenceEdit`, `PreferencesHooks`), and `pub fn browse_preferences`.
- `widgets.rs`: `Pane`, `Scope`, `Field`, `CommandWord`, `WordListInput`, `BindingInput`, `Input`, `Pending`, `record_field`, `flag`, `value_label`, `choice_label`.
- `browser.rs`: `Action`, `Undo`, `AddEntry`, `Overlay`, `Command`, `Browser`, `start_row`, `exact_environment_name`, `move_index`.
- `render.rs`: `Shortcuts`, `frame`, `action_key`, `category_label`, `optional`, `source`, `fit`, `marked`, `window`, word-label functions (`command_word_label`, `prompt_word_label`, `directory_word_label`, `environment_word_label`), `selected_list`, `append_wrapped`.
- `tests.rs`: full unit test suite (including the Task 1 descriptor-driven tests).
Remove the old `src/editor/preferences.rs`.

- [ ] **Step 2: Run full verification suite, module-graph check, Rakitzis trip, `explainer/lab`, and `rustfmt`**

Run:
```bash
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --lib editor::preferences::tests
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --test module_graph
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked -- --test-threads=1
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" tests/run-rakitzis.sh target/debug/rcrs
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo check --locked --manifest-path explainer/lab/Cargo.toml
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" rustfmt --edition 2024 --check src/editor/mod.rs src/editor/preferences/mod.rs src/editor/preferences/widgets.rs src/editor/preferences/browser.rs src/editor/preferences/render.rs src/editor/preferences/tests.rs src/session/preferences.rs
```
Expected: All unit tests, integration tests (serial and parallel), `tests/module_graph.rs` (zero cycles), Rakitzis `trip complete`, `explainer/lab` check, and `rustfmt --check` pass with zero failures and zero compiler warnings.

- [ ] **Step 3: Commit Task 2**

```bash
/usr/bin/git add -- src/editor/preferences.rs src/editor/preferences/mod.rs src/editor/preferences/widgets.rs src/editor/preferences/browser.rs src/editor/preferences/render.rs src/editor/preferences/tests.rs
/usr/bin/git commit -m "Split editor preferences browser into focused submodules" -- src/editor/preferences.rs src/editor/preferences/mod.rs src/editor/preferences/widgets.rs src/editor/preferences/browser.rs src/editor/preferences/render.rs src/editor/preferences/tests.rs
```
