# Session & Editor Loop Modularity Design

**Date:** 2026-12-25
**Status:** Draft (pending user approval)
**Scope:** Architecture review finding M4 (Session and editor interactive loop decomposition)
**Depends on:** Slice 1 (Unix process boundary & fork safety, `587d8568`) and Slice 2 (Library module dependency DAG, `7d3e9555`)

---

## 1. Intent & Why

The interactive editing pipeline in `rcrs` has a sound high-level architecture:
- `Session` (`src/session.rs`) is the long-lived CLI composition root owning shell registries, themes, completions, menus, keymaps, and preferences.
- `EditSession` (`src/session.rs`) is scoped to a single prompt turn and bridges `Session` + `Shell` into the editor via `editor::Hooks`.
- `Editor` (`src/editor/mod.rs`) owns terminal rendering, keystrokes, overlays, and the single synchronous interactive event loop — intentionally single-threaded so terminal raw-mode handoffs (`leave`/`resume`) and `fork()` stay safe and ordered.

Over time, however, two files absorbed almost every interactive lifecycle without internal boundaries:
- **`src/session.rs` (~1,942 lines):** `EditSession` holds 16 fields and implements all 39 methods of `editor::Hooks` inline (~1,000 lines), interleaving prompt captures/programs, programmable menu callbacks, completion/picker worker routing, preference refresh/reconfiguration, and cursor help in one flat struct. Resetting state on `cd`, preference refresh, or bound commands requires manually remembering which fields belong to which lifecycle.
- **`src/editor/mod.rs` (~2,594 lines):** Pure editing state (`State`, `History`, `Search`), action transitions (`ActionEffect`, `apply_editor_action`, `probe_key`), and a single **~1,000-line `Editor::read_with_menu` function** all live together. Inside `read_with_menu`, 15 local variables are threaded across nested `'editing` and `'dispatch` loops and three separate copies of the `display.erase` → `terminal.leave` → drop stderr lock → host callback → re-lock stderr → `terminal.resume` sequence.

This design decomposes both sides into small, single-owner internal modules while preserving the single synchronous event loop, the `pub trait Hooks` boundary, all public Rust APIs, and every user-visible interactive behavior.

---

## 2. Goals, Non-Goals, and Anti-Goals

### Goals
1. **Single-owner session lifecycles:** Extract prompt capture/program evaluation, programmable menu callback hosting, completion/picker dispatch, and cursor help out of `EditSession` into cohesive internal modules under `src/session/`, turning `EditSession` into a thin `Hooks` coordinator.
2. **Cohesive editor internals:** Split `src/editor/mod.rs` into pure buffer/history/search state (`src/editor/state.rs`), action/key transitions (`src/editor/actions.rs`), and an explicit phase-structured `ReadSession` loop driver (`src/editor/read_loop.rs`).
3. **Centralize terminal-suspension handoff inside the editor loop:** Replace the three duplicated `display.erase` / `terminal.leave` / unlock stderr / callback / re-lock stderr / `terminal.resume` sequences inside `read_with_menu` with one shared helper on `ReadSession`.
4. **Enable PTY-free unit tests for extracted lifecycles:** Add focused unit tests for `MenuHost`, `CompletionHost`, `PromptHost`, and `editor::actions` / `editor::state` transitions alongside the existing full PTY integration suite.
5. **Preserve all invariants from Slices 1 & 2:** Zero new Cargo dependencies, zero changes to `src/core/syntax.rs`, zero library module dependency cycles (`tests/module_graph.rs`), and unchanged single-threaded `fork()` contract.

### Non-Goals
- **No changes to `pub trait Hooks`:** Keeping the existing 39-method `Hooks` trait unchanged avoids churn in `tests/editor.rs` and `src/session/preferences_browser.rs`. Splitting `Hooks` into capability sub-traits is explicitly deferred as an optional follow-up (Approach 2).
- **No changes to host command registration (`Session::new`, M1):** Extracting `theme`/`menu`/`complete`/`bind`/`config`/`help` builtin registration stays in its own future slice.
- **No changes to preference schema, transactions, or browser UI (M2):** `src/session/preferences.rs`, `src/editor/preferences.rs`, and `src/session/preferences_browser.rs` remain functionally unchanged (except any tiny field-accessor update if `EditSession` delegates a helper).
- **No changes to standalone browsers (`help_browser.rs`, `theme_browser.rs`, `preferences.rs`):** Their own event loops are already separate modules and out of scope here.
- **No behavior changes:** Keybindings, chord timing, 5 ms callback/worker polling, programmable menus, pickers, multiline submission, history recall/search, semantic prompt markers (OSC 133), and error formatting stay identical.

### Anti-Goals
- Do **not** introduce an async runtime, channels, or worker threads into the interactive loop (would violate Slice 1's single-threaded `fork()` contract and complicate TTY ownership).
- Do **not** turn `Session` or `Editor` into a generic event-bus / message-passing framework with dynamic dispatch overhead or opaque indirection.
- Do **not** shuffle lines into arbitrary "part1/part2" files without clear state ownership.

---

## 3. Approaches Considered

| Approach | Description | Tradeoffs | Decision |
| --- | --- | --- | --- |
| **1. Focused Loop Decomposition** | Extract four lifecycle hosts under `src/session/` (`prompt_host`, `menu_host`, `completion_host`, `help_host`) and split `src/editor/mod.rs` into `state.rs`, `actions.rs`, and `read_loop.rs` (`ReadSession`), keeping `pub trait Hooks` and `Session::new` intact. | Directly addresses M4 with minimal blast radius, zero churn in `tests/editor.rs` or browser adapters, and clean PTY-free unit testing of extracted owners. Sets up clean seams for Approach 2, M1, and M2 later. | **Selected** |
| **2. Loop Decomposition + Split `pub trait Hooks`** | Approach 1 plus splitting the 39-method `pub trait Hooks` into grouped capability sub-traits (`PromptHooks`, `MenuHooks`, `CompletionHooks`, etc.). | Cleaner trait documentation on paper, but adds public-API churn across `editor/mod.rs`, `editor/menu.rs`, `session.rs`, and `tests/editor.rs` for only two implementors (`EditSession` and `TestHooks`). Better evaluated *after* Approach 1 settles internal ownership. | Deferred (optional follow-up) |
| **3. Loop Decomposition + Host Command Registration (M4 + M1)** | Approach 1 plus extracting ~430 lines of builtin command registration out of `Session::new`. | Shrinks `src/session.rs` further in one shot, but conflates two independent architecture concerns (interactive event loops vs. shell builtin dispatch) into an oversized spec and review. | Rejected for this slice |

---

## 4. Target Architecture

### 4.1 Session Side (`src/session/`)

`Session` remains the composition root in `src/session.rs` (owning `menus`, `themes`, `completions`, `completion_worker`, `preferences`, `previous_duration`, `keys`, `capabilities`, host command registration, and the outer `edit()` / `read()` REPL loops).

`EditSession` stays in `src/session.rs` as the per-prompt `Hooks` coordinator, delegating four distinct lifecycles to dedicated internal modules under `src/session/`:

```text
src/session.rs
  ├── Session (long-lived registries, host builtins, edit()/read() outer loops)
  └── EditSession<'a> (thin Hooks coordinator)
        ├── prompt_host: PromptHost       (src/session/prompt_host.rs)
        ├── menu_host: MenuHost           (src/session/menu_host.rs)
        ├── completion_host: CompletionHost (src/session/completion_host.rs)
        └── help_host::help_at_cursor     (src/session/help_host.rs)
```

#### 1. `src/session/prompt_host.rs` — Prompt Capture & Program Lifecycle
- **Owned state (`PromptHost`):**
  - `captures: HashMap<FunctionRequest, Capture>`
  - `results: HashMap<FunctionRequest, Vec<u8>>`
  - `program: Evaluation`
- **Public (`pub(super)`) methods on `PromptHost`:**
  - `reset(&mut self)`: clears `captures` and `results`, and resets `program = Evaluation::default()` (called on `cd`, `reconfigure_preferences`, and `run_binding` so no field is ever forgotten).
  - `clear_captures(&mut self)`: clears `captures` and `results` while preserving `program` (called on `Hooks::prompt_open`).
  - `render_slot(&mut self, shell: &mut Shell, theme: &Theme, slot: Slot, context: &PromptContext, status_words: &[OsString], appearance: Appearance) -> String`: starts missing theme function captures, polls finished captures into `results`, and formats styled runs with `ansi(...)`.
  - `prompt(&mut self, shell: &mut Shell, theme: &Theme, continuation: bool, context: &PromptContext, status_words: &[OsString], appearance: Appearance, viewport: (usize, usize)) -> Prompt`: refreshes `self.program` via `PromptInput` and renders either `Continuation` or `Primary` + `Right`.
  - `redraw_primary(&mut self, shell: &mut Shell, theme: &Theme, context: &PromptContext, status_words: &[OsString], appearance: Appearance) -> Option<(String, String)>`: refreshes primary and right fallbacks while editing continuation lines when `shell.structured_data()` is true and `theme.prompt_function().is_some()`.
- **Free function moved alongside:** `pub(super) fn preview_theme(...) -> i32` (currently `src/session.rs:1779-1873`), which shares the same `Evaluation` + `Capture` poll loop.
- **Note on `src/session/prompt_program.rs`:** Left untouched; `prompt_host.rs` composes `prompt_program::{Appearance, Evaluation, Input}` rather than bloating `prompt_program.rs`.

#### 2. `src/session/menu_host.rs` — Programmable Menu Callback Lifecycle
- **Owned state (`MenuHost`):**
  - `functions: Option<MenuFunctions>` (`session_id: u64`, `HashMap<String, PinnedFunction>`)
  - `callback: Option<MenuCallback>` (`session_id: u64`, `name: String`, `snapshot: Value`, `capture: Option<Capture>`, `result: Option<Result<Value, String>>`)
- **Public (`pub(super)`) methods on `MenuHost`:**
  - `open(&mut self, shell: &mut Shell, session_id: u64, frontend: &ResolvedMenu)`: idempotent when `session_id` already matches; pins `update`, `matcher`, `annotate`, and `render` shell functions.
  - `close(&mut self)`: drops both `callback` and `functions`.
  - `callback(&mut self, shell: &mut Shell, status_words: &[OsString], session_id: u64, name: &str, snapshot: Value) -> Option<Result<Value, String>>`: polls matching in-flight capture, enforces the 1 MiB `rcrs`-encoded snapshot limit, looks up the pinned function, and starts `Capture::start_menu`.
  - `is_pending(&self) -> bool`
  - `cancel(&mut self)`: drops `callback` while preserving pinned `functions`.
  - `run_foreground(shell: &mut Shell, name: &str, snapshot: Value) -> io::Result<Option<Value>>`: delegates to `capture::run_foreground`.
  - `cwd_value(cwd: &Path) -> Value`: converts `cwd` to `Value::String` (UTF-8) or `Value::Bytes` (non-UTF-8).

#### 3. `src/session/completion_host.rs` — Completion & Picker Dispatch
- **Owned state (`CompletionHost`):**
  - `picker_capture: Option<(Capture, Range<usize>)>`
- **Public (`pub(super)`) methods on `CompletionHost`:**
  - `complete_menu(&mut self, session: &Session, shell: &Shell, context: &PromptContext, source: &str, cursor: usize) -> Option<CategorizedCompletion>`: builds the completion `Environment` (cwd, home, `path`, runtime + draft AST functions when in `Position::Command`, variables, builtins, dialect, `rc_compat`), resolves `preference_completions` when `config` is not shadowed by a user function, and dispatches either to `session.completion_worker` (when `registry.needs_worker(...)` succeeds) or synchronously.
  - `start_picker(&mut self, session: &Session, shell: &mut Shell, context: &PromptContext, status_words: &[OsString], kind: &PickerKind, source: &str, cursor: usize, query: &str) -> bool`: computes replacement span, launches provider capture via `Capture::start_prompt` for `PickerKind::Provider`, or launches `picker::scan` via `session.completion_worker` for file/directory pickers.
  - `poll(&mut self, worker: &mut CompletionWorker) -> Option<Option<CategorizedCompletion>>`: polls `picker_capture` first (decoding via `picker::provider_choices`), falling back to `worker.poll()`.
  - `cancel(&mut self, worker: &mut CompletionWorker)`: clears `picker_capture` and cancels `worker`.
  - `picker_binding(shell: &Shell, words: &[OsString]) -> Option<OsString>`: recognizes unshadowed `editor pick-provider <name>` / `builtin editor pick-provider <name>`.
- **Private helper moved alongside:** `preference_completions(...)` (currently on `EditSession` in `src/session.rs:974-1012`).

#### 4. `src/session/help_host.rs` — Cursor Help Resolution
- **Public (`pub(super)`) function:** `help_at_cursor(shell: &mut Shell, keys: &KeymapConfig, source: &str, cursor: usize, open_help: impl FnOnce(&mut Shell, &[HelpTopic], HelpStart<'_>) -> io::Result<()>) -> io::Result<()>` (or direct call using `BrowserAdapter` to `rcrs::editor::browse_help_from`, matching `EditSession::open_help`).
- Encapsulates draft analysis, topic/subtopic/local-page lookup, draft function definition annotations, and the foreground `man` fallback (~95 lines moved cleanly out of `EditSession`).

#### 5. Compatibility with `src/session/preferences_browser.rs`
`preferences_browser.rs` accesses `self.edit.session`, `self.edit.shell`, `self.edit.appearance`, `refresh_preferences()`, `reconfigure_preferences()`, `close_menu()`, `cancel_completion()`, `menu_frontend()`, `active_keymap()`, and `Hooks` methods on `EditSession`. All of those remain directly on `EditSession`, so `preferences_browser.rs` requires zero structural changes.

---

### 4.2 Editor Side (`src/editor/`)

`src/editor/mod.rs` is split into four focused files while preserving every public type, re-export, and signature at `rcrs::editor::*`:

```text
src/editor/
  ├── mod.rs           (~320 lines: public types, pub trait Hooks, impl EditorAction::maps,
  │                     pub struct Editor public entry points, re-exports)
  ├── state.rs         (~490 lines: State, Snapshot, YankCycle, History, HistoryWord, Search
  │                     + existing pure State unit tests)
  ├── actions.rs       (~470 lines: ActionEffect, apply_editor_action, submit, probe_key,
  │                     insert_mode, vi, accept_suggestion, suggestion_word,
  │                     offer_menu_completion, offer_completion + unit tests)
  ├── read_loop.rs     (~750 lines: ReadSession struct + phase methods + run_outside_terminal)
  └── (unchanged existing submodules: bindings.rs, help_browser.rs, input.rs, menu.rs,
       picker.rs, preferences.rs, prompt.rs, render.rs, theme_browser.rs)
```

#### 1. `src/editor/state.rs` — Pure Buffer, History Recall, and Search State
- Owns `pub struct State` (re-exported via `pub use state::State;` in `src/editor/mod.rs`), `Snapshot`, `YankCycle`, `is_word`, `pub(super) struct History`, `HistoryWord`, and `pub(super) struct Search`.
- Zero dependency on `input::Terminal` or `render::Display` — completely terminal-free.
- Preserves existing `pub(super)` field visibility needed by `render.rs` (`search.matches`, `search.query`, `search.selected`, `search.entries`) and `picker.rs` (`state.cursor`, `state.yank_cycle`, `state.kill_ring`), and keeps `State`'s public API intact.
- Hosts the four existing pure `State` unit tests (`transpose_uses_whole_graphemes`, `delete_path_component_preserves_the_directory_and_quotes`, `yank_pop_cycles_and_each_replacement_can_be_undone`, `quote_region_doubles_apostrophes_and_is_undoable`).

#### 2. `src/editor/actions.rs` — Action Effects, Editing Transitions, Submission, and Key Probing
- Owns `pub(super) enum ActionEffect`, `pub(super) fn apply_editor_action(...)`, `pub(super) fn submit(...)`, `pub(super) fn probe_key(...)`, `pub(super) fn enter_vi_normal(...)`, `pub(super) fn offer_menu_completion(...)`, `pub(super) fn offer_completion(...)`, `pub(super) fn accept_suggestion(...)`, `suggestion_word(...)`, `pub(super) fn insert_mode(...)`, and `pub(super) fn vi(...)`.
- Groups all key-to-buffer and action-to-`ActionEffect` transitions in one testable module, continuing the `ActionEffect` separation recommended by M4.
- Hosts `partial_suggestions_accept_a_whole_quoted_or_concatenated_word` plus new unit tests exercising `apply_editor_action` and `submit` with a lightweight test `Hooks` implementation (no PTY required).

#### 3. `src/editor/read_loop.rs` — `ReadSession` Loop Driver
- Replaces the monolithic 1,000-line `Editor::read_with_menu` with `pub(super) struct ReadSession<'a, H: Hooks>` that holds the loop's working state cleanly:
  - Borrowed context: `editor: &'a mut Editor`, `hooks: &'a mut H`
  - Terminal & rendering: `terminal: input::Terminal`, `display: render::Display`
  - Mode flags: `choosing: bool`, `choosing_value: bool`, `preview: Option<(String, String)>`
  - Editing & overlay state: `state: State`, `history: History`, `search: Option<Search>`, `menu: Option<CompletionMenu>`, `delete_pending: bool`, `delete_started: Option<Instant>`
  - Prompt & dispatch state: `prompt_count: usize`, `prompts: Vec<String>`, `right: String`, `chord: ChordState`, `dispatches: VecDeque<Dispatch>`, `buffered_input: VecDeque<(input::Event, bool)>`
- **Stderr lock & terminal suspension invariant (`run_outside_terminal`):**
  - Instead of manually holding `mut output = io::stderr().lock()` across the whole function and repeating `display.erase(&mut output)?; terminal.leave(&mut output)?; drop(output); ... output = io::stderr().lock(); terminal.resume(&mut output)?;` in three different branches, `ReadSession` holds `output` inside an `Option<io::StderrLock<'static>>` (or acquires/releases via a tiny `TerminalOutput` guard) and exposes one helper:
    ```rust
    fn run_outside_terminal<T>(
        &mut self,
        output: &mut Option<io::StderrLock<'static>>,
        should_resume: impl FnOnce(&io::Result<T>) -> bool,
        run: impl FnOnce(&mut H) -> io::Result<T>,
    ) -> io::Result<T>
    ```
  - This guarantees that every foreground menu function, bound shell command, external buffer editor, help browser, and preferences browser follows the exact same `erase` → `leave` → release stderr lock → invoke host → re-lock stderr → conditional `resume` sequence (preserving the `run_binding` rule that does NOT call `terminal.resume` when `run.exited` is true!).
- **Phase structure of `ReadSession::run`:**
  1. `sync_host_state(&mut self, output)` — handles choosing-exit check, `refresh_preferences` reset, live `active_keymap` switches, and `notifications` (including OSC 133 `I` marker).
  2. `render_frame(&mut self, viewport, output) -> io::Result<FrameStep>` — tracks multiline `prompt_count` / `prompt_open`, renders prompt & `redraw_primary`, highlights + selection, menu `program_rows` (handling `choosing_value` error vs stock fallback), prefix/vi-delete hints, `display.draw`, and `editing_map`. Returns the active `BindingMap` and `can_suggest` flag, or signals loop restart/error.
  3. `poll_pending_menu_lifecycle(&mut self) -> io::Result<bool>` — preserves the exact 5 ms poll wait when `menu.lifecycle` is non-empty and a menu `update` callback is pending (buffering non-interrupt keys with their `ready` flag).
  4. `next_key_event(&mut self, map, viewport, output) -> io::Result<DispatchStep>` — runs the `'dispatch` loop: chord expiration, `buffered_input` / `read_event_until(deadline)`, `Event::Tick` completion/picker polling, programmable menu dispatch (`handle_menu_dispatch`), and binding/action dispatch (`handle_binding_dispatch` + `execute_action_effect`).
  5. Overlay & base key handlers — dedicated small methods:
     - `handle_picker_event(&mut self, event, output)`
     - `handle_control_event(&mut self, event, output)` (`Ctrl-Z` suspend, `Interrupt`, `End`)
     - `handle_search_event(&mut self, event)`
     - `handle_stock_menu_event(&mut self, event)`
     - `handle_editing_event(&mut self, event, can_suggest, output)`
- **Kill-ring handback invariant:** `ReadSession` moves `editor.kill_ring` into `state.kill_ring` at startup and writes `state.kill_ring` back to `editor.kill_ring` on normal exit paths (preserving the exact existing behavior on `Submitted`, `Interrupted`, `Rejected`, and `Eof`, while not clobbering `self.kill_ring` when `choosing` exits early — wait: check `choosing` early return at `src/editor/mod.rs:978-981` and `picker::Effect::Selected` at `:1772-1775`: those return directly without touching `self.kill_ring` because `choose_preference`/`preview_menu` run on a fresh `Editor::new(...)`; preserving exact exit semantics or restoring `kill_ring` cleanly in `Drop` is even safer since `choose_preference` creates a disposable `Editor` whose `kill_ring` is empty anyway — restoring in `Drop` guarantees `editor.kill_ring` is never lost even on an `Err` return!).
  - *Design call:* Restore `self.editor.kill_ring = std::mem::take(&mut self.state.kill_ring)` in `ReadSession`'s cleanup path / `Drop` — strictly preserves normal exits (where `state.kill_ring` already holds the updated kill ring) and prevents losing the kill ring on early I/O errors, with zero effect on disposable `Editor::new` picker calls.

---

## 5. Constraints & Invariants

1. **Zero new Cargo dependencies:** `Cargo.toml` and `Cargo.lock` remain untouched.
2. **Untouched WASM parser seam:** `src/core/syntax.rs` remains untouched; `cargo check --locked --manifest-path explainer/lab/Cargo.toml` passes.
3. **Zero library dependency cycles:** `tests/module_graph.rs` passes with zero cycles and unchanged layer boundaries (`editor` remains Layer 6 with zero incoming internal edges; all new editor files live under `src/editor/` and all new session files live under `src/session/`).
4. **Unchanged public API:** `rcrs::editor::{Editor, Hooks, State, Keymap, Mode, Prompt, Validation, Outcome, BindingRun, Highlight, ...}` keep identical paths and signatures.
5. **Exact behavioral preservation:**
   - All existing tests pass (`cargo test --locked -- --test-threads=1`, `cargo test --locked`, `tests/run-rakitzis.sh target/debug/rcrs`).
   - All 62 PTY integration tests in `tests/editor.rs` pass unmodified.
   - New focused unit tests verify extracted components directly without PTYs:
     - `session::menu_host` unit tests (idempotent `open`, 1 MiB snapshot rejection, unknown menu function error, `cancel` vs `close`).
     - `session::completion_host` unit tests (`picker_binding` shadowing rules, `preference_completions` for `config browse`/`set`, `cancel` clearing state).
     - `session::prompt_host` unit tests (`reset` vs `clear_captures`, `redraw_primary` gating).
     - `editor::actions` unit tests (`apply_editor_action` effects, `submit` complete/incomplete/pending/error & trailing backslash handling, `Cancel` overlay precedence).

---

## 6. Left to the Builder

- Exact helper method names, visibility (`pub(super)` vs private), and internal enum names (`FrameStep`, `DispatchStep`, etc.) inside `src/editor/read_loop.rs` and `src/session/*_host.rs`.
- Exact task sequencing and commit boundaries (recommended order: session hosts first in small green commits, then editor `state.rs` → `actions.rs` → `read_loop.rs`, finishing with unit tests and full verification).
- Whether `ReadSession`'s `output` parameter is passed explicitly as `&mut Option<io::StderrLock<'static>>` or wrapped in a small `LockedStderr` helper struct inside `read_loop.rs` (as long as stderr is unlocked across every `terminal.leave` / host callback / `terminal.resume` call).
