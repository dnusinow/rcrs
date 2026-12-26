# Host Command Registration & Unified Builtin Hook Design (M1)

**Date:** 2026-12-25
**Status:** Draft (pending user approval)
**Scope:** Architecture review finding M1 (Host builtin registration, unified `Shell` hook, and `help_catalog` / `whatis` parity)
**Depends on:** Slices 1–3 (`587d8568`, `7d3e9555`, `bc8fd600`, `5a10ce7f`)

---

## 1. Intent & Why

The core shell evaluator (`src/core/`) intentionally stays decoupled from interactive CLI features (`config`, `menu`, `theme`, `complete`, `bind`, `editor`, `tutorial`, `help`), relying on the binary to install host builtins. Today, however, that boundary is split across two different hooks on `Shell` and scattered across four registration/inventory sites:

1. **Two separate hooks on `Shell`:**
   - `self.hook` (`set_reentrant_builtin_handler` / `set_builtin_handler`): `Rc<dyn Fn(&mut Shell, &[OsString]) -> Option<i32>>`, reentrant, works in classic & native modes, supports `builtin <name>`, runs *after* byte projection.
   - `self.structured.hook` (`set_data_builtin_handler`): `Box<dyn FnMut(&mut Shell, &[Argument]) -> Option<i32>>`, **non-reentrant** (temporarily moved out via `state.hook.take()`), runs in native mode *before* byte projection and *before* `builtin <name>` prefix stripping (so `builtin config apply $dict` or `builtin menu define name $dict` fails when shadowed).
2. **Split command implementations in `Session::new`:** Every command that accepts structured values (`config`, `menu`, `theme`) is split across two closures in `src/session.rs` (~235 lines inline in `Session::new`), with a special `theme define` flat-string-vector fallthrough returning `None` from closure #1 to land in closure #2.
3. **Disconnected inventory & catalog drift:**
   - `Session::new` sets `shell.set_builtin_handler_names(crate::help::builtin_names(shell, true))` — dumping the entire help catalog (including core builtins like `cd`, `eval`, `:to`, `jobs`, `rfork`) into `Shell::handler_names` instead of deriving the host command list from what was actually registered.
   - `menu` is placed in `NATIVE` in `src/help_catalog.rs` instead of `NATIVE_SESSION`, even though `menu` is only registered in `Session::new` and does not exist in batch (`rcrs -c`) mode.
   - `Shell`'s own `whatis` builtin check in `src/core/eval.rs` omits `rfork` (Plan9Port) and `jobs`/`fg`/`bg` (when job control is active), relying accidentally on `Session::new` dumping the help catalog into `handler_names`.

This design unifies `Shell`'s host builtin hook into a single reentrant `&[Argument]` handler, moves all host command dispatch out of `Session::new` and `main::new_shell` into a declarative domain command registry (`src/session/commands.rs`), derives `handler_names` directly from registered host commands, fixes the `menu` catalog placement, and locks in dispatch-vs-catalog-vs-`whatis` parity with automated tests.

---

## 2. Goals, Non-Goals, and Anti-Goals

### Goals
1. **Single unified reentrant hook on `Shell`:** Replace `self.hook` (`&[OsString]`) + `self.structured.hook` (`&[Argument]`) and the three setters (`set_builtin_handler`, `set_reentrant_builtin_handler`, `set_data_builtin_handler`) with one reentrant hook `Rc<dyn Fn(&mut Shell, &[Argument]) -> Option<i32>>` via `Shell::set_builtin_handler` (plus `Shell::set_builtin_handler_names`).
2. **Preserve byte projection, `-x` tracing, `invalid_functions`, and fix `builtin <name>` for structured values:**
   - In native `dispatch_data`, invoke the unified hook early *only* when `arguments` contains at least one `Argument::Value(_)` — supporting both direct invocation (`config apply $dict`) and `builtin <name> ...` (`builtin config apply $dict`, stripping `"builtin"` first).
   - When a command wants byte-projected words (e.g., `complete`, `bind`, `help`, or `theme define name $string_vec` where `$string_vec` is a flat vector of strings/bytes), the handler returns `None`, letting `byte_arguments(arguments)?` project flat string vectors (or reject non-projectable dicts) and pass the projected words to `execute_projected` → `invoke_builtin_handler` → the **same** unified hook with `Argument::Word`s.
   - When all arguments are `Argument::Word` (native or classic mode), dispatch goes straight through `execute_projected` / `eval.rs` (`-x` tracing, `invalid_functions`, `builtin <name>`) → `invoke_builtin_handler` → the unified hook.
3. **One declarative host-command registry (`src/session/commands.rs`):**
   - Declare all 8 host commands (`config`, `menu`, `theme`, `complete`, `bind`, `editor`, `tutorial`, `help`) once with their name, availability rule, and domain handler function.
   - Move all ~235 lines of inline command dispatch out of `Session::new` and batch `help` wiring out of `main::new_shell` into `session::commands::{install_session, install_batch}`.
   - Derive `set_builtin_handler_names` directly from the registry for the active context (`structured_data`, `interactive`, `terminal`).
4. **Fix core `whatis` and `help_catalog` drift:**
   - Replace the ad-hoc `whatis -b` builtin match in `src/core/eval.rs` with a single `is_core_builtin(&self, name: &[u8]) -> bool` predicate that matches `Shell::builtin` + `dispatch_data` 1:1 — adding `true`, `false`, `rfork` (Plan9Port), and `jobs`/`fg`/`bg` (`self.jobs.is_some()`), and accurately gating `umask` (Rakitzis) and `break`/`continue`/`return` (`structured_data() || Rakitzis`). *(Builder-check call: including `true`/`false` preserves interactive `whatis true`/`whatis false` -> `builtin` and makes batch mode truthful too, since `Shell::builtin` always handles them.)*
   - Move `"menu"` from `NATIVE` to `NATIVE_SESSION` in `src/help_catalog.rs` so catalog availability matches runtime dispatch in batch vs. interactive mode.
   - Include `NATIVE_SESSION` in `catalog::session_doc()` (when `structured_data` is enabled) so batch `help menu`, `help config`, and `help list` discover interactive-only native commands with `available: false` (consistent with `bind`/`theme`/`editor`/`complete`/`tutorial`/`jobs`/`fg`/`bg`, instead of regressing `rcrs -c 'help menu'` to `unknown command menu`). *(Builder-check call: aligns `session_doc()` with `help::inventory()`, which already seeds names from `catalog::commands(shell, true)`.)*
5. **Automated parity tests:** Add tests verifying:
   - Registered host commands match `help_catalog` availability across all 4 modes (native/classic × interactive/batch) and every host command has an explicit catalog entry.
   - `whatis -b` reports active host and core builtins accurately (and omits inactive ones like `menu` in batch mode or `config` when non-TTY/classic).
   - `builtin <cmd> $structured_value` (e.g., `builtin menu define ... $dict` when `fn menu` shadows `menu`) and reentrant structured host calls work cleanly.

### Non-Goals
- **No plugin framework or dynamic command loading:** Keep `Shell`'s single closure hook mechanism (per M1's explicit guidance).
- **No broad `pub` → `pub(crate)` sweep across `src/lib.rs`:** `src/lib.rs` already documents `publish = false` and internal-library status from Slice 1.
- **No changes to preference internals (M2), standalone browsers, or `help_catalog::operation()` conversion summaries (06-maintainability).**
- **No user-visible behavior changes** other than the intentional fixes (`menu` accurately marked `NATIVE_SESSION` in `help_catalog`, batch `help list` / `help config` / `help menu` reporting `available: false` for interactive-only native commands via `session_doc`, batch `whatis` accurately reporting `true`/`false`/`rfork`/`jobs`/`fg`/`bg` as `builtin` to match actual dispatch, `builtin <host_cmd> $structured_value` working when shadowed, and reentrant structured host calls working).

### Anti-Goals
- Do **not** duplicate the help catalog's prose/usage/examples inside `src/session/commands.rs` — `commands.rs` owns dispatch & availability; `help_catalog.rs` owns documentation; tests cross-check that they stay in sync.
- Do **not** break `-x` trace printing, `invalid_functions` errors, or flat string-vector projection on word-oriented host commands (`complete`, `bind`, `theme define`, etc.).

---

## 3. Approaches Considered

| Approach | Description | Tradeoffs | Decision |
| --- | --- | --- | --- |
| **1. Registry Only (Keep 2 Shell Hooks)** | Extract `src/session/commands.rs` and derive `handler_names`, keeping `set_data_builtin_handler` and `set_reentrant_builtin_handler` separate on `Shell`. | Smaller diff in `src/core/`, but leaves `config`/`menu`/`theme` split across two closures, keeps `data_hook` non-reentrant, and leaves `builtin config apply $dict` broken. | Rejected |
| **2. Registry + Unified Reentrant `&[Argument]` Hook on `Shell`** | Collapse `Shell`'s two hooks into one reentrant `Rc<dyn Fn(&mut Shell, &[Argument]) -> Option<i32>>`, extract `src/session/commands.rs` with one handler per domain command, derive `handler_names`, fix `whatis` (`rfork`/`jobs`/`fg`/`bg`) and `help_catalog` (`menu` → `NATIVE_SESSION`), and cross-check in tests. | One hook field/setter on `Shell`, one handler per host command, fixes `data_hook` reentrancy and `builtin <cmd> $dict`, zero `tests/` callers to break, tiny 1-line migration in `completion/catalog.rs`. | **Selected** |
| **3. Approach 1 + Full `src/lib.rs` Visibility Audit & Prose Contract Doc** | Also narrow every `pub` item in `src/lib.rs` not used by `tests/` and write an extension-stability spec doc. | Conflates host-command modularity with a repo-wide visibility sweep. | Rejected for this slice |

---

## 4. Target Architecture

### 4.1 Unified Builtin Hook in `src/core/`

#### `src/core/eval.rs`
- Replace `type BuiltinHandler = Rc<dyn Fn(&mut Shell, &[OsString]) -> Option<i32>>;` with:
  ```rust
  type BuiltinHandler = Rc<dyn Fn(&mut Shell, &[Argument]) -> Option<i32>>;
  ```
- Replace `set_builtin_handler` and `set_reentrant_builtin_handler` with a single method:
  ```rust
  pub fn set_builtin_handler(
      &mut self,
      handler: impl Fn(&mut Shell, &[Argument]) -> Option<i32> + 'static,
  ) {
      self.hook = Some(Rc::new(handler));
  }
  ```
- Keep `pub fn set_builtin_handler_names(&mut self, names: Vec<OsString>)`.
- Add `pub(super) fn invoke_argument_builtin_handler(&mut self, arguments: &[Argument]) -> bool`:
  ```rust
  pub(super) fn invoke_argument_builtin_handler(&mut self, arguments: &[Argument]) -> bool {
      let Some(hook) = self.hook.clone() else {
          return false;
      };
      let result = hook(self, arguments);
      if let Some(status) = result {
          self.set_status(status);
      }
      result.is_some()
  }
  ```
- Update `invoke_builtin_handler(&mut self, name: &[u8], args: &[Bytes]) -> bool` to build `Vec<Argument::Word(...)>` and call `self.invoke_argument_builtin_handler(&arguments)`.
- Update `whatis` (`src/core/eval.rs:2780-2812`) to call a helper `fn is_core_builtin(&self, name: &[u8]) -> bool` matching `Shell::builtin` + `dispatch_data` 1:1:
  - Always: `cd`, `eval`, `exec`, `exit`, `flag`, `wait`, `shift`, `whatis`, `.`, `builtin`, `true`, `false`
  - `self.dialect == Dialect::Plan9Port`: `rfork`
  - `self.dialect == Dialect::Rakitzis`: `echo`, `umask`
  - `self.structured_data() || self.dialect == Dialect::Rakitzis`: `break`, `continue`, `return`
  - `self.jobs.is_some()`: `jobs`, `fg`, `bg`
  - `self.structured_data()`: `yield`, `namespace`, `import`, `export`, `pushd`, `popd`, `dirs`, `set`, or `self.is_library_command(name)`
  (Host builtins continue to be checked via `self.hook.is_some() && self.handler_names.contains(name)`.)

#### `src/core/eval/structured.rs`
- Remove `hook: Option<DataBuiltinHandler>` from `StructuredState`, remove `type DataBuiltinHandler`, remove `pub fn set_data_builtin_handler`, and remove `state.hook = None;` from `reset_subshell_data` (`enter_subshell` in `eval.rs` already clears `self.hook = None` when `!inherit_builtins`!).
- In `dispatch_data(&mut self, arguments: &[Argument], ...)`:
  - Keep user-function (`call_data_name`) and namespace lookup first.
  - Keep `builtin <name>` handling next:
    - `escaped_library_callable`
    - `yield` / `namespace` / `import`
    - When `args` contains an `Argument::Value(_)`, call `if self.invoke_argument_builtin_handler(args) { return Ok(()); }` (so `builtin config apply $dict`, `builtin menu define name $dict`, and `builtin theme define name $layout` bypass shadowed user functions!). Note: `args` here is already `[Argument::Word(name), rest..]` stripped of `"builtin"`, and if the hook returns `None`, execution falls through to `byte_arguments` → `execute_projected` → `eval.rs` `b"builtin"` as before!
  - Keep core structured builtins (`yield`, `namespace`, `import`) next.
  - When `arguments.iter().any(|arg| matches!(arg, Argument::Value(_)))`, call `if self.invoke_argument_builtin_handler(arguments) { return Ok(()); }`.
  - Otherwise (all `Argument::Word`, or hook returned `None` to request byte projection), fall through to `let words = byte_arguments(arguments)?; self.execute_projected(&words, tail, projection)` — preserving `-x` tracing, `invalid_functions`, `builtin <name>`, and flat-vector projection identically.

#### `src/completion/catalog.rs`
- Replace `shell.set_data_builtin_handler(move |shell, words| { ... })` at line 202 with `shell.set_builtin_handler(move |shell, words| { ... })`. (The closure already captures only `Rc<RefCell<_>>`, `Rc<Cell<_>>`, and owned values, so it already satisfies `Fn`!)

---

### 4.2 Declarative Host Command Registry (`src/session/commands.rs`)

Create **`src/session/commands.rs`** as the single owner of binary host command declarations and dispatch:

```rust
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Availability {
    /// Available in batch and session modes whenever structured data is enabled (`help`).
    NativeAny,
    /// Available in any interactive session, native or classic (`bind`, `complete`, `editor`, `theme`, `tutorial`).
    Session,
    /// Available in interactive sessions with structured data (`menu`).
    NativeSession,
    /// Available in interactive TTY sessions with structured data (`config`).
    NativeTerminalSession,
}
```

#### Registered host command table (`HOST_COMMANDS: &[HostCommand]`):
| Command | Availability | Typed values accepted? | Handler |
| --- | --- | --- | --- |
| `"config"` | `NativeTerminalSession` | Yes (`config apply/set/try ... $val`, plus word args & TTY `browse`) | `dispatch_config` |
| `"menu"` | `NativeSession` | Yes (`menu define NAME VALUE`, plus word subcommands) | `dispatch_menu` |
| `"theme"` | `Session` | Yes (`theme define NAME VALUE` unless flat string/bytes vector; plus word subcommands `context`/`licenses`/`list`/`browse`/`preview`/`use`/etc.) | `dispatch_theme` |
| `"complete"` | `Session` | Word-only (returns `None` on `Argument::Value` so `byte_arguments` projects or errors) | `dispatch_complete` |
| `"bind"` | `Session` | Word-only | `dispatch_bind` |
| `"editor"` | `Session` | Word-only | `dispatch_editor` |
| `"tutorial"` | `Session` | Word-only | `dispatch_tutorial` |
| `"help"` | `NativeAny` | Word-only (also catches classic interactive `help` to emit the existing compatibility error message while excluding `"help"` from classic `handler_names`) | `dispatch_help` |

#### Public helpers on `src/session/commands.rs`:
- `pub(crate) fn host_command_names(structured_data: bool, interactive: bool, terminal: bool) -> Vec<OsString>`:
  - Returns the exact sorted/table-order command names whose `Availability` matches `(structured_data, interactive, terminal)`.
  - Used directly for `shell.set_builtin_handler_names(...)` in BOTH `install_batch` and `install_session`!
- `pub(crate) fn install_batch(shell: &mut Shell)`:
  - When `shell.structured_data()` is true, sets `handler_names` via `host_command_names(true, false, false)` (`["help"]`) and installs the unified handler dispatching `"help"` (when all args are `Argument::Word`, delegating to `crate::help::command`).
- `pub(super) fn install_session(session: &Session, shell: &mut Shell, terminal: bool)`:
  - Sets `handler_names` via `host_command_names(shell.structured_data(), true, terminal)`.
  - Installs one reentrant unified handler dispatching by `args.first()` (`Argument::Word(name)`) to the matching domain handler function (`dispatch_config`, `dispatch_menu`, `dispatch_theme`, `dispatch_complete`, `dispatch_bind`, `dispatch_editor`, `dispatch_tutorial`, `dispatch_help`).
- Small helper `fn word_args(args: &[Argument]) -> Option<Vec<OsString>>`:
  - Returns `Some(words)` iff every `Argument` in `args` is `Argument::Word(w)`, else `None` (causing `dispatch_data` to run `byte_arguments(arguments)?` and re-invoke with projected `Argument::Word`s, or emit the standard runtime projection error on non-projectable values!).
- Exact behavior check for `dispatch_config`, `dispatch_menu`, `dispatch_theme`, `dispatch_help`:
  - **`dispatch_config`:** Active when `shell.structured_data() && terminal` (both typed and word forms — fixing the previous inconsistency where typed `config` ignored `&& terminal`). If all args are words and standalone TTY + (`[]` or `["browse", ..]`), opens `preferences_browser`; otherwise calls `session.config_command(shell, rest)`.
  - **`dispatch_menu`:** Active when `shell.structured_data()`. If `[Word("define"), Word(name), Value(layout)]`, calls `menus.define(name, layout)`. Otherwise requires `word_args(rest)?` and calls `menus.command(&words)`.
  - **`dispatch_theme`:** If `[Word("define"), Word(name), Value(layout)]` and `layout` is NOT a flat vector of `Value::String | Value::Bytes`, calls `themes.define_value(name, layout)`. Otherwise requires `word_args(rest)?` and runs `themes.command(&words)` + handles `ThemeAction::{None, Context, Licenses, List, Browse, Preview}`.
  - **`dispatch_help`:** Requires `word_args(rest)?`; calls `crate::help::session_command(...)` (preserving the classic-mode `"help: structured data is unavailable in rc compatibility mode"` diagnostic when called in a classic interactive session).

#### `src/help_catalog.rs` & `src/help.rs`
- Move `"menu"` from `NATIVE` to `NATIVE_SESSION` (`src/help_catalog.rs:230-250`) so `help_catalog` agrees with runtime availability (available in native interactive sessions, not in batch mode).
- Update `pub fn session_doc(name: &str, native: bool) -> Option<Doc>` (or check `shell.structured_data()` at the single call site in `src/help.rs:484`) to chain `SESSION`, `JOBS`, and `NATIVE_SESSION.iter().filter(move |_| native)` so batch `help menu`, `help config`, and `help list` list interactive-only native commands with `available: false` (matching `bind`, `theme`, `editor`, `complete`, `tutorial`, `jobs`, `fg`, `bg`).

#### `src/main.rs` & `src/session.rs`
- `src/main.rs::new_shell`: replace lines 430–438 with `session::commands::install_batch(&mut shell);`.
- `src/session.rs::Session::new`: replace the ~235 lines of `set_data_builtin_handler` + `set_builtin_handler_names` + `set_reentrant_builtin_handler` with `commands::install_session(&session, shell, terminal);`.
- Note on `src/help.rs::builtin_names`: still used by `src/session/completion_host.rs` to provide command-position builtin completion candidates (all core + session builtins from `help_catalog`); keep `crate::help::builtin_names` intact for completion!

---

## 5. Constraints & Invariants

1. **Zero new Cargo dependencies:** `Cargo.toml` and `Cargo.lock` untouched.
2. **Untouched WASM parser seam:** `src/core/syntax.rs` untouched; `cargo check --locked --manifest-path explainer/lab/Cargo.toml` passes.
3. **Zero library module dependency cycles:** `tests/module_graph.rs` passes with zero cycles and unchanged layer boundaries.
4. **Full parity tests:**
   - Unit tests in `src/session/commands.rs`:
     - Cross-check `HOST_COMMANDS` against `rcrs::help_catalog::commands` across all 4 modes (`(native/classic) × (interactive/batch)`): every active host command (for `terminal = true`) exists in `help_catalog`, and no host command appears in `help_catalog` for a mode where it is not registered (`menu` absent in batch mode, `help` present in native batch + interactive, `config`/`menu` present only in native interactive, `bind`/`complete`/`editor`/`theme`/`tutorial` present in both native and classic interactive).
     - Verify `host_command_names` omits `config` when `terminal == false` and omits `help` when `structured_data == false`.
   - Core/integration tests:
     - `builtin <host_cmd> $structured_value` works when `<host_cmd>` is shadowed by a shell function (e.g., `fn menu { ... }; builtin menu define sample $def`).
     - Reentrant structured host call works (a structured host builtin triggering shell evaluation that invokes another structured host builtin).
     - `whatis -b` reports `true`, `false`, `rfork` (Plan9Port), `jobs`/`fg`/`bg` (when job control active), and active host builtins (`bind`, `editor`, `help`, `menu`, `theme`, `complete`, `tutorial`), while omitting `menu` in batch `rcrs -c`.
     - Batch `rcrs -c 'help menu |> :to json'` and `rcrs -c 'help config |> :to json'` succeed and report `available: false` (matching `bind`/`theme`).
     - Existing `theme define` with both a dict AND a flat string vector (`$segments`) continues to work identically.
     - Existing `-x` tracing on word-only host builtins continues to work identically.
5. **Verification baseline:** `cargo test --locked -- --test-threads=1`, `cargo test --locked`, `tests/run-rakitzis.sh target/debug/rcrs`, `cargo check --locked --manifest-path explainer/lab/Cargo.toml`, and `rustfmt --edition 2024 --check` all pass with zero warnings.

---

## 6. Left to the Builder

- Exact internal helper names and module organization inside `src/session/commands.rs` (single file vs. tiny sub-helpers).
- Exact task/commit breakdown (recommended: Task 1 unifies `Shell`'s hook + updates `whatis` + `completion/catalog.rs`; Task 2 creates `src/session/commands.rs`, wires `Session::new` and `main::new_shell`, moves `menu` to `NATIVE_SESSION` in `help_catalog.rs`, and adds the parity/reentrancy/`builtin`-shadow tests).
- Making the minimal `pub(super)` field/helper visibility adjustments on `Session` (`colors`, `config_command`, `open_preferences`, `previous_duration`, `keys`, `themes`, `menus`, `completions`) needed by `src/session/commands.rs`.
