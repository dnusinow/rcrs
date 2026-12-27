# Interactive Ctrl-C Unwinding (`FG-01`) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make interactive `Ctrl-C` (`SIGINT`) reliably unwind any running shell code, capture, wait, pipeline, or structured callback back to the prompt with full resource/terminal cleanup and POSIX XCU 2.11 interactive signal semantics.

**Architecture:** Extract a unified, async-signal-safe self-pipe signal coordinator (`src/jobs/interrupt.rs`) owned by `Shell` when interactive mode is enabled, unifying default interactive `SIGINT` unwinding, POSIX interactive ignores (`SIGQUIT`, `SIGTERM`, `SIGTSTP`/`SIGTTIN`/`SIGTTOU`), user signal traps and empty-body `SIG_IGN` ignores (`fn sig... {}`), local-tail byte pipelines (`PipelineScope`), and interruptible waits (`WaitScope`). Wire evaluator-wide interrupt checks, `$status`-preserving trap dispatch, Zsh/classic-`rc` Option 2 WCE foreground handling, and RAII/teardown cleanup across `src/core/eval.rs`, `src/core/process.rs`, `src/core/eval/structured.rs`, `src/session.rs`, and `src/main.rs`, then lock all 15 scenarios in `tests/interrupt.rs`.

**Tech Stack:** Rust (`rcrs` crate), POSIX `libc` (`sigaction`, `poll`, `waitpid`, `tcgetpgrp`, `tcsetattr`, `forkpty`/`openpty`), `rcrs::unix` syscall wrappers, Cargo integration tests.

**Spec:** `docs/superpowers/specs/2026-12-26-interactive-interrupt-unwinding-design.md`

## Global Constraints

- **Module graph (`tests/module_graph.rs`):** Zero library dependency cycles; `data` remains a Layer 0 leaf; `editor` remains a Layer 6 top module; zero non-test `crate::` or outer `super::` references in `src/core/syntax.rs` and `src/core/syntax/layout.rs`.
- **WASM lab check:** `cargo check --locked --manifest-path explainer/lab/Cargo.toml` must pass with zero warnings.
- **Single-threaded fork safety:** Never call `fork_single_threaded` inside multi-threaded Cargo unit tests; test forked and PTY behavior via isolated subprocess/PTY integration tests.
- **Async-signal safety:** Signal handlers may touch only lock-free atomics and async-signal-safe syscalls (`write`, `kill`, `errno` save/restore).
- **FD hygiene:** Wakeup pipe descriptors must be `FD_CLOEXEC`, nonblocking, relocated away from user redirection targets via `reserve_interrupt_descriptors`, and closed/reset in every forked child.
- **Clean test environment:** Run Cargo/tests with `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}"` so host `RCRS_DIALECT` does not leak; verify with `cargo test --locked -- --test-threads=1` and `tests/run-rakitzis.sh target/debug/rcrs`.
- **Platform parity:** Must compile and pass on both macOS (arm64/x86_64) and Linux (x86_64/arm64).
- **Git hygiene:** Never stage, modify, or delete unrelated untracked files in the working tree; always pass explicit paths to `git add -- <paths>`.

## Review Focus

1. **Stale `SIGINT` while idle at the prompt (`Session::edit`):** An external `kill -INT $rcrs_pid` received while `Editor::read` is idle in raw mode must not spuriously abort the next command submitted on Enter. *(Pinned in Task 4)*
2. **Direct signal-handler transitions and builtin refs (`fn sigint {}` ↔ `fn sigint { ... }` ↔ `fn sigint`, plus `fn sigint = :ref true`):** Redefining directly between `SIG_IGN` and a catching trap without deleting first must update the kernel `sigaction`, and binding a library builtin ref (`Command::List([])` placeholder with `builtin: Some(_)`) must register a trap rather than `SIG_IGN`. *(Pinned in Tasks 1 & 3)*
3. **Nested pipeline scope teardown and deduplicated `fn sigint`:** Dropping `PipelineScope` after `true | /bin/sleep 10` must leave the outer interactive `SIGINT` handler intact for subsequent `while (true) true`, and `PipelineRelay` + WCE must invoke `fn sigint` once (not twice) per `Ctrl-C`. *(Pinned in Tasks 1 & 5)*
4. **Trap `$status` preservation inside conditional tests:** `fn sigint { echo caught }; if ({ /bin/sleep 10 }) echo WRONG` must print `caught` and restore the `SIGINT` failure `$status` so `echo WRONG` never runs. *(Pinned in Tasks 2 & 5)*
5. **Repeated interrupts and temporary assignment restoration:** Two consecutive `Ctrl-C` interrupts (including `x=temp /bin/sleep 10`) must leave `flow == Flow::Normal`, restore `x` while preserving `$status` as `SIGINT`, and leave zero leaked FDs or zombie children. *(Pinned in Tasks 2 & 5)*

---

## File Map

- **Create:** `src/jobs/interrupt.rs` — Unified async-signal-safe signal coordinator, ref-counted self-pipe, `InteractiveGuard`, `PipelineScope`, `WaitScope`, `SignalAction`, child signal reset, and interruptible `poll` helpers.
- **Modify:** `src/jobs.rs` — Wire `mod interrupt;` and re-exports; update `Launch::in_child` (`SIGTERM` reset + `USER_IGNORED`/pre-shell `SIG_IGN` preservation), `Jobs::wait` (`WaitScope` + interruptible `waitpid`), `ForegroundPipeline::wait_stage` / `Jobs::finish_pipeline`, and `PipelineRelay::start`.
- **Modify:** `src/core/process.rs` — Add `wait_interruptible` and `Children::wait_interruptible`; wire `read_pipeline_input` to `jobs::wait_for_interruptible_input`.
- **Modify:** `src/core/eval.rs` — Add interactive lifecycle (`Shell::set_interactive`, `clear_interactive_interrupt`, `dispatch_pending_traps`), unified `set_signal_handler` (`SignalAction`), `check_interrupt` / `trigger_interrupt`, `$status`-preserving `dispatch_signal_traps`, WCE `handle_foreground_sigint`, loop/expansion checks, interrupt- & trap-aware `capture` and `wait`, `substitutions` teardown on interrupt, non-job-control `Command::Background` `SIG_IGN`, `utility_depth` in `run_foreground_utility`, and child reset in `enter_subshell`.
- **Modify:** `src/core/eval/structured.rs` — Update `name_callable` (`SignalAction::Ignore` vs `Trap` checking `function.builtin.is_none()`), `eval_data_pipe`, `apply_byte_result`, `callback` + `structured_builtin` unwind sentinel, and `:read` (`read_document` untrapped interrupt vs user trap abort).
- **Modify:** `src/main.rs`, `src/session.rs`, `src/session/capture.rs`, `src/session/completion_worker.rs` — Enable `shell.set_interactive(true)?` before `session.startup`; clear stale idle `INTERACTIVE_INT` before `Session::evaluate`; handle `SIGINT` and traps cleanly in `ScriptStdin` + `Session::read`; call `rcrs::jobs::reset_interrupt_in_child()` in `Capture::spawn` and `CompletionWorker::start`.
- **Create:** `tests/interrupt.rs` — Isolated subprocess unit tests and full 15-scenario macOS/Linux PTY regression matrix.

---

### Task 1: Unified Signal & Self-Pipe Coordinator (`src/jobs/interrupt.rs` and `src/jobs.rs`)

**Files:**
- Create: `src/jobs/interrupt.rs`
- Modify: `src/jobs.rs`
- Test: `tests/jobs.rs`

**Interfaces:**
- Consumes: `crate::unix::{pipe_cloexec, set_nonblocking, dup_above_cloexec, waitpid_once, waitpid_retry, kill_process, kill_process_group, reap_blocking}`
- Produces (publicly re-exported from `rcrs::jobs`):
  - `pub enum SignalAction { Default, Ignore, Trap }`
  - `pub struct InteractiveGuard` (created via `InteractiveGuard::install(job_control: bool) -> io::Result<Self>`, disarmed in children via `pub fn disarm(&mut self)`)
  - `pub struct PipelineScope` (created via `PipelineScope::install() -> io::Result<Self>`)
  - `pub struct WaitScope` (created via `WaitScope::install() -> io::Result<Self>`)
  - `pub fn set_user_signal(signal: i32, action: SignalAction) -> io::Result<()>`
  - `pub fn restore_user_signals()` (restores pre-shell `sigaction` for user-installed handlers on `Shell::drop`)
  - `pub fn is_user_ignored(signal: i32) -> bool`
  - `pub fn is_sigint_trapped() -> bool`
  - `pub fn take_interactive_interrupt() -> bool`
  - `pub fn peek_interactive_interrupt() -> bool`
  - `pub fn clear_interactive_interrupt()`
  - `pub fn pipeline_interrupt() -> Option<i32>`
  - `pub fn queue_trap_signal(signal: i32)`
  - `pub fn has_pending_traps() -> bool`
  - `pub fn peek_pending_trap() -> Option<i32>`
  - `pub fn take_pending_traps() -> usize`
  - `pub fn wait_for_interruptible_input(fd: RawFd) -> io::Result<()>`
  - `pub fn wait_for_interrupt_event() -> io::Result<()>`
  - `pub fn reserve_interrupt_descriptors(fds: &[RawFd], minimum: RawFd) -> io::Result<()>`
  - `pub fn reset_interrupt_in_child()`

- [ ] **Step 1: Write failing isolated subprocess tests in `tests/jobs.rs`**

Add isolated-subprocess tests (following the existing `RCRS_ISOLATED_JOBS_PTY` pattern in `tests/jobs.rs`, never calling `fork` in multi-threaded runs):
1. `interrupt_coordinator_nests_pipeline_scope_and_signal_transitions_without_clobbering`:
   - Install `InteractiveGuard::install(true)`.
   - Verify `SIGINT` sets `take_interactive_interrupt()` on `raise(SIGINT)` and does not kill the process; verify `SIGQUIT` and `SIGTERM` are `SIG_IGN` (`raise(SIGQUIT)` and `raise(SIGTERM)` do not kill the process).
   - Install and drop `PipelineScope::install()`: verify `raise(SIGINT)` *after* dropping `PipelineScope` still sets `take_interactive_interrupt()` (outer handler not clobbered; Review Focus #3).
   - Transition `set_user_signal(SIGINT, SignalAction::Ignore)` → `raise(SIGINT)` leaves `take_interactive_interrupt() == false` and `take_pending_traps() == 0` → transition directly to `SignalAction::Trap` (without deleting first; Review Focus #2) → `raise(SIGINT)` sets `(1 << SIGINT)` in `take_pending_traps()` → transition to `SignalAction::Default` → `raise(SIGINT)` sets `take_interactive_interrupt() == true` (never `SIG_DFL` death).
2. `launch_in_child_preserves_user_ignored_signals_and_resets_interactive_defaults`:
   - Install `InteractiveGuard::install(true)` and `set_user_signal(SIGINT, SignalAction::Ignore)`.
   - Fork a child via `Launch::in_child()` that queries `sigaction` for `SIGINT`, `SIGQUIT`, `SIGTERM`, `SIGTSTP`, `SIGTTIN`, `SIGTTOU`: assert `SIGINT` stays `SIG_IGN`, while `SIGQUIT`, `SIGTERM`, `SIGTSTP`, `SIGTTIN`, `SIGTTOU` reset to `SIG_DFL`.
3. `jobs_wait_wakes_immediately_on_interactive_sigint_leaving_background_job_alive`:
   - Install `InteractiveGuard::install(false)`, start a background sleeper job (`sleep 30`), schedule a short child/alarm to send `SIGINT` to parent PID after 50ms, call `jobs.wait(None)`.
   - Assert `jobs.wait(None)` returns `Err(e)` with `e.kind() == io::ErrorKind::Interrupted`, `peek_interactive_interrupt() == true`, and `jobs.active_count() == 1` (background child still alive; clean it up with `SIGKILL` + reap before exiting).

- [ ] **Step 2: Run the new tests to verify they fail**

Run: `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --test jobs -- --test-threads=1`
Expected: FAIL to compile (`InteractiveGuard`, `PipelineScope`, `SignalAction`, etc. do not exist yet).

- [ ] **Step 3: Create `src/jobs/interrupt.rs` implementing the unified signal & self-pipe coordinator**

Implement the exact state machine and interfaces specified in the design doc Section 1:
- Lock-free atomics: `INTERACTIVE_ACTIVE: AtomicBool`, `INTERACTIVE_JOB_CONTROL: AtomicBool`, `INTERACTIVE_INT: AtomicBool`, `SIGINT_TRAPPED: AtomicBool`, `USER_IGNORED: AtomicUsize`, `PIPELINE_DEPTH: AtomicUsize`, `PIPELINE_SIGNAL: AtomicI32`, `PENDING_TRAPS: AtomicUsize`, `WAKE_READ: AtomicI32`, `WAKE_WRITE: AtomicI32`.
- Single-threaded coordinator table (`RefCell` in a `thread_local!` or `Mutex`-free cell—use `std::sync::Mutex` or `thread_local!` since `rcrs` shell evaluation is single-threaded and `Mutex` avoids `unsafe static mut` while staying off the signal-handler path!) storing:
  - `original_actions: HashMap<i32, libc::sigaction>` — records each signal's pre-shell `sigaction` at most once (so we know whether a signal was pre-shell `SIG_IGN`!).
  - `pre_shell_ignored: AtomicUsize` — bitmask of signals whose original pre-shell `sa_sigaction == libc::SIG_IGN`, readable in async-signal-safe `Launch::in_child` and `reset_interrupt_in_child`.
  - `user_signals: HashMap<i32, SignalAction>` — active user `Trap`/`Ignore` entries.
  - `wakeup_refs: usize` — refcount for opening/closing `WAKE_READ`/`WAKE_WRITE` (only closed when `wakeup_refs` drops to 0).
  - `sigchld_refs: usize` and `saved_sigchld: Option<libc::sigaction>` — refcounted `SIGCHLD` wakeup installation shared cleanly between `PipelineScope` and `WaitScope`.
- Single `extern "C" fn unified_signal_handler(signal: i32)` touching only atomics, `errno_location()`, and `libc::write(WAKE_WRITE, ...)`.
- `reconcile_signal(signal: i32) -> io::Result<()>`: computes the exact desired kernel disposition for `signal` from `(user_signals, INTERACTIVE_ACTIVE, INTERACTIVE_JOB_CONTROL, PIPELINE_DEPTH, sigchld_refs)` and applies `sigaction` (without `SA_RESTART`) or `SIG_IGN` or original saved `sigaction`. Because every guard/transition calls `reconcile_signal`, `InteractiveGuard`, `PipelineScope`, `WaitScope`, and `set_user_signal` can never clobber one another regardless of nesting or transition order!
- `wait_for_interruptible_input(fd: RawFd) -> io::Result<()>`: if `WAKE_READ >= 0`, `poll([WAKE_READ, fd], -1)`, returning `Err(ErrorKind::Interrupted)` immediately if `should_interrupt_wait()` (`pipeline_interrupt().is_some() || peek_interactive_interrupt() || has_pending_traps()`).
- `wait_for_interrupt_event() -> io::Result<()>`: drains/polls `WAKE_READ` once for interruptible `waitpid` loops, returning `Err(ErrorKind::Interrupted)` if `should_interrupt_wait()`.
- `reset_interrupt_in_child()`: snapshots `user_ignored | pre_shell_ignored`, clears all atomics and `WAKE_READ`/`WAKE_WRITE` (closing the inherited FDs and resetting coordinator table state in the child), resets any signal whose handler is `unified_signal_handler` to `SIG_DFL`, and resets interactive-default ignored signals (`SIGQUIT`, `SIGTERM`, `SIGTSTP`, `SIGTTIN`, `SIGTTOU`) to `SIG_DFL` only when NOT in `user_ignored | pre_shell_ignored`.
- `child_should_preserve_ignore(signal: i32) -> bool`: returns `true` iff `(USER_IGNORED | PRE_SHELL_IGNORED)` has bit `(1 << signal)` set.

- [ ] **Step 4: Wire `src/jobs.rs` to `mod interrupt;`**

Update `src/jobs.rs`:
- Declare `mod interrupt;` and `pub use interrupt::{...};` for all produced items. Remove the old duplicated `PIPELINE_SIGNAL`, `WAKE_READ`, `WAKE_WRITE`, `interrupt_pipeline`, `PipelineInterrupt`, `reset_pipeline_interrupt_in_child`, `wait_for_pipeline_input`, `reserve_interrupt_descriptors` definitions from `src/jobs.rs` (keeping `PipelineRelay` and `relay_signal` in `src/jobs.rs`, calling `interrupt::reset_interrupt_in_child()` inside `PipelineRelay::start`).
- Update `Launch::in_child`: include `libc::SIGTERM` in the reset list alongside `SIGINT`, `SIGQUIT`, `SIGTSTP`, `SIGTTIN`, `SIGTTOU`, `SIGPIPE`, and skip resetting any signal where `interrupt::child_should_preserve_ignore(signal)` is true (always resetting `SIGPIPE` to `SIG_DFL`). Also snapshot `child_should_preserve_ignore` *before* `reset_interrupt_in_child()` if `in_child` runs after `enter_subshell`—specifically, capture `preserve_ignore: usize` in `Launch` at `prepare_group_launch` time (in the parent before `fork`) so even if `enter_subshell` resets `USER_IGNORED` first, `Launch::in_child` still knows the exact parent `USER_IGNORED | PRE_SHELL_IGNORED` mask!
- Update `Jobs::wait`: install `WaitScope::install()?`; in `Job::wait_until_stopped_or_done_interruptible(&mut self)`, loop using `waitpid_once(target, WUNTRACED | WCONTINUED | WNOHANG)` → if `None`, call `interrupt::wait_for_interrupt_event()?` → retry. On `Interrupted`, return `Err(Interrupted)` without removing or signaling any jobs.
- Update `ForegroundPipeline::wait_stage` and `Jobs::finish_pipeline`: check both `pipeline_interrupt()` and `peek_interactive_interrupt()`, and use `interrupt::wait_for_interrupt_event()` in `wait_pipeline_member`.

- [ ] **Step 5: Run `tests/jobs.rs` and `tests/module_graph.rs` to verify Task 1 passes**

Run: `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --test jobs --test module_graph -- --test-threads=1`
Expected: PASS (all existing + 3 new job/interrupt coordinator tests and module graph invariants pass).

- [ ] **Step 6: Commit Task 1**

```bash
/usr/bin/git add -- src/jobs/interrupt.rs src/jobs.rs tests/jobs.rs
/usr/bin/git commit -m "feat(jobs): add unified self-pipe signal and interrupt coordinator" -- src/jobs/interrupt.rs src/jobs.rs tests/jobs.rs
```

---

### Task 2: Evaluator-Wide Interrupt Unwinding, Traps, Capture, `wait`, and Cleanup (`src/core/process.rs` and `src/core/eval.rs`)

**Files:**
- Modify: `src/core/process.rs`
- Modify: `src/core/eval.rs`
- Create: `tests/interrupt.rs` (initial evaluator-level isolated tests; expanded in Tasks 3–5)

**Interfaces:**
- Consumes: All Task 1 exports from `crate::jobs` (`InteractiveGuard`, `PipelineScope`, `WaitScope`, `SignalAction`, `set_user_signal`, `restore_user_signals`, `is_user_ignored`, `is_sigint_trapped`, `take_interactive_interrupt`, `peek_interactive_interrupt`, `clear_interactive_interrupt`, `pipeline_interrupt`, `queue_trap_signal`, `has_pending_traps`, `peek_pending_trap`, `take_pending_traps`, `wait_for_interruptible_input`, `wait_for_interrupt_event`, `reset_interrupt_in_child`).
- Produces on `rcrs::core::Shell`:
  - `pub fn set_interactive(&mut self, enabled: bool) -> io::Result<()>`
  - `pub fn clear_interactive_interrupt(&mut self)`
  - `pub fn dispatch_pending_traps(&mut self) -> Result<(), Error>`
  - `pub(super) fn check_interrupt(&mut self) -> bool`
  - `pub(super) fn has_pending_trap(&self) -> bool`
  - `pub(super) fn dispatch_signal_traps(&mut self) -> Result<(), Error>`
  - `pub(super) fn set_signal_handler(&mut self, name: &[u8], action: jobs::SignalAction) -> Result<(), Error>`
  - `pub(super) fn handle_read_interrupt(&mut self) -> Result<bool, Error>` (shared by `:read` in Task 3)

- [ ] **Step 1: Write failing evaluator-level isolated tests in `tests/interrupt.rs`**

Create `tests/interrupt.rs` with isolated subprocess tests (using `--exact <name> --test-threads=1` re-exec pattern when the isolation env var is unset, or spawning `CARGO_BIN_EXE_rcrs` directly):
1. `trap_preserves_status_in_conditional_and_returns_locally`:
   - Run `Shell` in interactive mode (isolated subprocess) with `fn sigint { echo caught; return; echo unreachable }`:
     - Verify `return` exits `fn sigint` itself (does not print `unreachable` and does not unwind enclosing function).
     - Verify `if ({ /bin/sh -c 'kill -INT $$' }) echo WRONG` prints `caught` and does NOT print `WRONG` (Review Focus #4).
2. `consecutive_interrupts_restore_temporary_assignments_and_flow`:
   - In an interactive PTY or isolated `Shell` subprocess, interrupt `x=temp /bin/sleep 10` then interrupt `while (true) true`: verify `x` is restored (not `temp`), `$status` is `signal: interrupt`, and a third command `echo ok` runs cleanly (Review Focus #5).
3. `non_job_control_background_command_ignores_sigint_and_sigquit`:
   - Spawn `rcrs -c '/bin/sh -c "kill -INT \$\$; kill -QUIT \$\$; echo survived" & wait'`: assert stdout is `survived\n` and exit status is 0.
4. `fn_sigint_empty_ignores_in_foreground_child_and_transitions_cleanly`:
   - Spawn `rcrs` non-interactive or interactive test verifying `fn sigint {}` ignores `SIGINT` in child, redefining `fn sigint { echo caught }` catches it, and `fn sigint` deletes it.

- [ ] **Step 2: Run the new tests to verify they fail**

Run: `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --test interrupt -- --test-threads=1`
Expected: FAIL (`set_interactive` does not exist / trap overwrites `$status` / background `cmd &` dies from `SIGINT`).

- [ ] **Step 3: Add interruptible wait helpers in `src/core/process.rs`**

In `src/core/process.rs`:
- Update `read_pipeline_input` to call `crate::jobs::wait_for_interruptible_input(fd)?` instead of `wait_for_pipeline_input(fd)?`, and remove retrying `EINTR` when `crate::jobs::peek_interactive_interrupt() || crate::jobs::pipeline_interrupt().is_some() || crate::jobs::has_pending_traps()` (return `Err(io::ErrorKind::Interrupted.into())`).
- Add `pub(super) fn wait_interruptible(pid: i32) -> io::Result<Outcome>`: installs `crate::jobs::WaitScope::install()?`, loops calling `crate::unix::waitpid_once(pid, libc::WNOHANG)?`:
  - `Some((_, status))` if `WIFEXITED` / `WIFSIGNALED` → return `Ok(Outcome::...)`.
  - `None` → call `crate::jobs::wait_for_interrupt_event()?` and continue.
- Add `Children::wait_interruptible(&mut self) -> io::Result<Vec<Outcome>>` using `wait_interruptible(pid)` (popping each child only once reaped, so dropping `Children` on `Interrupted` still kills and reaps any remaining child).

- [ ] **Step 4: Implement evaluator-wide interrupt unwinding, traps, WCE, capture, `wait`, and cleanup in `src/core/eval.rs`**

In `src/core/eval.rs`:
- Add fields to `Shell`: `interactive: bool`, `interactive_guard: Option<jobs::InteractiveGuard>`, `utility_depth: usize`. Remove the old `signal_handlers: HashMap<i32, libc::sighandler_t>` field and the old `PENDING_SIGNALS` / `queue_signal` statics (replaced by `crate::jobs`).
- Implement `Shell::set_interactive(&mut self, enabled: bool) -> io::Result<()>`: installs or drops `jobs::InteractiveGuard::install(self.jobs.as_ref().is_some_and(Jobs::has_terminal))?` and updates `self.interactive`. (If `set_terminal` is called *after* `set_interactive(true)`, or vice versa, make sure `InteractiveGuard` reflects `Jobs::has_terminal()`—e.g. re-install guard if `set_terminal` is called while `self.interactive` is true.)
- Implement `Shell::clear_interactive_interrupt(&mut self)` (delegates to `jobs::clear_interactive_interrupt()`) and `Shell::dispatch_pending_traps(&mut self) -> Result<(), Error>` (delegates to `self.dispatch_signal_traps()`).
- Update `Shell::enter_subshell`:
  - Set `self.interactive = false`; if `let Some(mut guard) = self.interactive_guard.take()`, call `guard.disarm()`.
  - Call `jobs::reset_interrupt_in_child()`.
- Update `Drop for Shell`: if `!self.in_child`, drop `self.interactive_guard.take()` and call `jobs::restore_user_signals()`.
- Update `Shell::set_signal_handler(&mut self, name: &[u8], action: jobs::SignalAction) -> Result<(), Error>`: maps `name` to one of the 7 manageable signals (`SIGHUP`, `SIGINT`, `SIGQUIT`, `SIGALRM`, `SIGTERM`, `SIGUSR1`, `SIGUSR2`) and calls `jobs::set_user_signal(signal, action)?`. Update `Command::Function` to pass `SignalAction::Ignore` when `matches!(body.as_ref(), Command::List(cmds) if cmds.is_empty())`, `SignalAction::Trap` otherwise, and `SignalAction::Default` when deleting.
- Replace `check_pipeline_interrupt` / `interrupt_pipeline` with `check_interrupt` and `trigger_interrupt`:
  - `check_interrupt`: returns `true` if `matches!(self.flow, Flow::Interrupted(_))`; else if `self.parent_pipeline_stage` and `jobs::pipeline_interrupt()` is `Some(sig)` calls `trigger_interrupt(sig)` and returns `true`; else if `self.interactive` and `jobs::take_interactive_interrupt()` calls `trigger_interrupt(libc::SIGINT)` and returns `true`; else `false`.
  - `trigger_interrupt(signal)`: sets `self.flow = Flow::Interrupted(signal)`, calls `self.update_status(vec![Outcome::signal(signal)])`, calls `self.take_data_result()`.
- Update `dispatch_signal_traps`:
  - Swaps `jobs::take_pending_traps()`.
  - Snapshots `previous_status = self.binding(b"status")` and `previous_data = self.take_data_result_with_display()` (as well as `last_substitution_failure` / `last_runtime_error`).
  - For each signal bit in ascending order: if `self.has_function(name.as_bytes())`, runs `self.run_function(name.as_bytes(), &[])?`; if `!matches!(self.flow, Flow::Normal)` stops dispatching further signals.
  - Restores `previous_data` if `matches!(self.flow, Flow::Normal)`, and restores `previous_status` unless `matches!(self.flow, Flow::Exit | Flow::Errexit)`.
- Add `check_interrupt()` and `dispatch_signal_traps()` checks in:
  - `eval_output` (entry + `finish_runtime_failure` + `substitutions` drain: when `matches!(self.flow, Flow::Interrupted(_))`, drop `descriptor`, send `SIGKILL` via `crate::unix::kill_process(pid, libc::SIGKILL)`, and `crate::unix::reap_blocking(pid)` instead of pushing to `self.children`!).
  - `eval_list_output` (check `check_interrupt()` before each statement; dispatch traps after each statement; break if `!matches!(self.flow, Flow::Normal)`).
  - `Command::While` (check interrupt + dispatch traps before test and after body; break on non-`Normal` flow).
  - `Command::For` (check interrupt + dispatch traps before each iteration and after body).
  - `Command::Switch` (bail out of case loop if `check_interrupt()`).
  - `fields` / `word_fields` (bail early if `check_interrupt()`).
  - `WordKind::Substitute`: if `capture` returns with `matches!(self.flow, Flow::Interrupted(_))`, return `Ok(Vec::new())` cleanly without creating `Error::substitution_failure`.
- Add `handle_foreground_sigint(&mut self, outcomes: &[WaitOutcome])`:
  - Triggered when `(self.interactive || self.parent_pipeline_stage)` and `self.jobs.as_ref().is_some_and(Jobs::has_terminal)` and any outcome is `WaitOutcome::Signaled { signal: libc::SIGINT, .. }`.
  - If `jobs::is_user_ignored(libc::SIGINT)` → do nothing.
  - Else if `jobs::is_sigint_trapped()`: if `self.utility_depth == 0`, call `jobs::queue_trap_signal(libc::SIGINT)` (Option 2; bit-OR deduplicates with `PipelineRelay`).
  - Else → `self.trigger_interrupt(libc::SIGINT)`.
  - Call `handle_foreground_sigint` in `run_job_output_with` (both inside `foreground_pipeline` and standalone `Started::Foreground`), in `builtin("fg")`, and in non-local-tail `pipeline()` (`Started::Foreground`).
  - Also handle non-job-control interactive waits (`self.jobs.is_none() && self.interactive`, e.g., `Session::read` / `rcrs -i` without a TTY): in `external()`, `Command::Subshell`, and `eval_redirected_child_with`, wait with `process::wait_interruptible` (re-checking `check_interrupt` / `dispatch_signal_traps` on `Interrupted`), and apply the same interactive `SIGINT` unwind / Option 2 trap check if the child returned `Outcome::Signal { signal: libc::SIGINT, .. }`.
- Update `Shell::run_foreground_utility`: increment/decrement `self.utility_depth` around `self.run_words(args)`.
- Update `Shell::pipeline`: use `jobs::PipelineScope::install()?` instead of `PipelineInterrupt::install(...)`; check `jobs::pipeline_interrupt().or(signal)` and `self.check_interrupt()` after `finish_pipeline`.
- Update `Shell::capture`:
  - Read loop using `process::read_pipeline_input`; on `io::ErrorKind::Interrupted`:
    - If `self.check_interrupt()` → drop `children` and return `Ok((Vec::new(), Outcome::signal(libc::SIGINT)))`.
    - If `self.has_pending_trap()` → `self.dispatch_signal_traps()?`; if `!matches!(self.flow, Flow::Normal)` drop `children` and return `Ok((Vec::new(), Outcome::Exit(self.status())))`; else continue reading.
  - Wait loop using `children.wait_interruptible()` with the exact same `Interrupted` check vs trap dispatch + retry.
- Update `builtin("wait")`:
  - For both `self.jobs` (`jobs.wait(...)`) and `self.children` (`process::wait_interruptible(pid)`):
    - On `Err(err)` with `err.kind() == io::ErrorKind::Interrupted`:
      - If `self.check_interrupt()` → return `Ok(true)` (leaving all background jobs/children running!).
      - If `let Some(sig) = jobs::peek_pending_trap()` → `self.update_status(vec![Outcome::signal(sig)])`, call `self.dispatch_signal_traps()?`, and return `Ok(true)` (leaving background jobs running and preserving `Outcome::signal(sig)` unless the trap exited!).
- Update `Command::Background` when `self.jobs.is_none()`: in the `fork_eval` setup closure, set `SIGINT` and `SIGQUIT` to `SIG_IGN` via `libc::signal`.
- Add `pub(super) fn handle_read_interrupt(&mut self) -> Result<bool, Error>` helper (for Task 3's `:read`):
  - If `self.check_interrupt()` → returns `Ok(true)` (untrapped interactive unwind).
  - If `let Some(sig) = jobs::peek_pending_trap()` → sets `self.update_status(vec![Outcome::signal(sig)])`, calls `self.dispatch_signal_traps()?`, returns `Ok(true)` (clean trap abort).
  - Otherwise returns `Ok(false)`.

- [ ] **Step 5: Run tests (`tests/interrupt.rs`, `tests/jobs.rs`, `tests/core.rs`) to verify Task 2 passes**

Run: `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --test interrupt --test jobs --test core -- --test-threads=1`
Expected: PASS (all existing core/jobs tests and new Task 2 tests pass; note `structured.rs` callsite `set_signal_handler(&name, true)` is updated minimally in this step or Task 3—update that 1-line callsite in `structured.rs` here so the crate compiles cleanly!).

- [ ] **Step 6: Commit Task 2**

```bash
/usr/bin/git add -- src/core/process.rs src/core/eval.rs src/core/eval/structured.rs tests/interrupt.rs
/usr/bin/git commit -m "feat(core): add evaluator-wide interactive interrupt unwinding and POSIX signal traps" -- src/core/process.rs src/core/eval.rs src/core/eval/structured.rs tests/interrupt.rs
```

---

### Task 3: Structured Evaluation, Callbacks (`:map`/`:each`), Data Pipes, and `:read` (`src/core/eval/structured.rs`)

**Files:**
- Modify: `src/core/eval/structured.rs`
- Modify: `tests/interrupt.rs`

**Interfaces:**
- Consumes: `Shell::check_interrupt`, `Shell::has_pending_trap`, `Shell::dispatch_signal_traps`, `Shell::set_signal_handler`, `Shell::handle_read_interrupt`, `jobs::SignalAction` from Task 2.
- Produces: Interrupt- and trap-safe `name_callable`, `eval_data_pipe`, `apply_byte_result`, `callback`, `structured_builtin` (`operations::operate` unwind sentinel + `:read` interrupt/trap handling).

- [ ] **Step 1: Write failing tests in `tests/interrupt.rs` for structured callbacks, `:read`, data pipes, and `fn sigint = ...`**

Add tests in `tests/interrupt.rs`:
1. `structured_callback_unwinds_cleanly_on_interrupt_without_missing_result_error`:
   - In an interactive `Shell` subprocess, run `:each (lam { /bin/sleep 10 }) {{1, 2, 3}}; echo ran >after` (or large sequence with `SIGALRM`/`SIGINT`) and deliver `SIGINT`: verify unwind completes promptly, stderr does NOT contain `command produced no structured result`, `after` is not created, and `$status` is `signal: interrupt`.
2. `read_builtin_unwinds_on_sigint_and_aborts_cleanly_on_user_trap`:
   - Create a pipe whose write end stays open (blocking `:read json -`).
   - Subcase A (untrapped interactive `SIGINT`): deliver `SIGINT`, assert `:read` unwinds with `$status == "signal: interrupt"`, stderr is empty (no `rcrs: -: interrupted`), and following `; echo ran >after` does not run.
   - Subcase B (user trap `fn sigint { echo caught }`): deliver `SIGINT`, assert `caught` prints, `:read` aborts cleanly without re-blocking and without printing `rcrs: -: interrupted`, `$status` is `signal: interrupt`, and following `; echo after` runs.
3. `name_callable_distinguishes_empty_lambda_from_builtin_ref`:
   - Verify `fn sigint = lam {}` installs `SIG_IGN` (`jobs::is_user_ignored(SIGINT) == true`), whereas `fn sigint = :ref true` installs a trap (`jobs::is_sigint_trapped() == true` and `jobs::is_user_ignored(SIGINT) == false`; Review Focus #2).

- [ ] **Step 2: Run the new tests to verify they fail**

Run: `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --test interrupt -- --test-threads=1`
Expected: FAIL on the 3 new tests.

- [ ] **Step 3: Implement structured interrupt & trap handling in `src/core/eval/structured.rs`**

In `src/core/eval/structured.rs`:
- In `name_callable`: compute `let action = if function.builtin.is_none() && matches!(&function.body, Command::List(commands) if commands.is_empty()) { jobs::SignalAction::Ignore } else { jobs::SignalAction::Trap };` and call `self.set_signal_handler(&name, action)?;`.
- In `apply_byte_result`: replace `self.check_pipeline_interrupt()` with `self.check_interrupt()` and call `self.dispatch_signal_traps()?` between iterations.
- In `eval_data_pipe`: before each stage check `if self.check_interrupt() || !matches!(self.flow, super::Flow::Normal) { break; }`; after each stage call `self.dispatch_signal_traps()?` before checking `Flow::Normal`.
- In `typed_arguments`: bail early between words if `self.check_interrupt()`.
- In `callback` and `structured_builtin` (`operations::operate`):
  - Before and after `call_value`, check `self.check_interrupt()` and `self.dispatch_signal_traps()?`.
  - Track a local `let mut unwound = false;` alongside `callback_error` in `structured_builtin`. When `!matches!(self.flow, super::Flow::Normal)` inside the callback closure, set `unwound = true` and return an internal `Err(String::new())` to abort `operations::operate` immediately (keeping `src/data` strictly Layer 0 with no new edges!).
  - After `operations::operate` returns: if `unwound || self.check_interrupt() || !matches!(self.flow, super::Flow::Normal)`, return `Ok(true)` cleanly without setting status 1 or reporting `callback_error` / `"command produced no structured result"`.
- In `structured_builtin` for `b"read"`:
  - Have `read_document` return a typed error distinguishing `io::ErrorKind::Interrupted` from ordinary `String` errors (e.g. `enum ReadError { Interrupted, Message(String) }`).
  - When `read_document` returns `Err(ReadError::Interrupted)`: call `if self.handle_read_interrupt()? { return Ok(true); }` (unwinds silently on untrapped interactive `SIGINT`, or sets `Outcome::signal(sig)`, dispatches user trap, and aborts `:read` cleanly without printing `rcrs: -: interrupted`).

- [ ] **Step 4: Run tests (`tests/interrupt.rs`, `tests/module_graph.rs`) and `explainer/lab` check**

Run: `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --test interrupt --test module_graph -- --test-threads=1 && /usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo check --locked --manifest-path explainer/lab/Cargo.toml`
Expected: PASS with zero warnings.

- [ ] **Step 5: Commit Task 3**

```bash
/usr/bin/git add -- src/core/eval/structured.rs tests/interrupt.rs
/usr/bin/git commit -m "feat(structured): unwind callbacks, data pipes, and :read on interactive interrupt" -- src/core/eval/structured.rs tests/interrupt.rs
```

---

### Task 4: Interactive Session, Non-Editing `Session::read`, and Child Worker Hygiene (`src/main.rs`, `src/session.rs`, `src/session/capture.rs`, `src/session/completion_worker.rs`)

**Files:**
- Modify: `src/main.rs`
- Modify: `src/session.rs`
- Modify: `src/session/capture.rs`
- Modify: `src/session/completion_worker.rs`
- Modify: `tests/interrupt.rs`

**Interfaces:**
- Consumes: `Shell::set_interactive`, `Shell::clear_interactive_interrupt`, `Shell::dispatch_pending_traps`, `rcrs::jobs::{peek_interactive_interrupt, take_interactive_interrupt, has_pending_traps, reset_interrupt_in_child}` from Tasks 1–2.
- Produces: Interactive signal activation for all interactive CLI entry points, stale-idle-`SIGINT` clearing in `Session::edit`, interruptible `ScriptStdin` + `Session::read`, and clean child signal state in `Capture::spawn` and `CompletionWorker::start`.

- [ ] **Step 1: Write failing tests in `tests/interrupt.rs` for `Session::edit` idle `SIGINT`, `Session::read` (`rcrs -p -i`), and startup profile interrupt**

Add tests in `tests/interrupt.rs` spawning `CARGO_BIN_EXE_rcrs`:
1. `idle_external_sigint_at_prompt_does_not_abort_next_command`:
   - Launch interactive `rcrs -p -i` in a PTY; wait for `% ` prompt; send `kill -INT <rcrs_pid>` while idle at the prompt; wait 100ms; submit `echo NEXT_OK\r`; assert `NEXT_OK` appears and shell exits 0 (Review Focus #1).
2. `non_editing_interactive_session_survives_sigint_and_discards_incomplete_multiline`:
   - Launch `rcrs -p -i` with piped stdin (entering `Session::read`); write incomplete `if (true) {\n`, wait for continuation prompt, send `SIGINT` to the `rcrs` PID, verify it prints a newline and re-displays primary prompt `% `, then send `echo AFTER_ML\nexit 0\n` and assert `AFTER_ML` runs cleanly without syntax error from the discarded `if (true) {`.
3. `startup_profile_command_is_interruptible_without_killing_shell`:
   - Write a temporary XDG profile containing `echo PROFILE_START; /bin/sleep 10; echo PROFILE_AFTER >after`. Launch interactive `rcrs` in a PTY with that `XDG_CONFIG_HOME`; wait for `PROFILE_START`, send `0x03`, verify the shell survives to the `% ` prompt, `after` does not exist, and `echo ALIVE` works.

- [ ] **Step 2: Run the new tests to verify they fail**

Run: `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --test interrupt -- --test-threads=1`
Expected: FAIL (shell dies on `SIGINT` in `Session::read` / startup profile, or next command aborts on stale idle `SIGINT`).

- [ ] **Step 3: Wire interactive mode, `Session::evaluate`, `Session::read`/`ScriptStdin`, and worker child resets**

1. **`src/main.rs`:**
   - In the `if interactive` branch (right after `if editing { shell.set_terminal(Some(libc::STDIN_FILENO))... }` and *before* `session.startup(&mut shell)`), call `shell.set_interactive(true).map_err(|error| (1, error.to_string()))?;`.
   - Update `ScriptStdin::read` (or parameterize `ScriptStdin { interruptible: bool }`): when `interruptible` is true (used in `Session::read` at `src/main.rs:265`), on `io::ErrorKind::Interrupted` from `libc::read` or `libc::poll`, if `rcrs::jobs::peek_interactive_interrupt() || rcrs::jobs::has_pending_traps()`, return `Err(io::ErrorKind::Interrupted.into())` instead of retrying forever. (Keep non-interactive `run_stdin` retrying `EINTR` unless interrupted as before.)
2. **`src/session.rs`:**
   - In `Session::evaluate`: right before `shell.run(source)`, call `shell.clear_interactive_interrupt()` so an external `SIGINT` received while idle in `Editor::read` cannot abort a newly submitted command (Review Focus #1).
   - In `Session::read`: handle `Err(err) if err.kind() == io::ErrorKind::Interrupted` from `input.read_until(b'\n', &mut line)`:
     - If `rcrs::jobs::take_interactive_interrupt()`: clear `source`, write `b"\n"` to stderr, and `continue` to re-prompt cleanly.
     - If `rcrs::jobs::has_pending_traps()`: call `if let Err(error) = shell.dispatch_pending_traps() { eprintln!("rcrs: {error}"); }`; if `shell.exited()` return `Ok(shell.status())`; if `source.is_empty()` `continue` to re-prompt.
3. **`src/session/capture.rs` and `src/session/completion_worker.rs`:**
   - Call `rcrs::jobs::reset_interrupt_in_child()` inside the child closure of `Capture::spawn` (already calls `shell.detach_interactive()` which resets via `enter_subshell`, and calling it before `configure_child` ensures wakeup FDs are closed before any FD work) and `CompletionWorker::start` (which does not call `enter_subshell`).

- [ ] **Step 4: Run `tests/interrupt.rs` and `tests/editor.rs` to verify Task 4 passes**

Run: `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --test interrupt --test editor -- --test-threads=1`
Expected: PASS (all new Task 4 tests and all existing editor PTY tests pass).

- [ ] **Step 5: Commit Task 4**

```bash
/usr/bin/git add -- src/main.rs src/session.rs src/session/capture.rs src/session/completion_worker.rs tests/interrupt.rs
/usr/bin/git commit -m "feat(session): enable interactive interrupt handling across edit, read, and workers" -- src/main.rs src/session.rs src/session/capture.rs src/session/completion_worker.rs tests/interrupt.rs
```

---

### Task 5: Full 15-Scenario PTY Regression Matrix (`tests/interrupt.rs`) and Final Verification

**Files:**
- Modify: `tests/interrupt.rs`

**Interfaces:**
- Consumes: Complete interactive `rcrs` binary (`env!("CARGO_BIN_EXE_rcrs")`) exercising Tasks 1–4 end-to-end through a real controlling PTY (`openpty` + `setsid` + `TIOCSCTTY`, matching `tests/editor.rs:427`).
- Produces: Deterministic macOS + Linux PTY regression suite covering all 15 scenarios in the design spec plus Review Focus edge cases.

- [ ] **Step 1: Add a clean reusable PTY harness and all remaining spec matrix tests to `tests/interrupt.rs`**

Build a deterministic PTY test helper in `tests/interrupt.rs` (isolated temp `HOME` / `XDG_CONFIG_HOME` / `XDG_STATE_HOME`, `RCRS_HISTORY_PERSIST=0`, `NO_COLOR=1`, `RCRS_TERMINAL_INTEGRATION=0`, `TERM=xterm`, clean env without host `RCRS_DIALECT`, RAII child-kill guard on panic/timeout, readiness markers + `tcgetpgrp` polling before sending `0x03`/`0x1c` so tests never race or flake).

Cover every scenario in the spec matrix (those not already covered by Tasks 2–4):
1. `pty_ctrl_c_tight_while_loop`: `while (true) true; echo ran >after` + `0x03` → shell survives, `after` absent, `$status` is `signal: interrupt`, next `echo survived` works.
2. `pty_ctrl_c_command_substitution`: ``x=`{echo CAP_READY; echo $pid >cap.pid; /bin/sleep 10}; echo ran >after`` + `0x03` → shell survives, `after` absent, capture child PID is gone/reaped, next `echo survived` works.
3. `pty_ctrl_c_function_wrapping_foreground_external`: `fn testfn { echo FN_READY; /bin/sleep 10; echo ran >after }; testfn` + `0x03` → shell survives, `after` absent, next `echo survived` works.
4. `pty_ctrl_c_simple_foreground_external`: `/bin/sh -c 'echo FG_READY; exec /bin/sleep 10'` + `0x03` → shell survives, `$status` is `signal: interrupt`, next `echo survived` works.
5. `pty_ctrl_c_byte_pipelines_and_post_pipeline_loop`: `true | /bin/sh -c 'echo P1_READY; exec /bin/sleep 10'; echo ran >after` + `0x03`, then `/bin/sh -c 'echo P2_READY; exec /bin/sleep 10' | cat; echo ran >after` + `0x03`, then `while (true) true; echo ran >after` + `0x03` (verifies `PipelineScope` teardown leaves outer interactive `SIGINT` intact; Review Focus #3).
6. `pty_ctrl_c_nested_interactive_shell`: launch `$0 -p -i`, set distinct inner prompt, run `while (true) true` + `0x03` → inner shell returns to inner prompt, runs `echo INNER_OK`, `exit 0` returns cleanly to outer prompt, `echo OUTER_OK` succeeds.
7. `pty_ctrl_c_structured_callback_loop`: `:each (lam { /bin/sleep 10 }) {{1, 2, 3}}; echo ran >after` + `0x03` → unwinds cleanly without `command produced no structured result`, `after` absent, next command works.
8. `pty_ctrl_c_while_waiting_leaves_background_job_alive`: `/bin/sleep 30 & wait; echo ran >after` + `0x03` → `wait` unwinds promptly, `after` absent, `jobs` still reports `Running` (then kill background `$apid` before exit).
9. `pty_ctrl_c_multiple_commands_on_one_line`: `/bin/sh -c 'echo L1_READY; exec /bin/sleep 10'; echo ran >after` + `0x03` → `after` absent.
10. `pty_ctrl_c_temp_redirection_and_process_substitution_cleanup`:
    - `{ echo REDIR_READY >&2; /bin/sleep 10 } >redirected` + `0x03` → next `echo STDOUT_RESTORED` prints to PTY stdout (not into `redirected`).
    - `cat <{echo PSUB_READY >&2; echo $pid >psub.pid; exec /bin/sleep 10}; echo ran >after` + `0x03` → shell survives, `after` absent, and PID in `psub.pid` is terminated/gone (bounded polling deadline).
11. `pty_explicit_fn_sigint_option_2_and_empty_ignore_transitions`:
    - `fn sigint { echo CAUGHT_LOOP; break }; while (true) true; echo AFTER_LOOP` + `0x03` → prints `CAUGHT_LOOP` and `AFTER_LOOP`.
    - `fn sigint { echo CAUGHT_FG }; fn f { echo FG_WAIT; /bin/sleep 10; echo AFTER_FG }; f` + `0x03` → prints `CAUGHT_FG` **exactly once** and `AFTER_FG`.
    - `fn sigint { echo CAUGHT_PIPE }; true | /bin/sh -c 'echo PIPE_WAIT; exec /bin/sleep 10'; echo AFTER_PIPE` + `0x03` → prints `CAUGHT_PIPE` **exactly once** and `AFTER_PIPE` (Review Focus #3).
    - `fn sigint { echo CAUGHT_WAIT }; /bin/sleep 30 & wait; echo AFTER_WAIT` + `0x03` → prints `CAUGHT_WAIT` and `AFTER_WAIT`, background job still running.
    - `fn sigint {}; /bin/sh -c 'echo IGN_READY; sleep 0.3; echo IGN_SURVIVED'` + `0x03` after `IGN_READY` → prints `IGN_SURVIVED` (`SIG_IGN` inherited); then `fn sigint` (delete) followed by `while (true) true; echo ran >after` + `0x03` → shell survives, `after` absent.
12. `pty_posix_sigquit_and_sigterm_interactive_defaults`:
    - `while (true) true` + `0x1c` (`Ctrl-\` / `SIGQUIT`) → interactive shell ignores `SIGQUIT`, still alive (then `0x03` unwinds).
    - `/bin/sh -c 'echo QUIT_CHILD; exec /bin/sleep 10'` + `0x1c` → child dies from `SIGQUIT` (`SIG_DFL` restored in child), shell returns to prompt.
    - Send `SIGTERM` to interactive `rcrs` PID → ignored by default; define `fn sigterm { echo TERM_CAUGHT }` and send `SIGTERM` → prints `TERM_CAUGHT`; foreground `/bin/sh -c 'echo TERM_CHILD; exec /bin/sleep 10'` killed by `SIGTERM` dies normally (`SIG_DFL` restored in child).
13. `pty_non_interactive_script_still_dies_on_sigint`:
    - Run `rcrs -c 'echo NI_READY; while (true) true'` in a PTY/child, wait for `NI_READY`, send `SIGINT` → assert wait status is signaled with `libc::SIGINT`.
14. `pty_terminal_modes_and_pgrp_reclaimed_after_interrupt`:
    - Run `/bin/sh -c 'stty -echo -icanon; echo RAW_CHILD; exec /bin/sleep 10'` + `0x03` → verify on next command that `stty -a` reports `icanon` and `echo` enabled (and `tcgetpgrp` equals shell's pgrp).
15. *(Also verify Rakitzis dialect status `sigint` on interactive interrupt in one focused assertion.)*

- [ ] **Step 2: Run the entire `tests/interrupt.rs` matrix**

Run: `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked --test interrupt -- --test-threads=1`
Expected: PASS (every single PTY and isolated test passes deterministically).

- [ ] **Step 3: Run full repository verification suite**

Run:
1. `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo test --locked -- --test-threads=1`
2. `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo check --locked --manifest-path explainer/lab/Cargo.toml`
3. `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo fmt --check`
4. `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" cargo clippy --locked --all-targets -- -D warnings`
5. `/usr/bin/env -i PATH="/Users/david/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" tests/run-rakitzis.sh target/debug/rcrs`

Expected: All 5 commands exit 0 with zero warnings and zero failures.

- [ ] **Step 4: Commit Task 5**

```bash
/usr/bin/git add -- tests/interrupt.rs
/usr/bin/git commit -m "test(interrupt): add full interactive Ctrl-C and POSIX signal PTY regression matrix" -- tests/interrupt.rs
```
