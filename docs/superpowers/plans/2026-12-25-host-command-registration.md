# Host Command Registration & Unified Builtin Hook Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Unify `Shell`'s host builtin hooks into a single reentrant `&[Argument]` handler, extract all host command registration and dispatch into a declarative registry (`src/session/commands.rs`), fix `whatis` and `help_catalog` parity drift, and lock in the invariants with automated tests.

**Architecture:** Task 1 aligns core `whatis` with `Shell::builtin` + `dispatch_data` via an `is_core_builtin` helper and moves `"menu"` into `NATIVE_SESSION` in `src/help_catalog.rs` (including `NATIVE_SESSION` in `session_doc` when structured data is enabled). Task 2 replaces `Shell`'s dual hooks (`self.hook` + `Structured::hook`) with one reentrant `Rc<dyn Fn(&mut Shell, &[Argument]) -> Option<i32>>`, introduces `src/session/commands.rs` to own host command declarations, availability, `handler_names`, and domain dispatch for both `Session::new` and `main::new_shell`, and migrates `src/completion/catalog.rs` to `set_builtin_handler`.

**Tech Stack:** Rust 2024 edition (`cargo test --locked`, `rustfmt --edition 2024`), existing `rcrs` library/binary crates, zero external crate additions.

**Spec:** `docs/superpowers/specs/2026-12-25-host-command-registration-design.md`

## Global Constraints

- Zero new Cargo dependencies (`Cargo.toml` and `Cargo.lock` untouched).
- `src/core/syntax.rs` untouched (`cargo check --locked --manifest-path explainer/lab/Cargo.toml` must pass).
- Zero library module dependency cycles (`tests/module_graph.rs` must pass).
- Preserve `-x` tracing, `invalid_functions`, flat string-vector projection (`theme define name $segments`, word-only commands), and classic-mode compatibility (`help` compatibility error message in classic interactive sessions).
- Never touch unrelated untracked files in the working tree; stage and commit only explicit task paths.
- Never call `Capture::start_menu` / `fork_single_threaded` inside parallel Cargo unit tests.

## Review Focus

1. **`builtin <host_cmd> $dict` and `builtin <host_cmd> $string_vec` under function shadowing:** Calling `builtin menu define sample $dict` or `builtin theme define sample $segments` when `fn menu`/`fn theme` shadows the command must bypass the user function, handle dicts directly, and still fall through to byte projection (while retaining `"builtin"` stripping) for flat string vectors. *(Pinned in Task 2)*
2. **Non-projectable structured value passed to a word-only host command (`bind {{a: 1}}`, `help {{a: 1}}`, `complete {{a: 1}}`):** Returning `None` from the unified hook must fall through to `byte_arguments(arguments)?` and raise the structured projection runtime error rather than panicking or searching `PATH`. *(Pinned in Task 2)*
3. **Classic interactive mode (`--rc-compat -i`) calling `help` vs. `whatis -b help`:** Running `help` must still print `"help: structured data is unavailable in rc compatibility mode"` and exit 1, while `whatis -b help` must not report `builtin help`. *(Pinned in Task 2)*
4. **Non-TTY interactive native session (`rcrs -i` over pipes, `terminal == false`) calling `config` or `whatis -b config`:** Neither word-form `config list` nor typed-form `config apply {{...}}` may invoke `Session::config_command` when `terminal == false`, and `whatis -b config` must not report `builtin config`. *(Pinned in Task 2)*
5. **Subshell hook isolation (`enter_subshell` with `!inherit_builtins`) vs. inherited subshell:** Clearing `self.hook` when `!inherit_builtins` must disable both word and structured host builtins in isolated subshells, while inherited subshells still invoke the reentrant unified hook cleanly. *(Pinned in Task 2)*

---

### Task 1: Core `whatis` Builtin Parity & `help_catalog` `menu` / `session_doc` Fixes

**Files:**
- Modify: `src/core/eval.rs` (`is_core_builtin` helper and `whatis`)
- Modify: `src/help_catalog.rs` (move `"menu"` from `NATIVE` to `NATIVE_SESSION`; update `session_doc`)
- Modify: `src/help.rs` (pass `shell.structured_data()` to `catalog::session_doc`)
- Test: `tests/help.rs` (batch `help menu` / `help config` `available: false`, plus `whatis -b` core builtin parity across dialects/modes)

**Interfaces:**
- Consumes: existing `Shell::builtin`, `Shell::is_library_command`, `Shell::dialect`, `Shell::structured_data`, `rcrs::help_catalog::{commands, session_doc}`.
- Produces:
  - `Shell::is_core_builtin(&self, name: &[u8]) -> bool` in `src/core/eval.rs`
  - `pub fn session_doc(name: &str, native: bool) -> Option<Doc>` in `src/help_catalog.rs`
  - `"menu"` in `NATIVE_SESSION` (absent from `commands(shell, false)` in batch mode, present in `commands(shell, true)` in native interactive mode, and discoverable with `available: false` via `session_doc(name, true)`).

- [ ] **Step 1: Write failing tests in `tests/help.rs`**

Add two integration tests to `tests/help.rs`:
1. `batch_help_marks_native_session_commands_menu_and_config_unavailable`:
   - Runs `rcrs --structured-data -c 'help menu |> :to json; help config |> :to json'`.
   - Asserts exit status 0 and parses both JSON lines: `menu["name"] == "menu"`, `menu["kind"] == "builtin"`, `menu["available"] == false`; `config["name"] == "config"`, `config["kind"] == "builtin"`, `config["available"] == false`.
   - Also checks `help list |> :to json` contains both `"menu"` and `"config"` with `available == false`.
2. `whatis_reports_core_builtins_accurately_across_dialects_and_modes`:
   - Runs batch Plan9Port native (`rcrs --dialect=plan9port --structured-data -c 'whatis -b true false rfork'`): asserts stdout is `"builtin true\nbuiltin false\nbuiltin rfork\n"`.
   - Runs batch Plan9Port classic (`rcrs --dialect=plan9port --rc-compat -c 'whatis -b true false rfork'`): asserts stdout is `"builtin true\nbuiltin false\nbuiltin rfork\n"`, and asserts `whatis -b umask` exits non-zero (not a Plan9Port builtin) and `whatis -b return` exits non-zero (not a classic Plan9Port builtin).
   - Runs batch Rakitzis classic (`rcrs --dialect=rakitzis --rc-compat -c 'whatis -b true false echo umask return'`): asserts all 5 print `builtin <name>`, and `whatis -b rfork` exits non-zero.
   - Uses `rcrs::core::{Dialect, Shell}` directly with `shell.set_terminal(None).unwrap()` (no fork/PTY): asserts `whatis -b jobs fg bg` succeeds when job control is enabled and fails when `set_terminal` was not called.

- [ ] **Step 2: Run the new tests to verify they fail**

Run:
```bash
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --test help batch_help_marks_native_session_commands_menu_and_config_unavailable whatis_reports_core_builtins_accurately_across_dialects_and_modes
```
Expected: FAIL (`menu` currently has `available: true`, `help config` fails with `unknown command config`, and batch `whatis -b true false rfork` fails).

- [ ] **Step 3: Implement `Shell::is_core_builtin`, move `"menu"` to `NATIVE_SESSION`, and update `session_doc`**

1. In `src/core/eval.rs`:
   - Add `fn is_core_builtin(&self, name: &[u8]) -> bool` matching `Shell::builtin` + `dispatch_data` 1:1:
     - Always: `b"cd" | b"eval" | b"exec" | b"exit" | b"flag" | b"wait" | b"shift" | b"whatis" | b"." | b"builtin" | b"true" | b"false"`
     - `self.dialect == Dialect::Plan9Port`: `b"rfork"`
     - `self.dialect == Dialect::Rakitzis`: `b"echo" | b"umask"`
     - `self.structured_data() || self.dialect == Dialect::Rakitzis`: `b"break" | b"continue" | b"return"`
     - `self.jobs.is_some()`: `b"jobs" | b"fg" | b"bg"`
     - `self.structured_data()`: `b"yield" | b"namespace" | b"import" | b"export" | b"pushd" | b"popd" | b"dirs" | b"set"` or `self.is_library_command(name)`
   - Simplify `whatis` (`src/core/eval.rs:2779-2812`) to check `show(b'b') && (self.hook.is_some() && self.handler_names.contains(name) || self.is_core_builtin(name))`.
2. In `src/help_catalog.rs`:
   - Move `doc("menu", "menu SUBCOMMAND [ARG ...]", "Configure or inspect programmable menu frontends.")` from `NATIVE` to `NATIVE_SESSION`.
   - Change `pub fn session_doc(name: &str) -> Option<Doc>` to:
     ```rust
     pub fn session_doc(name: &str, native: bool) -> Option<Doc> {
         SESSION
             .iter()
             .chain(JOBS)
             .chain(NATIVE_SESSION.iter().filter(move |_| native))
             .copied()
             .find(|entry| entry.name == name)
     }
     ```
3. In `src/help.rs`:
   - Update `describe` (`src/help.rs:484`) to call `name.to_str().and_then(|word| catalog::session_doc(word, shell.structured_data()))`.

- [ ] **Step 4: Run tests to verify Task 1 passes**

Run:
```bash
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --test help
```
Expected: PASS (all tests in `tests/help.rs` pass, zero compiler warnings).

- [ ] **Step 5: Commit Task 1**

```bash
/usr/bin/git add -- src/core/eval.rs src/help_catalog.rs src/help.rs tests/help.rs
/usr/bin/git commit -m "Align core whatis builtins and move menu to NATIVE_SESSION catalog" -- src/core/eval.rs src/help_catalog.rs src/help.rs tests/help.rs
```

---

### Task 2: Unified Reentrant `&[Argument]` Hook on `Shell` & Declarative `src/session/commands.rs` Registry

**Files:**
- Modify: `src/core/eval.rs` (unify `BuiltinHandler`, `set_builtin_handler`, `invoke_argument_builtin_handler`, `invoke_builtin_handler`; remove `set_reentrant_builtin_handler`)
- Modify: `src/core/eval/structured.rs` (remove `TypedHandler`, `Structured::hook`, `set_data_builtin_handler`; simplify `reset_subshell_data`; update `dispatch_data` for `builtin <name> $val` and early `Argument::Value` hook invocation)
- Modify: `src/completion/catalog.rs` (`set_data_builtin_handler` → `set_builtin_handler`)
- Create: `src/session/commands.rs` (declarative `HOST_COMMANDS`, `Availability`, `host_command_names`, `install_batch`, `install_session`, domain dispatch handlers, unit parity tests)
- Modify: `src/session.rs` (`pub(crate) mod commands;`, minimal `pub(super)` visibility for fields/helpers used by `commands.rs`, replace ~235 lines of inline dispatch in `Session::new` with `commands::install_session(&session, shell, terminal)`)
- Modify: `src/main.rs` (replace lines 430–438 in `new_shell` with `session::commands::install_batch(&mut shell)`)
- Test: `src/session/commands.rs` (unit tests for registry↔`help_catalog` parity across all 4 modes and `terminal = false` / classic `handler_names`)
- Test: `tests/host_commands.rs` (integration & library tests covering unified hook reentrancy, `builtin <cmd> $dict`, `builtin <cmd> $string_vec` under shadowing, non-projectable structured value errors on word-only commands, classic interactive `help` vs `whatis -b help`, non-TTY `config` / `whatis -b config`, subshell isolation, `-x` tracing on host builtins, and batch vs interactive `whatis -b menu`)

**Interfaces:**
- Consumes from Task 1: `Shell::is_core_builtin`, `rcrs::help_catalog::{commands, session_doc}` with `"menu"` in `NATIVE_SESSION`.
- Produces:
  - `Shell::set_builtin_handler(&mut self, handler: impl Fn(&mut Shell, &[Argument]) -> Option<i32> + 'static)` in `src/core/eval.rs`
  - `Shell::invoke_argument_builtin_handler(&mut self, arguments: &[Argument]) -> bool` (`pub(super)`) in `src/core/eval.rs`
  - `pub(crate) mod commands` in `src/session.rs` exporting:
    - `pub(crate) fn host_command_names(structured_data: bool, interactive: bool, terminal: bool) -> Vec<OsString>`
    - `pub(crate) fn install_batch(shell: &mut Shell)`
    - `pub(super) fn install_session(session: &Session, shell: &mut Shell, terminal: bool)`

- [ ] **Step 1: Write failing integration tests in `tests/host_commands.rs`**

Create `tests/host_commands.rs` with tests pinning the spec requirements and all 5 Review Focus items:
1. `unified_hook_supports_reentrant_structured_calls`:
   - Uses `rcrs::core::{Argument, Dialect, Shell}` + `rcrs::data::Value` directly with `shell.set_builtin_handler(...)` (testing the new `&[Argument]` signature!).
   - Registers a reentrant handler for `"outer"` (accepting a `Value::Dict` and calling `shell.run(b"inner {{nested: 2}}")`) and `"inner"` (accepting a `Value::Dict` and recording/yielding the nested value).
   - Asserts `outer {{top: 1}}` succeeds and returns the nested value cleanly without dropping/losing the hook.
2. `unified_hook_handles_builtin_shadow_with_dict_and_flat_vector_fallthrough`:
   - Uses `Shell::set_builtin_handler`: registers `"typed"` which handles `[Word("typed"), Value(Value::Dict(_))]` directly, returns `None` for `[Word("typed"), Value(Value::Vector(_))]`, and handles all-`Word` `[Word("typed"), Word("a"), Word("b")]` by yielding `"words:a,b"`.
   - Defines `fn typed { echo shadowed }`.
   - Asserts `builtin typed {{k: 1}}` bypasses `fn typed` and invokes the dict branch.
   - Asserts `items=(a b); builtin typed $items` bypasses `fn typed`, falls through to byte projection while retaining `"builtin"`, and invokes the word branch yielding `"words:a,b"`.
3. `detach_interactive_clears_unified_hook_for_structured_and_word_calls`:
   - Uses `Shell::set_builtin_handler` to register `"probe"` (accepting both word and dict arguments), verifies both `probe` and `probe {{a: 1}}` succeed before detaching.
   - Calls `shell.detach_interactive()` (which calls `enter_subshell(false)` without forking), then asserts both `probe` (word form) and `probe {{a: 1}}` (structured form) are no longer handled by the hook.
   - Also verifies in a subprocess (`rcrs --structured-data -i`, single-threaded) that a forked subshell (`` `{theme list} ``) inherits the unified hook cleanly.
4. `binary_builtin_menu_and_theme_bypass_function_shadow_with_dicts_and_vectors`:
   - Runs piped `rcrs --structured-data -i` with:
     - `fn menu { echo shadowed }; fn theme { echo shadowed }`
     - `builtin menu define custom {{presentation: panel}}` followed by `builtin menu list |> :to json` → asserts `"custom"` is registered and `"shadowed"` is never printed.
     - `segs=(cwd prompt); builtin theme define vec-theme $segs` and `builtin theme define dict-theme {{left: {{cwd}}}}` followed by `builtin theme list` → asserts both `"vec-theme"` and `"dict-theme"` appear and `"shadowed"` is never printed.
5. `word_only_host_commands_reject_non_projectable_values_with_projection_error`:
   - Runs piped `rcrs --structured-data -i` for `bind {{a: 1}}`, `complete {{a: 1}}`, and `help {{a: 1}}` (plus batch `rcrs --structured-data -c 'help {{a: 1}}'`).
   - Asserts each exits non-zero and stderr contains the structured projection error (not `not found`).
6. `classic_interactive_help_errors_while_whatis_omits_help`:
   - Runs piped `rcrs --rc-compat -i` with `whatis -b help` (asserts non-zero / not builtin) and `help` (asserts exit 1 and stderr contains `"help: structured data is unavailable in rc compatibility mode"`).
7. `non_tty_interactive_session_omits_config_in_word_typed_and_whatis_forms`:
   - Runs piped `rcrs --structured-data -i` (non-TTY, `terminal == false`) with `whatis -b config` (asserts not builtin), `config list` (asserts non-zero / not found, NOT preferences output), and `config apply {{'history.private': true}}` (asserts projection error rather than running `config_command`).
8. `batch_mode_omits_menu_from_whatis_and_interactive_preserves_x_trace`:
   - Runs `rcrs --structured-data -c 'whatis -b help; whatis -b menu'`: asserts `"builtin help"` appears and `menu` is reported `menu not found`.
   - Runs `rcrs --structured-data -i -x` with `theme list` (piped): asserts stderr contains the `-x` trace line `theme list`.

- [ ] **Step 2: Run the new tests to verify they fail (compile fail on new `set_builtin_handler` signature)**

Run:
```bash
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --test host_commands
```
Expected: FAIL to compile because `Shell::set_builtin_handler` still takes `&[OsString]`.

- [ ] **Step 3: Unify `Shell`'s builtin hook in `src/core/eval.rs`, `src/core/eval/structured.rs`, and `src/completion/catalog.rs`**

1. In `src/core/eval.rs`:
   - Change `type BuiltinHandler = Rc<dyn Fn(&mut Shell, &[OsString]) -> Option<i32>>;` to:
     ```rust
     type BuiltinHandler = Rc<dyn Fn(&mut Shell, &[Argument]) -> Option<i32>>;
     ```
   - Replace `set_builtin_handler` and `set_reentrant_builtin_handler` with:
     ```rust
     /// Register a reentrant host builtin handler receiving raw `Argument`s.
     pub fn set_builtin_handler(
         &mut self,
         handler: impl Fn(&mut Shell, &[Argument]) -> Option<i32> + 'static,
     ) {
         self.hook = Some(Rc::new(handler));
     }
     ```
   - Add `pub(super) fn invoke_argument_builtin_handler(&mut self, arguments: &[Argument]) -> bool`: clones `self.hook`, invokes `hook(self, arguments)`, calls `self.set_status(status)` on `Some(status)`, returns `result.is_some()`.
   - Update `invoke_builtin_handler(&mut self, name: &[u8], args: &[Bytes]) -> bool` to construct `Vec<Argument>` (`Argument::Word(OsStr::from_bytes(...).to_owned())`) and delegate to `self.invoke_argument_builtin_handler(&arguments)`.
   - Update `enter_subshell`: call `self.reset_subshell_data()` (since `self.hook = None` is already handled right above on line 476 when `!inherit_builtins`).
2. In `src/core/eval/structured.rs`:
   - Remove `type TypedHandler = ...;`, remove `hook: Option<TypedHandler>,` from `Structured`, remove `pub fn set_data_builtin_handler`, and simplify `pub(super) fn reset_subshell_data(&mut self)` (no `inherit_builtins` parameter).
   - In `dispatch_data(&mut self, arguments: &[Argument], ...)`:
     - Remove the old `state.hook.take()` block before `if command == b"builtin"`.
     - Inside `if command == b"builtin" && let Some((Argument::Word(name), rest)) = args.split_first()`: after `escaped_library_callable` and `yield`/`namespace`/`import`, add:
       ```rust
       if rest.iter().any(|arg| matches!(arg, Argument::Value(_)))
           && self.invoke_argument_builtin_handler(args)
       {
           return Ok(());
       }
       ```
     - After the direct `yield`/`namespace`/`import` match and right before `let words = byte_arguments(arguments)?;`, add:
       ```rust
       if arguments.iter().any(|arg| matches!(arg, Argument::Value(_)))
           && self.invoke_argument_builtin_handler(arguments)
       {
           return Ok(());
       }
       ```
3. In `src/completion/catalog.rs`:
   - Line 202: change `shell.set_data_builtin_handler(move |shell, words| {` to `shell.set_builtin_handler(move |shell, words| {`.

- [ ] **Step 4: Create `src/session/commands.rs` and wire `src/session.rs` and `src/main.rs`**

1. Create `src/session/commands.rs` containing:
   - `#[derive(Clone, Copy, Debug, Eq, PartialEq)] pub(crate) enum Availability { NativeAny, Session, NativeSession, NativeTerminalSession }` with `fn is_available(self, structured_data: bool, interactive: bool, terminal: bool) -> bool`.
   - `struct HostCommand { name: &'static str, availability: Availability, dispatch: fn(&Session, &mut Shell, &[Argument], bool) -> Option<i32> }` and `const HOST_COMMANDS: &[HostCommand]` listing all 8 host commands (`config`, `menu`, `theme`, `complete`, `bind`, `editor`, `tutorial`, `help`) once.
   - `pub(crate) fn host_command_names(structured_data: bool, interactive: bool, terminal: bool) -> Vec<OsString>` derived strictly from `HOST_COMMANDS`.
   - `pub(crate) fn install_batch(shell: &mut Shell)`: when `shell.structured_data()`, sets `shell.set_builtin_handler_names(host_command_names(true, false, false))` and installs the unified handler dispatching `"help"` (only when `word_args(rest)` is `Some`, calling `crate::help::command(shell, &words)`).
   - `pub(super) fn install_session(session: &Session, shell: &mut Shell, terminal: bool)`: sets `shell.set_builtin_handler_names(host_command_names(shell.structured_data(), true, terminal))` and installs one reentrant unified handler looking up `name` in `HOST_COMMANDS` (with the explicit classic-interactive `help` diagnostic preserved in `dispatch_help` when `word_args(rest)` is `Some`, while `host_command_names(false, true, _)` omits `"help"`).
   - Helper `fn word_args(args: &[Argument]) -> Option<Vec<OsString>>` returning `Some` iff every element is `Argument::Word`.
   - Domain dispatch functions (`dispatch_config`, `dispatch_menu`, `dispatch_theme`, `dispatch_complete`, `dispatch_bind`, `dispatch_editor`, `dispatch_tutorial`, `dispatch_help`) preserving exact behavior from `Session::new` (and enforcing `shell.structured_data() && terminal` on both typed and word `config` invocations).
   - `#[cfg(test)] mod tests` verifying:
     - `host_commands_match_help_catalog_across_all_modes`: iterates `(structured_data, interactive)` over all 4 combinations `(true, true), (true, false), (false, true), (false, false)` (using `Shell::new(Dialect::Plan9Port, ...)` with `set_structured_data(structured_data)`), verifies every `HOST_COMMANDS` entry active for `(structured_data, interactive, true)` is present in `rcrs::help_catalog::commands(&shell, interactive)`, and every `HOST_COMMANDS` entry inactive for `(structured_data, interactive, true)` is absent from `rcrs::help_catalog::commands(&shell, interactive)`.
     - `host_command_names_omits_config_without_terminal_and_help_in_classic_mode`: verifies `host_command_names(true, true, false)` omits `"config"` and includes `"menu"`/`"help"`, `host_command_names(false, true, true)` omits `"config"`/`"menu"`/`"help"` and includes `"bind"`/`"complete"`/`"editor"`/`"theme"`/`"tutorial"`, and `host_command_names(true, false, false)` is `["help"]`.
2. In `src/session.rs`:
   - Add `pub(crate) mod commands;`.
   - Change visibility to `pub(super)` on the `Session` fields/methods and helpers needed by `commands.rs` (`menus`, `themes`, `completions`, `previous_duration`, `keys`, `colors`, `config_command`, `open_preferences`, `configured_editor_mode`, `prompt_context`).
   - Replace the ~235 lines of `set_data_builtin_handler` + `set_builtin_handler_names` + `set_reentrant_builtin_handler` in `Session::new` with `commands::install_session(&session, shell, terminal);`.
   - Clean up any imports in `src/session.rs` that become unused (`ThemeAction`, etc.) so there are zero compiler warnings.
3. In `src/main.rs`:
   - In `new_shell`, replace the `if structured_data { shell.set_builtin_handler_names(...); shell.set_builtin_handler(...); }` block with `session::commands::install_batch(&mut shell);`.

- [ ] **Step 5: Run targeted tests, full verification suite, and `rustfmt` check**

Run:
```bash
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --test host_commands --test help --test keymaps --test module_graph
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --bin rcrs session::commands::tests
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked -- --test-threads=1
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" tests/run-rakitzis.sh target/debug/rcrs
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo check --locked --manifest-path explainer/lab/Cargo.toml
/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" rustfmt --edition 2024 --check src/core/eval.rs src/core/eval/structured.rs src/completion/catalog.rs src/help_catalog.rs src/help.rs src/session.rs src/session/commands.rs src/main.rs tests/help.rs tests/host_commands.rs
```
Expected: All unit tests, integration tests (serial and parallel), `tests/module_graph.rs`, Rakitzis `trip complete`, `explainer/lab` check, and `rustfmt --check` pass with zero failures and zero compiler warnings.

- [ ] **Step 6: Commit Task 2**

```bash
/usr/bin/git add -- src/core/eval.rs src/core/eval/structured.rs src/completion/catalog.rs src/session.rs src/session/commands.rs src/main.rs tests/host_commands.rs
/usr/bin/git commit -m "Unify Shell builtin hook and extract session::commands registry" -- src/core/eval.rs src/core/eval/structured.rs src/completion/catalog.rs src/session.rs src/session/commands.rs src/main.rs tests/host_commands.rs
```
