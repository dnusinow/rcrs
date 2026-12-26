# Session & Editor Loop Modularity Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Decompose `EditSession` in `src/session.rs` and `Editor::read_with_menu` + editing state/actions in `src/editor/mod.rs` into small, single-owner internal modules with PTY-free unit tests while preserving the single synchronous event loop, `pub trait Hooks`, and all existing behavior.

**Architecture:** Extract four per-prompt lifecycle controllers under `src/session/` (`prompt_host.rs`, `menu_host.rs`, `completion_host.rs`, `help_host.rs`) so `EditSession` becomes a thin `Hooks` coordinator, and split `src/editor/mod.rs` into pure buffer/history/search state (`state.rs`), action/submission/editing transitions (`actions.rs`), and a phase-structured `ReadSession` loop driver (`read_loop.rs`) with one centralized `run_outside_terminal` helper.

**Tech Stack:** Rust (edition 2024), zero new dependencies, Cargo unit & PTY integration tests, `explainer/lab` WASM parser check.

**Spec:** [docs/superpowers/specs/2026-12-25-session-editor-loops-design.md](../specs/2026-12-25-session-editor-loops-design.md)

## Global Constraints

- Dependencies: `Cargo.toml` and `Cargo.lock` unchanged (zero new normal or dev dependencies).
- WASM lab compatibility: `src/core/syntax.rs` completely untouched; `cargo check --locked --manifest-path explainer/lab/Cargo.toml` must pass.
- Module DAG invariant: `tests/module_graph.rs` must pass with zero cycles and unchanged layer boundaries (`editor` remains Layer 6 with zero incoming internal edges).
- Public API stability: `pub trait Hooks` and all `rcrs::editor::*` public types, signatures, and re-exports remain completely unchanged; `src/session/preferences_browser.rs` and `tests/editor.rs` continue compiling unmodified.
- Execution model: Preserve the single synchronous interactive event loop (no async runtime, background threads, or actor channels) and Slice 1's single-threaded `fork()` contract.
- Behavior preservation: Zero user-visible changes to editing, keybindings, chords, 5 ms polling, programmable menus, pickers, multiline submission, history search, OSC 133 semantic prompts, or error formatting.
- Verification baseline: `cargo test --locked -- --test-threads=1`, `cargo test --locked`, `tests/run-rakitzis.sh target/debug/rcrs`, `cargo check --locked --manifest-path explainer/lab/Cargo.toml`, and `rustfmt --edition 2024 --check` must pass.

## Review Focus

- **Prompt `reset` vs. `clear_captures` lifecycle distinction:** `PromptHost::reset` (used on `cd`, `reconfigure_preferences`, and `run_binding`) must clear `captures`, `results`, AND reset `program`, whereas `PromptHost::clear_captures` (used on `prompt_open`) must keep `program` intact (pinned in Task 1).
- **Menu callback `cancel` vs. `close`, 1 MiB snapshot limit, and unknown functions:** `MenuHost::cancel` must drop only the in-flight callback while preserving pinned `MenuFunctions`, `MenuHost::close` must drop both, and snapshots exceeding 1 MiB (`rcrs`-encoded) or unknown function names must return `Some(Err(...))` without launching a capture (pinned in Task 2).
- **`picker_binding` function shadowing & `config` preference completions:** Shadowing `editor` (or `builtin`) with a shell function must suppress `picker_binding`, and `config browse`/`show` vs. `config set`/`try`/`follow`/`reset` must expose read-only/group IDs only on the appropriate operations (pinned in Task 3).
- **Trailing backslash submission & `Cancel` overlay precedence:** `actions::submit` must append `\n` for trailing `\` and `\\\n` before calling `hooks.check`, and `EditorAction::Cancel` must dismiss `search` first, then `menu`, and only emit `ActionEffect::Interrupted` when neither overlay is open (pinned in Task 5).
- **Terminal suspension (`leave`/`resume`) and `kill_ring` restoration:** `ReadSession::run_outside_terminal` must unlock stderr across host callbacks and skip `terminal.resume` when `run_binding` returns `exited == true`, and `ReadSession`'s `Drop` impl must always restore `editor.kill_ring` without losing cuts (pinned in Task 6 + `tests/editor.rs`).

---

## File Map

- **Create:** `src/session/prompt_host.rs` — `PromptHost` (captures, results, `Evaluation` program, `reset`, `clear_captures`, `render_slot`, `prompt`, `redraw_primary`) + `preview_theme` + unit tests.
- **Create:** `src/session/menu_host.rs` — `MenuHost` (pinned `MenuFunctions`, in-flight `MenuCallback`, `open`, `close`, `callback`, `is_pending`, `cancel`, `run_foreground`, `cwd_value`) + unit tests.
- **Create:** `src/session/completion_host.rs` — `CompletionHost` (`picker_capture`, `complete_menu`, `preference_completions`, `start_picker`, `poll`, `cancel`, `picker_binding`) + unit tests.
- **Create:** `src/session/help_host.rs` — `help_at_cursor` (draft analysis, catalog/local page lookup, draft function annotations, `man` fallback).
- **Modify:** `src/session.rs` — Declare the four new `session/*_host` submodules; delegate `EditSession`'s `Hooks` implementations and `preview_theme` call to them.
- **Create:** `src/editor/state.rs` — Pure terminal-free `State`, `Snapshot`, `YankCycle`, `is_word`, `History`, `HistoryWord`, `Search` + unit tests.
- **Create:** `src/editor/actions.rs` — `ActionEffect`, `apply_editor_action`, `submit`, `probe_key`, `enter_vi_normal`, `offer_menu_completion`, `offer_completion`, `accept_suggestion`, `suggestion_word`, `insert_mode`, `vi` + unit tests.
- **Create:** `src/editor/read_loop.rs` — `ReadSession<'a, H: Hooks>` with focused phase methods, `run_outside_terminal`, and `Drop` kill-ring restoration.
- **Modify:** `src/editor/mod.rs` — Declare `state`, `actions`, `read_loop`; re-export `pub use state::State;`; delegate `Editor::read_with_menu` to `read_loop::ReadSession`.

---

### Task 1: Extract `src/session/prompt_host.rs`

**Files:**
- Create: `src/session/prompt_host.rs`
- Modify: `src/session.rs`

**Interfaces:**
- Consumes (`src/session/prompt_program.rs`, `src/session/capture.rs`): `Appearance`, `Evaluation`, `Input as PromptInput`, `Capture`
- Produces (`src/session/prompt_host.rs`):
  - `#[derive(Default)] pub(super) struct PromptHost`
  - `pub(super) fn reset(&mut self)`
  - `pub(super) fn clear_captures(&mut self)`
  - `pub(super) fn render_slot(&mut self, shell: &mut Shell, theme: &Theme, slot: Slot, context: &PromptContext, status_words: &[OsString], appearance: Appearance) -> String`
  - `pub(super) fn prompt(&mut self, shell: &mut Shell, theme: &Theme, continuation: bool, context: &PromptContext, status_words: &[OsString], appearance: Appearance, viewport: (usize, usize)) -> Prompt`
  - `pub(super) fn redraw_primary(&mut self, shell: &mut Shell, theme: &Theme, context: &PromptContext, status_words: &[OsString], appearance: Appearance) -> Option<(String, String)>`
  - `pub(super) fn preview_theme(shell: &mut Shell, name: &str, theme: &Theme, duration: Option<Duration>, color: ColorCapability, no_color: bool) -> i32`

- [ ] **Step 1: Create `src/session/prompt_host.rs` with `PromptHost`, `preview_theme`, and unit tests**

Move the prompt capture/program state (`captures`, `results`, `program`), `render` (as `render_slot`), `prompt`, `redraw_primary`, and `preview_theme` from `src/session.rs` into `src/session/prompt_host.rs` (sharing `super::prompt_context` and `super::configured_editor_mode` via `pub(super)` helpers in `src/session.rs` or moving those tiny helpers alongside if only used by prompts).

Include `#[cfg(test)] mod tests` in `src/session/prompt_host.rs` with three unit tests:
1. `reset_clears_captures_results_and_program`: populates `results` and sets `program.result = Some(PromptResult::default())`, calls `host.reset()`, asserts `results.is_empty()` and `program.result.is_none()`.
2. `clear_captures_preserves_program_state`: populates `results` and sets `program.result = Some(PromptResult::default())`, calls `host.clear_captures()`, asserts `results.is_empty()` and `program.result.is_some()`.
3. `redraw_primary_requires_structured_data_and_prompt_function`: verifies `redraw_primary` returns `None` when `shell.structured_data()` is false or when the active theme has no prompt function, and returns `Some(...)` when both are present.

- [ ] **Step 2: Wire `PromptHost` into `src/session.rs`**

- Declare `mod prompt_host;` and `use self::prompt_host::PromptHost;` in `src/session.rs`.
- Replace `captures`, `results`, and `program` fields on `EditSession` with `prompt_host: PromptHost`.
- Update `EditSession::refresh_directory`, `EditSession::reconfigure_preferences`, and `EditSession::run_binding` to call `self.prompt_host.reset()` (matching prior behavior: note `refresh_directory` previously called `self.prompt_open(false)` + `self.program = Evaluation::default()`, which is identical to `self.prompt_host.reset()`).
- Delegate `Hooks::prompt_open`, `Hooks::redraw_primary`, and `Hooks::prompt` to `self.prompt_host`.
- Update `Session::new`'s `theme preview` handler to call `prompt_host::preview_theme(...)`.

- [ ] **Step 3: Verify tests and formatting**

Run (clean env):
1. `rustfmt --edition 2024 --check src/session/prompt_host.rs src/session.rs`
2. `cargo test --locked --bin rcrs prompt_host`
3. `cargo test --locked --test themes && cargo test --locked --test prompt_ports -- --test-threads=1 && cargo test --locked --test editor -- --test-threads=1`
Expected: `prompt_host` 3/3 PASS, `themes` 13/13 PASS, `prompt_ports` 2/2 PASS, `editor` 62/62 PASS, `rustfmt` clean.

- [ ] **Step 4: Commit**

```bash
git add src/session/prompt_host.rs src/session.rs
git commit -m "Extract session PromptHost for prompt captures and program lifecycle"
```

---

### Task 2: Extract `src/session/menu_host.rs`

**Files:**
- Create: `src/session/menu_host.rs`
- Modify: `src/session.rs`

**Interfaces:**
- Consumes (`src/session/capture.rs`): `Capture`, `capture::run_foreground`
- Produces (`src/session/menu_host.rs`):
  - `#[derive(Default)] pub(super) struct MenuHost`
  - `pub(super) fn open(&mut self, shell: &mut Shell, session_id: u64, frontend: &ResolvedMenu)`
  - `pub(super) fn close(&mut self)`
  - `pub(super) fn callback(&mut self, shell: &mut Shell, status_words: &[OsString], session_id: u64, name: &str, snapshot: Value) -> Option<Result<Value, String>>`
  - `pub(super) fn is_pending(&self) -> bool`
  - `pub(super) fn cancel(&mut self)`
  - `pub(super) fn run_foreground(shell: &mut Shell, name: &str, snapshot: Value) -> io::Result<Option<Value>>`
  - `pub(super) fn cwd_value(cwd: &Path) -> Value`

- [ ] **Step 1: Create `src/session/menu_host.rs` with `MenuHost` and unit tests**

Move `MenuFunctions`, `MenuCallback`, and the seven menu hook methods (`open_menu`, `close_menu`, `run_menu_foreground`, `menu_cwd`, `menu_callback`, `menu_callback_pending`, `cancel_menu_callback`) verbatim into `src/session/menu_host.rs` on `MenuHost`.

Include `#[cfg(test)] mod tests` in `src/session/menu_host.rs` with three unit tests:
1. `open_is_idempotent_per_session_and_cancel_preserves_pinned_functions`: defines a shell function `my_render`, opens a `ResolvedMenu` with `session_id = 1`, re-opens `session_id = 1` with a different definition and verifies the original pinned function stays bound; verifies `cancel()` keeps pinned functions while `close()` clears them (so a subsequent `callback` returns `Err("unknown menu function my_render")`).
2. `callback_rejects_oversized_snapshot_and_unknown_function`: asserts a >1 MiB `Value::String` snapshot returns `Some(Err("candidate snapshot exceeds 1 MiB".into()))`, and an unregistered function name returns `Some(Err("unknown menu function missing".into()))`, with `is_pending() == false` in both cases.
3. `cwd_value_preserves_utf8_and_non_utf8_paths`: asserts UTF-8 `Path::new("/tmp/demo")` produces `Value::String("/tmp/demo".into())` and non-UTF-8 `OsStr::from_bytes(b"/tmp/\xff")` produces `Value::Bytes(b"/tmp/\xff".to_vec())`.

- [ ] **Step 2: Wire `MenuHost` into `src/session.rs`**

- Declare `mod menu_host;` and `use self::menu_host::MenuHost;` in `src/session.rs`.
- Remove `struct MenuFunctions` and `struct MenuCallback` from `src/session.rs`; replace `menu_callback` and `menu_functions` fields on `EditSession` with `menu_host: MenuHost`.
- Delegate `Hooks::open_menu`, `close_menu`, `run_menu_foreground`, `menu_cwd`, `menu_callback`, `menu_callback_pending`, and `cancel_menu_callback` to `self.menu_host` / `MenuHost`.

- [ ] **Step 3: Verify tests and formatting**

Run (clean env):
1. `rustfmt --edition 2024 --check src/session/menu_host.rs src/session.rs`
2. `cargo test --locked --bin rcrs menu_host`
3. `cargo test --locked --test menu_examples && cargo test --locked --test editor -- --test-threads=1`
Expected: `menu_host` 3/3 PASS, `menu_examples` 4/4 PASS, `editor` 62/62 PASS, `rustfmt` clean.

- [ ] **Step 4: Commit**

```bash
git add src/session/menu_host.rs src/session.rs
git commit -m "Extract session MenuHost for programmable menu callback lifecycle"
```

---

### Task 3: Extract `src/session/completion_host.rs` and `src/session/help_host.rs`

**Files:**
- Create: `src/session/completion_host.rs`
- Create: `src/session/help_host.rs`
- Modify: `src/session.rs`

**Interfaces:**
- Consumes (`src/session.rs`, `src/session/capture.rs`, `src/session/completion_worker.rs`, `src/session/picker.rs`, `src/session/preferences.rs`, `src/session/keymap.rs`): `Session`, `Capture`, `CompletionWorker`, `picker`, `preferences`, `KeymapConfig`, `BrowserAdapter`
- Produces (`src/session/completion_host.rs`):
  - `#[derive(Default)] pub(super) struct CompletionHost`
  - `pub(super) fn complete_menu(&mut self, session: &Session, shell: &Shell, context: &PromptContext, source: &str, cursor: usize) -> Option<CategorizedCompletion>`
  - `pub(super) fn poll(&mut self, worker: &mut CompletionWorker) -> Option<Option<CategorizedCompletion>>`
  - `pub(super) fn start_picker(&mut self, session: &Session, shell: &mut Shell, context: &PromptContext, status_words: &[OsString], kind: &PickerKind, source: &str, cursor: usize, query: &str) -> bool`
  - `pub(super) fn cancel(&mut self, worker: &mut CompletionWorker)`
  - `pub(super) fn picker_binding(shell: &Shell, words: &[OsString]) -> Option<OsString>`
- Produces (`src/session/help_host.rs`):
  - `pub(super) fn help_at_cursor(shell: &mut Shell, keys: &KeymapConfig, source: &str, cursor: usize) -> io::Result<()>`

- [ ] **Step 1: Create `src/session/completion_host.rs` with `CompletionHost` and unit tests**

Move `picker_capture`, `preference_completions`, `complete_menu`, `poll_menu_results`, `picker_binding`, `start_picker`, and `cancel_completion` out of `EditSession` into `src/session/completion_host.rs` (keeping `Session` fields accessed via `pub(super)` visibility in `src/session.rs`).

Include `#[cfg(test)] mod tests` in `src/session/completion_host.rs` with three unit tests:
1. `picker_binding_respects_builtin_and_function_shadowing`: verifies `["editor", "pick-provider", "files"]` and `["builtin", "editor", "pick-provider", "files"]` return `Some("files")`, and defining `fn editor {}` shadows the unprefixed form while `builtin editor pick-provider files` still resolves unless `fn builtin {}` is defined.
2. `preference_completions_distinguish_read_and_write_config_ops`: verifies `config browse ` includes preference group names and read-only preference IDs, whereas `config set ` includes writable IDs and excludes group names.
3. `start_picker_requires_structured_mode_and_defined_provider`: verifies `PickerKind::Provider(Some("missing"))` returns `false`, and returns `false` when `structured_data()` is disabled even if the function exists.

- [ ] **Step 2: Create `src/session/help_host.rs`**

Move `EditSession::help_at_cursor` and its `open_help` call (using `BrowserAdapter` + `rcrs::editor::browse_help_from`) into `src/session/help_host.rs` as `pub(super) fn help_at_cursor(shell: &mut Shell, keys: &KeymapConfig, source: &str, cursor: usize) -> io::Result<()>`.

- [ ] **Step 3: Wire `CompletionHost` and `help_host` into `src/session.rs`**

- Declare `mod completion_host;` and `mod help_host;`, import `CompletionHost`.
- Replace `picker_capture` on `EditSession` with `completion_host: CompletionHost`.
- Delegate `complete_menu`, `poll_menu_results`, `picker_binding`, `start_picker`, `cancel_completion`, and `help_at_cursor` on `EditSession`.

- [ ] **Step 4: Verify tests and formatting**

Run (clean env):
1. `rustfmt --edition 2024 --check src/session/completion_host.rs src/session/help_host.rs src/session.rs`
2. `cargo test --locked --bin rcrs completion_host`
3. `cargo test --locked --test completion --test help && cargo test --locked --test completion_catalog -- --test-threads=1 && cargo test --locked --test editor -- --test-threads=1`
Expected: `completion_host` 3/3 PASS, `completion` 16/16 PASS, `help` 8/8 PASS, `completion_catalog` 24/24 PASS, `editor` 62/62 PASS, `rustfmt` clean.

- [ ] **Step 5: Commit**

```bash
git add src/session/completion_host.rs src/session/help_host.rs src/session.rs
git commit -m "Extract session CompletionHost and help_host from EditSession"
```

---

### Task 4: Extract `src/editor/state.rs`

**Files:**
- Create: `src/editor/state.rs`
- Modify: `src/editor/mod.rs`

**Interfaces:**
- Consumes (`src/editor/mod.rs`): `Hooks`, `Keymap`, `Mode`, `Completion`
- Produces (`src/editor/state.rs`, re-exported at `rcrs::editor::State`):
  - `pub struct State` (with exact existing public methods and `pub(super)` fields accessed by `picker.rs`, `actions.rs`, `read_loop.rs`)
  - `pub(super) struct YankCycle` (with `pub(super) range: Range<usize>`, `pub(super) index: usize`)
  - `pub(super) struct History` (`insert_last_word`, `move_to`, `accept_search`, `next_replay`, `pub(super) last_word`)
  - `pub(super) struct Search` (`new`, `update_matches`, `navigate`, `selected_index`, and `pub(super)` fields `entries`, `query`, `matches`, `selected` used by `render.rs` and `actions.rs`)

- [ ] **Step 1: Create `src/editor/state.rs` and move pure editing/history/search state + tests**

Move `Snapshot`, `YankCycle`, `State` (and its entire `impl State`), `is_word`, `History`, `HistoryWord`, `Search`, and the four existing `State` unit tests (`transpose_uses_whole_graphemes`, `delete_path_component_preserves_the_directory_and_quotes`, `yank_pop_cycles_and_each_replacement_can_be_undone`, `quote_region_doubles_apostrophes_and_is_undoable`) verbatim from `src/editor/mod.rs` into `src/editor/state.rs`.

Add one unit test in `src/editor/state.rs`:
- `search_deduplicates_newest_first_and_filters_multi_word_queries`: constructs `Search::new(vec!["echo a".into(), "git status".into(), "echo a".into(), "git log --oneline".into()])`, asserts newest-first deduplicated order, filters by `"git log"`, verifies single match, and verifies `navigate` wraps cleanly.

- [ ] **Step 2: Wire `state.rs` into `src/editor/mod.rs`**

- Declare `mod state;` and `pub use state::State;` and `use state::{History, Search};` in `src/editor/mod.rs`.
- Remove the moved structs, impls, and tests from `src/editor/mod.rs`, cleaning up any now-unused imports (e.g., `HashSet`, `UnicodeSegmentation` if unused in `mod.rs`).

- [ ] **Step 3: Verify tests, DAG, and formatting**

Run (clean env):
1. `rustfmt --edition 2024 --check src/editor/state.rs src/editor/mod.rs`
2. `cargo test --locked --lib editor`
3. `cargo test --locked --test module_graph && cargo test --locked --test editor -- --test-threads=1`
Expected: `--lib editor` 48/48 PASS, `module_graph` 3/3 PASS, `editor` 62/62 PASS, `rustfmt` clean.

- [ ] **Step 4: Commit**

```bash
git add src/editor/state.rs src/editor/mod.rs
git commit -m "Extract pure editor State, History, and Search into editor/state.rs"
```

---

### Task 5: Extract `src/editor/actions.rs`

**Files:**
- Create: `src/editor/actions.rs`
- Modify: `src/editor/mod.rs`

**Interfaces:**
- Consumes (`src/editor/mod.rs`, `src/editor/state.rs`, `src/editor/bindings.rs`, `src/editor/input.rs`, `src/editor/menu.rs`, `src/editor/picker.rs`, `src/editor/render.rs`): `EditorAction`, `Hooks`, `Mode`, `Outcome`, `Validation`, `CategorizedCompletion`, `Completion`, `State`, `History`, `Search`, `Bindings`, `BindingMap`, `ChordState`, `Dispatch`, `input`, `CompletionMenu`, `PickerKind`, `render`
- Produces (`src/editor/actions.rs`):
  - `pub(super) enum ActionEffect` (exact 14 variants)
  - `pub(super) fn apply_editor_action(...) -> ActionEffect`
  - `pub(super) fn submit(...) -> io::Result<Option<Outcome>>`
  - `pub(super) fn probe_key(...) -> io::Result<Option<String>>`
  - `pub(super) fn enter_vi_normal(state: &mut State)`
  - `pub(super) fn offer_menu_completion(state: &mut State, completion: CategorizedCompletion, hooks: &impl Hooks) -> Option<CompletionMenu>`
  - `pub(super) fn offer_completion(state: &mut State, completion: Completion) -> Option<CompletionMenu>`
  - `pub(super) fn accept_suggestion(state: &mut State, event: &input::Event, suffix: Option<&str>) -> bool`
  - `pub(super) fn insert_mode(state: &mut State, event: input::Event)`
  - `pub(super) fn vi(state: &mut State, pending: &mut bool, event: input::Event)`

- [ ] **Step 1: Create `src/editor/actions.rs` with moved transitions and new PTY-free unit tests**

Move `submit`, `probe_key`, `ActionEffect`, `apply_editor_action`, `enter_vi_normal`, `offer_menu_completion`, `offer_completion`, `accept_suggestion`, `suggestion_word`, `partial_suggestions_accept_a_whole_quoted_or_concatenated_word`, `insert_mode`, and `vi` verbatim from `src/editor/mod.rs` into `src/editor/actions.rs`.

Add a `#[cfg(test)] mod tests` block with a minimal `StubHooks` implementing `Hooks` and three unit tests:
1. `apply_editor_action_cancel_closes_overlays_before_interrupting`: starts with both `search` and `menu` open; first `Cancel` clears `search` (keeping `menu`, returning `ActionEffect::None`), second `Cancel` clears `menu` (`ActionEffect::None`), third `Cancel` returns `ActionEffect::Interrupted`.
2. `submit_handles_trailing_backslash_pending_error_and_complete_validation`:
   - Complete input `"echo hi"` returns `Some(Outcome::Submitted("echo hi"))`.
   - Trailing backslash `"echo \\"` passes `"echo \\\n"` to `hooks.check`; when `hooks.check` returns `Validation::Pending("continued")`, inserts `"\n"`, sets `state.pending_syntax = Some("continued")`, and returns `None`.
   - When `hooks.check` returns `Validation::Error("bad syntax")`, returns `Some(Outcome::Rejected)` and writes the diagnostic to `output`.
3. `apply_editor_action_clears_menu_on_buffer_or_cursor_change_except_complete`: with a menu open, verifies `ForwardChar` or `BackwardDelete` dismisses the menu when it changes cursor/text, while `CompletionNext` keeps the menu open.

- [ ] **Step 2: Wire `actions.rs` into `src/editor/mod.rs`**

- Declare `mod actions;` in `src/editor/mod.rs` and import the `pub(super)` helpers used by `Editor::read_with_menu`.
- Remove the moved functions and `ActionEffect` from `src/editor/mod.rs`.

- [ ] **Step 3: Verify tests, DAG, and formatting**

Run (clean env):
1. `rustfmt --edition 2024 --check src/editor/actions.rs src/editor/mod.rs`
2. `cargo test --locked --lib editor`
3. `cargo test --locked --test module_graph && cargo test --locked --test editor -- --test-threads=1`
Expected: `--lib editor` 51/51 PASS, `module_graph` 3/3 PASS, `editor` 62/62 PASS, `rustfmt` clean.

- [ ] **Step 4: Commit**

```bash
git add src/editor/actions.rs src/editor/mod.rs
git commit -m "Extract editor actions, submission, and key transitions into editor/actions.rs"
```

---

### Task 6: Extract `src/editor/read_loop.rs` (`ReadSession` + `run_outside_terminal`) and Full Verification

**Files:**
- Create: `src/editor/read_loop.rs`
- Modify: `src/editor/mod.rs`

**Interfaces:**
- Consumes (`src/editor/mod.rs`, `src/editor/state.rs`, `src/editor/actions.rs`, `src/editor/bindings.rs`, `src/editor/input.rs`, `src/editor/menu.rs`, `src/editor/picker.rs`, `src/editor/render.rs`): `Editor`, `Hooks`, `State`, `History`, `Search`, `actions::*`, `bindings::*`, `input::*`, `menu::*`, `picker::*`, `render::*`
- Produces (`src/editor/read_loop.rs`):
  - `pub(super) struct ReadSession<'a, H: Hooks>`
  - `pub(super) fn new(editor: &'a mut Editor, hooks: &'a mut H, initial_menu: Option<CompletionMenu>) -> io::Result<Self>`
  - `pub(super) fn run(&mut self) -> io::Result<Outcome>`
  - `impl<H: Hooks> Drop for ReadSession<'_, H>` (restores `self.editor.kill_ring = std::mem::take(&mut self.state.kill_ring)`)

- [ ] **Step 1: Create `src/editor/read_loop.rs` with `ReadSession` and `run_outside_terminal`**

Move `Editor::read_with_menu` into `src/editor/read_loop.rs` as `ReadSession<'a, H: Hooks>` structured into focused phase methods:
- `new(editor, hooks, initial_menu) -> io::Result<Self>`: builds `choosing`, `preview`, `choosing_value`, calls `hooks.prompt_open(false)` when `preview.is_none()`, opens `input::Terminal::new(libc::STDIN_FILENO)?`, pops `stashed` or initializes `State`/`History`, normalizes `state.mode`, moves `editor.kill_ring` into `state.kill_ring`, loads `preview` draft if present.
- `run(&mut self) -> io::Result<Outcome>`: top-level `'editing` loop calling the phase methods cleanly.
- `run_outside_terminal<T>(&mut self, output: &mut Option<io::StderrLock<'static>>, should_resume: impl FnOnce(&io::Result<T>) -> bool, run: impl FnOnce(&mut H) -> io::Result<T>) -> io::Result<T>`: single helper performing `display.erase`, `terminal.leave`, dropping the stderr lock (`output.take()`), invoking `run(self.hooks)`, re-locking stderr (`*output = Some(io::stderr().lock())`), and calling `terminal.resume` iff `should_resume(&result)` is true. Used by:
  1. `MenuAction::Foreground` (`should_resume = |_| true`)
  2. `hooks.run_binding` (`should_resume = |res| !res.as_ref().is_ok_and(|run| run.exited)`)
  3. `ActionEffect::{EditBuffer, HelpAtCursor, BrowseHelp, Preferences}` (`should_resume = |_| true`)
- Phase methods preserving exact control flow and semantics:
  - `sync_host_state` (choosing exit check, `refresh_preferences`, `active_keymap`, `notifications` + OSC 133 `I`)
  - `render_frame` (multiline `prompt_count`, `prompt_viewport`, `prompt`, `redraw_primary`, highlights + selection, menu `program_rows` + `choosing_value` error vs stock fallback, `active.closing` early continue, suggestions, `render::Frame::build`, pending syntax & prefix/vi-delete hints, `display.draw`, `editing_map`)
  - `poll_pending_menu_lifecycle` (5 ms poll when `!active.lifecycle.is_empty() && update.is_some() && menu_callback_pending()`)
  - `next_key_event` (`'dispatch` loop: chord expiry, `buffered_input` / `read_event_until`, `Event::Tick` completion/picker polling, programmable menu dispatch via `handle_menu_dispatch`, binding/action dispatch via `handle_binding_dispatch` + `execute_action_effect`)
  - `handle_picker_event`, `handle_control_event`, `handle_search_event`, `handle_stock_menu_event`, `handle_editing_event`
- `impl<H: Hooks> Drop for ReadSession<'_, H>`: restores `self.editor.kill_ring = std::mem::take(&mut self.state.kill_ring);` so the kill ring is always returned to `Editor` on every exit path.

- [ ] **Step 2: Simplify `src/editor/mod.rs` to delegate `read_with_menu` to `ReadSession`**

- Declare `mod read_loop;` in `src/editor/mod.rs`.
- Make `Editor`'s fields `pub(super)` as needed by `read_loop.rs` (`keymap`, `kill_ring`, `bindings`, `stashed`).
- Replace the 1,000-line body of `Editor::read_with_menu` with:
  ```rust
  fn read_with_menu(
      &mut self,
      hooks: &mut impl Hooks,
      initial_menu: Option<CompletionMenu>,
  ) -> io::Result<Outcome> {
      read_loop::ReadSession::new(self, hooks, initial_menu)?.run()
  }
  ```
- Remove any now-unused imports in `src/editor/mod.rs`.

- [ ] **Step 3: Run focused checks and full verification suite**

Run under clean environment (`/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}"`):
1. `rustfmt --edition 2024 --check src/editor/read_loop.rs src/editor/mod.rs src/editor/state.rs src/editor/actions.rs src/session.rs src/session/prompt_host.rs src/session/menu_host.rs src/session/completion_host.rs src/session/help_host.rs`
2. `git diff -- src/core/syntax.rs Cargo.toml Cargo.lock` — Expected: empty output.
3. `cargo test --locked --test module_graph` — Expected: 3/3 PASS.
4. `cargo test --locked -- --test-threads=1` — Expected: all PASS (0 failures, zero warnings).
5. `cargo test --locked` — Expected: all PASS (0 failures).
6. `tests/run-rakitzis.sh target/debug/rcrs` — Expected: `trip complete` (exit 0).
7. `cargo check --locked --manifest-path explainer/lab/Cargo.toml` — Expected: exit 0.

- [ ] **Step 4: Commit**

```bash
git add src/editor/read_loop.rs src/editor/mod.rs
git commit -m "Extract ReadSession loop driver with centralized terminal suspension"
```
