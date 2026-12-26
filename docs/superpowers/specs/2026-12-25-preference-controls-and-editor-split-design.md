# Preference Control Descriptors & Editor Browser Split Design (M2a)

**Date:** 2026-12-25
**Status:** Draft (pending user approval)
**Scope:** Architecture review finding M2 — first half (typed editor-facing control descriptors on `PreferenceRow` + decomposing the 3,064-line `src/editor/preferences.rs` into focused submodules)
**Depends on:** Slices 1–4 (`587d8568`, `7d3e9555`, `bc8fd600`, `5a10ce7f`, `07417c57`)
**Followed by:** M2b (structured `PreferenceEffects` for session/browser reconfiguration + splitting `src/session/preferences.rs`)

---

## 1. Intent & Why

Today, the session's preference controller (`src/session/preferences.rs`) owns the authoritative schema (`Setting`, `Kind`, `SETTINGS`, and dynamic ID resolution), yet sends settings to the terminal UI (`src/editor/preferences.rs`) as a flat `PreferenceRow` containing only an ID string, values, and raw choices.

Because `PreferenceRow` does not describe *which editor control* a setting requires, `src/editor/preferences.rs` (~3,064 lines in one file) hardcodes ~15 checks against setting ID strings across widget construction, picker dispatch, key handling, choice labeling, and rendering:

- `Pending::new` inspects `row.id.starts_with("binding.")`, `row.id.starts_with("abbreviation.")`, `matches!(row.id, "appearance.prompt" | "editor.external-command" | "completion.trusted-directories") || row.id.starts_with("environment.")`, and `row.id == "environment.ifs"`.
- `Pending::picker_context` branches on `"appearance.theme"`, `"menu.route."`, and `"picker.provider"`.
- `Pending::search_choices` re-parses `BindingMap` out of `self.id.strip_prefix("binding.")`.
- Event handling and rendering check `pending.id.starts_with("menu.route.")` for `Ctrl-T` menu preview, `matches!(pending.id, "appearance.theme" | "appearance.glyphs" | "appearance.color")` for theme/color previews, `"picker.provider"` for empty-string choice labeling, and five setting IDs for inline help hints.
- As a direct consequence of that ID guessing, `completion.trusted-directories` currently falls into the `appearance.prompt` `else` branch in the word-list renderer, displaying `"Use dialect default prompt strings"` when inherited and `"Primary"` / `"Continuation"` as directory labels.

This slice makes the editor preferences browser purely descriptor-driven by attaching a typed `PreferenceControl` to `PreferenceRow` (populated directly from `Setting` in `src/session/preferences.rs`), fixes the `completion.trusted-directories` word-list copy bug, and splits `src/editor/preferences.rs` into cohesive submodules (`mod.rs`, `widgets.rs`, `browser.rs`, `render.rs`, `tests.rs`) so each concern has a single clear owner.

---

## 2. Goals, Non-Goals, and Anti-Goals

### Goals
1. **Typed editor-facing control descriptor on `PreferenceRow`:**
   - Add `pub control: PreferenceControl` to `PreferenceRow` (exported from `rcrs::editor` alongside `PreferenceControl`, `PreferenceWordKind`, `PreferenceTextKind`, and `PreferencePreview`).
   - Drive widget creation (`Pending::new`), `BindingMap` action-picker filtering (`Pending::search_choices`), value picker context (`picker_context`), preview eligibility (`Theme`, `Color`, `MenuRoute`), choice empty-string labeling, word-list labels/escape syntax/inherit-vs-unset copy, text parsing (`Number` / `String` / `Data`), and inline editor hints purely from `row.control`.
   - Remove **all** hardcoded setting-ID branches from widget/edit/render logic in `src/editor/preferences/`. (The dynamic-entry creation wizard `AddEntry` for `"bindings"` / `"abbreviations"` / `"environment"` and generic `exact_environment_name` search remain generic category/search behavior.)
2. **Authoritative mapping in `src/session/preferences.rs`:**
   - Produce `PreferenceControl` directly from `Setting` (and `PreferenceControl::ReadOnly` in `launch_rows`), keeping every setting's control, picker context, preview mode, and inline hint co-located with its schema definition.
3. **Fix `completion.trusted-directories` word-list UX bug:**
   - Give `Kind::TrustedDirectories` its own `PreferenceWordKind::Directories` variant so its editor displays `"Directory N"` labels and `"Use passive completion only (no trusted directories)"` when inherited instead of `"Primary"` / `"Continuation"` / `"Use dialect default prompt strings"`.
4. **Split `src/editor/preferences.rs` (3,064 lines) into focused submodules:**
   - `src/editor/preferences/mod.rs` — public contract (`PreferenceRow`, `PreferenceControl`, `PreferenceWordKind`, `PreferenceTextKind`, `PreferencePreview`, `PreferenceEdit`, `PreferencesHooks`) and `browse_preferences` event loop.
   - `src/editor/preferences/widgets.rs` — input widgets & pending edit state (`Pane`, `Scope`, `Field`, `CommandWord`, `WordListInput`, `BindingInput`, `Input`, `Pending`).
   - `src/editor/preferences/browser.rs` — browser state machine & event handling (`Action`, `Undo`, `AddEntry`, `Overlay`, `Command`, `Browser`, `start_row`, `exact_environment_name`, `move_index`).
   - `src/editor/preferences/render.rs` — formatting & frame rendering (`Shortcuts`, `frame`, label/wrap/window helpers, `action_key`).
   - `src/editor/preferences/tests.rs` — existing unit tests updated for `PreferenceControl` plus new descriptor-driven tests (e.g., arbitrary/synthetic setting IDs driving every control variant, picker context, preview mode, hint, and `Directories` copy without relying on ID prefixes).

### Non-Goals
- **No `PreferenceEffects` or `src/session/preferences.rs` split in this slice:** Those are M2b, cleanly separated so UI-contract changes and session-lifecycle changes each get a focused diff and review.
- **No changes to saved profile format, preference IDs, `src/config.rs`, or `PreferencesHooks` method signatures.**
- **No changes to `src/session/preferences_browser.rs`** (its `PreferencesHooks` implementation does not construct `PreferenceRow`s directly).

### Anti-Goals
- Do **not** leave fallback ID-guessing branches inside `src/editor/preferences/` "just in case" — the whole point of M2a is that `PreferenceControl` is the single source of truth for edit controls.
- Do **not** couple `rcrs::editor` to `src/session/preferences.rs` or any session-specific types (preserve the acyclic library DAG enforced by `tests/module_graph.rs`).

---

## 3. Approaches Considered

| Approach | Description | Tradeoffs | Decision |
| --- | --- | --- | --- |
| **1. Both M2 seams + both file splits in one branch** | Do `PreferenceControl`, `PreferenceEffects`, `editor/preferences/` split, and `session/preferences/` split together. | ~7,000 lines moved/refactored in one branch; mixes UI contract changes with session reconfiguration/transactions, making whole-branch review and regression isolation much harder. | Rejected |
| **2. Two sequential slices: M2a then M2b** | **M2a:** `PreferenceControl` descriptor on `PreferenceRow` + split `src/editor/preferences.rs` into 5 focused submodules. **M2b:** `PreferenceEffects` + split `src/session/preferences.rs`. | Two clean merge cycles; each diff has a single architectural focus and half the review footprint while delivering both seams and both file splits cleanly. | **Selected** |
| **3. Approach 1/2 + per-domain registry adapter traits** | Also refactor `Setting`'s `match self.kind` into per-domain adapter traits (`ThemeAdapter`, `BindingAdapter`, etc.). | Premature abstraction across `State` precedence and coordinated batch validation (`plan_bindings`, path-first editor validation); explicitly cautioned against in `01-modularity.md`. | Rejected |

---

## 4. Target Architecture

### 4.1 Typed Control Descriptor (`src/editor/preferences/mod.rs`, re-exported from `src/editor/mod.rs`)

```rust
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreferencePreview {
    None,
    Theme,
    Color,
    MenuRoute,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreferenceWordKind {
    Prompt,
    Command,
    Directories,
    Environment,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreferenceTextKind {
    Number,
    String,
    Data,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreferenceControl {
    ReadOnly,
    Bool {
        hint: Option<&'static str>,
    },
    Choice {
        picker_context: &'static str,
        empty_label: Option<&'static str>,
        preview: PreferencePreview,
        hint: Option<&'static str>,
    },
    Text {
        value_kind: PreferenceTextKind,
        hint: Option<&'static str>,
    },
    Words {
        kind: PreferenceWordKind,
        escaped: bool,
    },
    Binding {
        map: BindingMap,
    },
    Abbreviation,
}
```

Add `pub control: PreferenceControl` to `PreferenceRow`. Re-export `PreferenceControl`, `PreferencePreview`, `PreferenceTextKind`, and `PreferenceWordKind` from `src/editor/mod.rs` alongside `PreferenceRow`, `PreferenceEdit`, `PreferencesHooks`, and `browse_preferences`.

#### Behavior Driven by `PreferenceControl` (Zero Hardcoded Setting IDs in Editor)
- **`Pending::new(row, scope)`:**
  - `PreferenceControl::Binding { .. }` → `Input::Binding(binding)` (inherit when `local.or(saved) == Some(&flag("inherit"))`).
  - `PreferenceControl::Abbreviation` → `Input::Abbreviation { expansion, remove }`.
  - `PreferenceControl::Words { escaped, .. }` → `Input::Words { list: WordListInput::new(Some(value), escaped), inherit }`.
  - `PreferenceControl::Bool { .. }` → `Input::Choices { values: vec![Value::Bool(false), Value::Bool(true)], selected, query: None }`.
  - `PreferenceControl::Choice { .. }` → `Input::Choices { values, selected, query: None }` (ensuring `row.effective` is present in `values`).
  - `PreferenceControl::Text { .. }` | `PreferenceControl::ReadOnly` → `Input::Text(Field::new(text))` (`ReadOnly` rows have `writable: false` so `open_edit` never opens them, and fallback to `Input::Text` keeps `Pending::new` total without panicking).
  - `Pending` stores `control: PreferenceControl` copied from `row.control`.
- **`Pending::picker_context()`:**
  - `PreferenceControl::Choice { picker_context, .. }` → `picker_context`
  - `PreferenceControl::Bool { .. }` → `"picker.preferences.enum"` (matches existing `history.private` programmable value picker test!)
  - `PreferenceControl::Binding { .. }` → `"picker.preferences.binding-action"`
  - Other variants → `"picker.preferences.enum"`
- **`Pending::search_choices()`:**
  - For `Input::Binding(binding)`: reads `map` directly from `PreferenceControl::Binding { map }` instead of parsing `self.id.strip_prefix("binding.")`.
  - For `Input::Choices { .. }`: formats labels via `choice_label(self.control, value)`, which uses `empty_label` when `PreferenceControl::Choice { empty_label: Some(label), .. }` and `value == Value::String("")`.
- **`Pending::value()`:**
  - For `Input::Text(field)`: parses according to `value_kind` on `PreferenceControl::Text { value_kind, .. }` (`String` → `Value::String`, `Number` → JSON number validation, `Data` → `data::parse("rcrs", ...)`).
- **`Pending::refresh_choices(row)`:**
  - Early-returns on `PreferenceControl::Bool { .. }` instead of `matches!(self.original, Value::Bool(_))`.
- **`Browser::add_entry`:**
  - Un-inherits new environment entries when `matches!(row.control, PreferenceControl::Words { kind: PreferenceWordKind::Environment, .. })` instead of `row.group == "environment"`.
- **`Browser::toggle`:**
  - Checks `matches!(row.control, PreferenceControl::Bool { .. })` alongside `let Value::Bool(value) = row.effective`.
- **`Browser::handle` (`Overlay::Edit`):**
  - `Ctrl-T` triggers `Command::PreviewMenu` when `pending.preview() == PreferencePreview::MenuRoute` instead of `pending.id.starts_with("menu.route.")`.
- **`render::frame` (`Overlay::Edit`):**
  - Menu preview shortcut hint shown when `pending.preview() == PreferencePreview::MenuRoute`.
  - `Input::Words { list, inherit }`: driven by `PreferenceWordKind`:
    - `Prompt`: inherit line `"Use dialect default prompt strings"`, labels `"Primary"` / `"Continuation"` / `"Word N"`, toggle `"Inherit"`.
    - `Command`: inherit line `"Use EDITOR or vi"`, labels `"Command"` / `"Arg N"`, toggle `"Inherit"`.
    - `Directories`: inherit line `"Use passive completion only (no trusted directories)"`, labels `"Directory N"`, toggle `"Inherit"`.
    - `Environment`: inherit line `"Unset this variable"`, labels `"Word N"`, toggle `"Unset"`.
  - `Input::Text` / `Input::Choices`: renders `pending.hint()` (for `Input::Choices`, gated on `height >= 10` as today) instead of checking 5 hardcoded IDs.
  - Theme & color previews in `Input::Choices`:
    - `PreferencePreview::Theme` → calls `hooks.theme_preview(&pending.id, &value, viewport)`.
    - `PreferencePreview::Color` → calls `hooks.theme_preview(&pending.id, &value, viewport)` and `hooks.color_preview_samples(&value)`.

---

### 4.2 Authoritative Control Mapping in `src/session/preferences.rs`

Add `fn control(&self) -> PreferenceControl` on `Setting<'_>`:
| `Setting::kind` / `Setting::id` | `PreferenceControl` |
| --- | --- |
| `Kind::Theme` | `Choice { picker_context: "picker.preferences.theme", empty_label: None, preview: Theme, hint: None }` |
| `Kind::Route(_)` | `Choice { picker_context: "picker.preferences.menu", empty_label: None, preview: MenuRoute, hint: None }` |
| `Kind::PickerProvider` | `Choice { picker_context: "picker.preferences.provider", empty_label: Some("None (require explicit provider)"), preview: None, hint: None }` |
| `Kind::Enum(_)` (`appearance.glyphs`) | `Choice { picker_context: "picker.preferences.enum", empty_label: None, preview: Theme, hint: None }` |
| `Kind::Enum(_)` (`appearance.color`) | `Choice { picker_context: "picker.preferences.enum", empty_label: None, preview: Color, hint: None }` |
| `Kind::Enum(_)` (`system.terminal-integration`) | `Choice { picker_context: "picker.preferences.enum", empty_label: None, preview: None, hint: Some("Changes take effect at the next prompt boundary.") }` |
| `Kind::Enum(_)` (other enums) | `Choice { picker_context: "picker.preferences.enum", empty_label: None, preview: None, hint: None }` |
| `Kind::Bool` (`history.persistence`) | `Bool { hint: Some("Off keeps commands in this terminal's memory.") }` |
| `Kind::Bool` (other bools) | `Bool { hint: None }` |
| `Kind::PositiveInteger` | `Text { value_kind: Number, hint: Some("milliseconds · positive integer") }` |
| `Kind::HistoryCapacity` | `Text { value_kind: Number, hint: Some("commands · 0 clears the local window and stops recording") }` |
| `Kind::HistoryRetention` | `Text { value_kind: Number, hint: Some("journal entries · later compaction may discard older commands") }` |
| `Kind::WordList` | `Words { kind: Prompt, escaped: false }` |
| `Kind::ExternalEditor` | `Words { kind: Command, escaped: false }` |
| `Kind::TrustedDirectories` | `Words { kind: Directories, escaped: false }` |
| `Kind::EnvironmentWords` | `Words { kind: Environment, escaped: self.id == "environment.ifs" }` |
| `Kind::DelimitedEnvironment` | `Words { kind: Environment, escaped: false }` |
| `Kind::Binding(map, _)` | `Binding { map }` |
| `Kind::Abbreviation(_)` | `Abbreviation` |
| `launch_rows` | `PreferenceControl::ReadOnly` |

*(Note: `Setting` in `src/session/preferences.rs` can carry `preview: PreferencePreview` and `hint: Option<&'static str>` fields directly on the static `SETTINGS` entries — or derive them in `Setting::control(&self)` — keeping each setting's editor presentation right alongside its `label` and `description`.)*

---

### 4.3 Submodule Layout for `src/editor/preferences/`

Replace `src/editor/preferences.rs` (3,064 lines) with a directory module `src/editor/preferences/`:

| File | Responsibility | Approx. Lines |
| --- | --- | ---: |
| `src/editor/preferences/mod.rs` | Public types (`PreferenceRow`, `PreferenceControl`, `PreferencePreview`, `PreferenceWordKind`, `PreferenceTextKind`, `PreferenceEdit`, `PreferencesHooks`) + `browse_preferences` entry loop | ~260 |
| `src/editor/preferences/widgets.rs` | `Pane`, `Scope`, `Field`, `CommandWord`, `WordListInput`, `BindingInput`, `Input`, `Pending`, `record_field`, `flag`, `choice_label`, `value_label` | ~700 |
| `src/editor/preferences/browser.rs` | `Action`, `Undo`, `AddEntry`, `Overlay`, `Command`, `Browser`, `start_row`, `exact_environment_name`, `move_index` | ~880 |
| `src/editor/preferences/render.rs` | `Shortcuts`, `frame`, `action_key`, word/category/source/wrap/window layout helpers | ~820 |
| `src/editor/preferences/tests.rs` | All existing unit tests + new descriptor-driven control tests (using synthetic IDs to prove zero ID-guessing) | ~580 |

---

## 5. Constraints & Invariants

1. **Zero new Cargo dependencies:** `Cargo.toml` and `Cargo.lock` untouched.
2. **Untouched WASM parser seam:** `src/core/syntax.rs` untouched; `cargo check --locked --manifest-path explainer/lab/Cargo.toml` passes.
3. **Zero library module dependency cycles:** `tests/module_graph.rs` passes with zero cycles and unchanged layer boundaries.
4. **Zero hardcoded setting IDs in `src/editor/preferences/` widgets/rendering:** Proven by unit tests that construct synthetic setting IDs (e.g., `"custom.setting"`, `"custom.dir"`, `"custom.bind"`, `"custom.route"`) with each `PreferenceControl` variant and verify widget type, `BindingMap` action filtering, picker context, `Ctrl-T` menu preview, theme/color preview callbacks, empty-choice labeling, word-list labels/inherit copy/escaping, and inline hints all work purely from `PreferenceControl`.
5. **Session-to-editor schema parity test:** Verify in `src/session/preferences.rs` unit tests that every row produced by `Preferences::rows` (including static settings, launch rows, dynamic bindings, abbreviations, routes, and `environment.ifs`) emits the exact expected `PreferenceControl`, with `PreferenceControl::ReadOnly` iff `row.timing == "launch"` (and every `ReadOnly` row having `writable == false`). *(Builder-check call: `history.retention` always emits its schema control `Text { value_kind: Number, .. }` even when `self.path.is_none()`, keeping `PreferenceControl` purely schema-driven while `row.writable` / `row.shared_only` continue to gate runtime editability.)*
6. **Full verification baseline:** `cargo test --locked -- --test-threads=1`, `cargo test --locked`, `tests/run-rakitzis.sh target/debug/rcrs`, `cargo check --locked --manifest-path explainer/lab/Cargo.toml`, and `rustfmt --edition 2024 --check` all pass with zero warnings.

---

## 6. Left to the Builder

- Whether `Setting` in `src/session/preferences.rs` stores `preview` / `hint` as fields on `Setting<'a>` or computes them inside `Setting::control(&self)`.
- Exact placement of small shared helpers (`value_label`, `choice_label`, `move_index`) across `widgets.rs`, `browser.rs`, and `render.rs`.
- Task/commit ordering (recommended: Task 1 introduces `PreferenceControl` + wires `session/preferences.rs` and `editor/preferences.rs` with descriptor-driven tests; Task 2 splits `src/editor/preferences.rs` into `src/editor/preferences/{mod,widgets,browser,render,tests}.rs`).
