# Design: Interactive Ctrl-C Unwinding (`FG-01`)

**Date:** 2026-12-26
**Status:** Approved
**Architecture Review Reference:** `docs/architecture-review/05-feature-gaps.md` (`FG-01`, P0)

---

## Intent & Why

Pressing `Ctrl-C` during interactive evaluation in `rcrs` must reliably stop the currently running command, release temporary resources, reclaim terminal state, and return cleanly to the prompt.

Today, foreground external commands already receive job-control terminal handoff (`src/jobs.rs`) and local-tail byte pipelines already install a temporary `PipelineInterrupt` self-pipe (`src/jobs.rs`, `src/core/eval.rs`), **but** interactive evaluation outside byte pipelines runs with `SIGINT` left at `SIG_DFL` (unless the user explicitly defined `fn sigint`) and without evaluator-wide interrupt unwinding:

1. **Shell killed by `Ctrl-C`:** `while (true) true` and ``x=`{/bin/sleep 10}`` execute while the shell itself owns the foreground process group and `SIGINT` is `SIG_DFL`, so `Ctrl-C` terminates the interactive shell with wait status 2.
2. **Subsequent statements continue after `Ctrl-C`:** `fn testfn { /bin/sleep 10; echo ran >after }; testfn` lets `/bin/sleep 10` die in its own foreground process group, records the signaled status in `run_job_output_with`, leaves `self.flow` at `Flow::Normal`, and proceeds to execute `echo ran >after`.
3. **Blocking waits, captures, process substitutions, and callbacks:** `Shell::capture` and `:read` retry `EINTR` when no wakeup pipe is open (`src/core/process.rs`), `Jobs::wait` and `process::wait` loop on `waitpid_retry`, process substitutions (`<{...}`/`>{...}`) are deferred to `self.children` rather than terminated on interrupt unwind, and structured callbacks (`:map`, `:each`, etc. in `src/core/eval/structured.rs`) turn an unwound callback into a missing-result error instead of unwinding cleanly.
4. **Delayed signal trap dispatch:** `dispatch_signal_traps()` is only called in `eval_list_output()`, so tight single-command loops (`while (true) true`) and blocking `wait` calls delay or miss user-installed `fn sigint` / `fn sigterm` handlers.

Fixing `FG-01` resolves the last remaining runtime P0 blocker for the daily-driver interactive shell.

---

## Goals, Non-Goals, and Anti-Goals

### Goals
- Interactive `Ctrl-C` (`SIGINT`), `Ctrl-\` (`SIGQUIT`), `SIGTERM`, and job-control stop signals (`SIGTSTP`/`SIGTTIN`/`SIGTTOU`) never kill or accidentally suspend the interactive shell—matching POSIX.1 XCU 2.11 interactive-shell defaults across PTY editing (`Session::edit`), startup profile evaluation (`Session::startup`), and non-editing interactive sessions (`Session::read` / `rcrs -i`), while foreground children still receive `SIG_DFL` unless explicitly ignored by the user.
- Without an explicit `fn sigint` handler, `Ctrl-C` unwinds the entire current interactive command (`while`, `for`, functions, command substitutions, process substitutions, `wait`, `fg`, pipelines, data pipes, structured callbacks, multi-command lines, `eval`, and `.`) back to the prompt without running subsequent statements.
- With an explicit **non-empty** `fn sigint { ... }` handler, preserve `rc`'s signal-function continuation semantics and match **Zsh 5.9 / classic `rc` / POSIX deferred-trap semantics** (Option 2): `fn sigint` fires promptly both when the shell process receives `SIGINT` (loops, captures, `wait`, `kill -INT $pid`) and when a foreground external job dies from `SIGINT` (Wait and Cooperative Exit), running once per `Ctrl-C`, preserving `$status` unless the trap exits, and continuing unless the handler itself changes control flow (`exit`, `break`, `continue`, or `errexit`). Normal `return` inside `fn sigint` exits `fn sigint` itself (standard `rc` function and Zsh `TRAPINT()` semantics). Deleting `fn sigint` restores default interactive unwinding (never `SIG_DFL` death).
- With an explicit **empty** signal handler (`fn sigint {}`, `fn sigquit {}`, `fn sigterm {}`, etc.), match **POSIX `trap '' SIG` and classic `rc`**: install real `SIG_IGN`, preserve `SIG_IGN` in child processes (including foreground jobs launched via `Launch::in_child`), and suppress WCE unwind/trap synthesis for ignored `SIGINT`. Redefining between empty (`SIG_IGN`), non-empty (caught), and deleted (restored interactive default or pre-shell disposition) transitions cleanly.
- For asynchronous commands (`cmd &`) started without job control (`self.jobs.is_none()`), match POSIX and classic `rc` by setting `SIG_IGN` for `SIGINT` and `SIGQUIT` in the background child.
- Clean up all transient resources on unwind: restore temporary redirections (`RestoreFds`), terminate and reap active command-substitution (`capture`) and process-substitution (`<{...}`/`>{...}`) children, restore controlling terminal process group and `termios` modes, clear partial structured results, and keep background jobs alive when interrupting `wait`.
- Preserve `rc`'s dialect-canonical `$status` for `SIGINT` (`signal: interrupt` in Plan9Port, `sigint` in Rakitzis) and return cleanly to the next prompt without printing spurious error diagnostics.
- Add a comprehensive macOS + Linux PTY regression test matrix exercising the full interactive evaluator and POSIX signal semantics.

### Non-Goals
- Changing non-interactive script `SIGINT`/`SIGQUIT`/`SIGTERM` termination semantics (`-c`, script files, non-interactive stdin): without an explicit `fn sig...`, synchronous commands retain standard OS termination behavior (aside from POSIX background `cmd &` ignoring `SIGINT`/`SIGQUIT` when job control is inactive).
- Replacing `rc`'s dialect-canonical `$status` representation (`signal: interrupt` / `sigint`) with numeric POSIX `$? = 130`, or changing `rc`'s `fn` call semantics for `return` inside signal functions.
- Redesigning `SIGTSTP` (Ctrl-Z) suspend semantics outside existing foreground jobs, local-tail byte pipelines, and POSIX interactive shell ignore defaults.
- Changing `sigexit` exit-status preservation or fatal-error exit-hook dispatch (tracked separately under `FG-04`).
- Implementing background-job retention bounds or a job-ID `kill` builtin (tracked separately under `FG-06`).

### Anti-Goals
- Running every interactive command in a forked child (breaks shell state mutation: `cd`, assignments, `fn`, `export`, directory stack).
- Relying on plain `EINTR` without a self-pipe (reintroduces classic signal-before-syscall race windows in `read()` and `waitpid()`).
- Leaving multiple independent `SIGINT` `sigaction` owners (`Session`, `Shell::signal_handlers`, `PipelineInterrupt`) that overwrite each other when `fn sigint` is defined/deleted or pipelines nest.
- Introducing library dependency cycles or violating `tests/module_graph.rs` layer rules.
- Calling `fork_single_threaded` inside multi-threaded Cargo unit tests.

---

## Constraints & Repository Invariants

- **Module graph (`tests/module_graph.rs`):** Zero library dependency cycles; `data` remains a Layer 0 leaf; `editor` remains a Layer 6 top module; zero non-test `crate::` or outer `super::` references in `src/core/syntax.rs` and `src/core/syntax/layout.rs`. (`core` already depends on `jobs` and `unix`.)
- **WASM lab check:** `cargo check --locked --manifest-path explainer/lab/Cargo.toml` must continue passing with zero warnings.
- **Single-threaded fork safety:** Never call `fork_single_threaded` in multi-threaded Cargo unit tests; test forked and PTY behavior via subprocess/PTY integration tests (matching `tests/jobs.rs` and `tests/editor.rs`).
- **Async-signal safety:** Signal handlers must touch only lock-free atomics and async-signal-safe syscalls (`write`, `kill`, `errno` save/restore). No allocation, locks, or Rust formatting inside signal handlers.
- **FD hygiene:** Any internal wakeup pipe descriptors must be `FD_CLOEXEC`, nonblocking, relocated away from user redirection targets via `reserve_interrupt_descriptors`, and closed/reset in every forked child.
- **Platform parity:** Must work identically on macOS (arm64/x86_64) and Linux (x86_64/arm64).

---

## Approaches Considered

### Approach 1 (Selected): Unified self-pipe signal coordinator (`src/jobs.rs` + `src/core/eval.rs`)
Generalize the existing `PipelineInterrupt` self-pipe in `src/jobs.rs` into one nestable signal/interrupt coordinator owned by `Shell` in interactive mode, unified with `PENDING_SIGNALS` traps and local-tail byte pipelines.
- **Pros:** Single owner of `SIGINT` disposition (eliminates clobbering between interactive mode, `fn sigint` define/delete, and byte pipelines); race-free wakeups across `capture`, `:read`, `wait`, pipelines, and `Session::read` using existing self-pipe and FD-reservation plumbing; respects `tests/module_graph.rs` without new cross-layer edges.
- **Cons:** Requires careful nesting and child-reset state transitions in `src/jobs.rs` and `src/core/eval.rs`.

### Approach 2 (Rejected): Separate `SA_RESTART`-off `SIGINT` flag in `Shell`, keeping `PipelineInterrupt` separate
Install a plain `SIGINT` handler (without `SA_RESTART`) that sets an `AtomicBool`, check it in evaluator loops and after `EINTR` in `read`/`waitpid`, and leave `PipelineInterrupt` exclusively for pipelines.
- **Pros:** Smaller initial diff in `src/jobs.rs`; no open self-pipe outside pipelines.
- **Cons:** Leaves a classic signal-before-syscall race window (a `SIGINT` arriving right before `read()`/`waitpid()` blocks leaves the shell stalled until the child exits); keeps two separate `SIGINT` installation/restoration paths that must still stay synchronized around `fn sigint` and pipelines.

### Approach 3 (Ruled out): Fork / `PipelineRelay` per interactive command
Run every submitted interactive command in a forked child group while the parent ignores `SIGINT`.
- **Why ruled out:** Breaks interactive shell semantics because assignments, `cd`, `fn` definitions, `export`, and directory state changes would vanish when the child exits.

---

## Architecture & Detailed Design

### 1. Unified Signal & Interrupt Coordinator (`src/jobs.rs`)

Replace the pipeline-only global interrupt state in `src/jobs.rs` with a unified, ref-counted/scoped signal coordinator built on the existing nonblocking `WAKE_READ`/`WAKE_WRITE` self-pipe.

#### Process-Wide Signal State (Async-Signal-Safe)
Track three distinct, orthogonal atomic channels alongside the self-pipe (`WAKE_READ`, `WAKE_WRITE`):
1. **`INTERACTIVE_INT: AtomicBool`** — set when `SIGINT` arrives while interactive mode is active and **no** user `fn sigint` trap is installed.
2. **`PIPELINE_SIGNAL: AtomicI32`** — set when `SIGINT` (if untrapped) or `SIGTSTP` arrives during an active local-tail byte pipeline.
3. **`PENDING_TRAPS: AtomicUsize`** (migrated from `PENDING_SIGNALS` in `src/core/eval.rs`, or unified via a shared helper in `src/jobs.rs`) — bitmask of user-trapped signals (`SIGHUP`, `SIGINT`, `SIGQUIT`, `SIGALRM`, `SIGTERM`, `SIGUSR1`, `SIGUSR2`).

Two additional atomic mode flags (plus a user-ignore bitmask) govern handler routing and child inheritance:
- **`INTERACTIVE_ACTIVE: AtomicBool`** — whether interactive default signal handling is enabled.
- **`SIGINT_TRAPPED: AtomicBool`** — whether a non-empty user `fn sigint { ... }` trap is currently installed.
- **`USER_IGNORED: AtomicUsize`** — bitmask of signals explicitly ignored by the user via empty signal functions (`fn sigint {}`, `fn sigquit {}`, `fn sigterm {}`, etc.) so children inherit `SIG_IGN` instead of resetting them to `SIG_DFL`.
- **`PIPELINE_DEPTH: AtomicUsize`** — nesting depth of active local-tail byte pipelines (so `SIGTSTP` and pipeline `SIGINT` are tracked accurately even across nested pipelines).

#### Signal Handler Behavior (Async-Signal-Safe)
When the unified handler runs for `signal`:
- If `signal == libc::SIGINT`:
  - If `SIGINT_TRAPPED` is true → `PENDING_TRAPS.fetch_or(1 << SIGINT, Relaxed)`.
  - Else:
    - If `PIPELINE_DEPTH > 0` → `PIPELINE_SIGNAL.store(SIGINT, Relaxed)`.
    - If `INTERACTIVE_ACTIVE` is true → `INTERACTIVE_INT.store(true, Relaxed)`.
- Else if `signal == libc::SIGTSTP`:
  - If `PIPELINE_DEPTH > 0` → `PIPELINE_SIGNAL.store(SIGTSTP, Relaxed)`.
- Else if `signal == libc::SIGCHLD`:
  - No signal flag stored; only writes to `WAKE_WRITE` to wake `poll()` inside interruptible `waitpid` loops.
- Else (any other user-trapped signal in `SIGHUP`/`SIGQUIT`/`SIGALRM`/`SIGTERM`/`SIGUSR1`/`SIGUSR2`):
  - `PENDING_TRAPS.fetch_or(1 << signal, Relaxed)`.
- Finally, if `WAKE_WRITE >= 0`: save `*errno_location()`, write 1 byte to `WAKE_WRITE`, restore `*errno_location()`.

#### Single-Owner `sigaction` Management
Centralize installation and restoration of interactive defaults, user traps/ignores, and pipeline/wait scopes so no two subsystems can overwrite each other's saved `sigaction` (each managed signal stores its original pre-shell `libc::sigaction` at most once):
- **Interactive lifecycle (`InteractiveGuard` owned by `Shell`):**
  - Created when `Shell::set_interactive(true)` is called (and dropped on `Shell::drop` or `Shell::set_interactive(false)`).
  - Opens the shared `WAKE_READ`/`WAKE_WRITE` self-pipe (ref-counted so nested `PipelineScope` / `WaitScope` reuse the same pipe without closing it prematurely).
  - Installs POSIX XCU 2.11 interactive defaults (saving each signal's pre-shell `sigaction` before first modification):
    - `SIGINT`: installs the unified handler (without `SA_RESTART`) unless already overridden by a user `fn sigint`.
    - `SIGQUIT` and `SIGTERM`: installs `SIG_IGN` unless already overridden by a user `fn sigquit` / `fn sigterm`.
    - `SIGTSTP`, `SIGTTIN`, `SIGTTOU`: when job control has a controlling terminal (`Jobs::has_terminal()`), installs `SIG_IGN` (outside `PipelineScope`, which temporarily catches `SIGTSTP` and restores `SIG_IGN` on drop).
  - Sets `INTERACTIVE_ACTIVE = true`.
  - On drop: sets `INTERACTIVE_ACTIVE = false`, restores pre-shell `sigaction` for all signals still owned by interactive defaults (and `Shell::drop` restores any user-installed signal handlers too), and decrements the self-pipe refcount.
- **User trap & ignore lifecycle (`Shell::set_signal_handler` — called from both `Command::Function` and `Command::NameFunction`):**
  - Distinguish three desired states for manageable signals (`SIGHUP`, `SIGINT`, `SIGQUIT`, `SIGALRM`, `SIGTERM`, `SIGUSR1`, `SIGUSR2`):
    1. **Empty body (`fn sig<name> {}` where `matches!(body, Command::List(cmds) if cmds.is_empty())`):**
       - Installs `SIG_IGN`, sets bit `(1 << signal)` in `USER_IGNORED`, clears any pending bit for `signal` in `PENDING_TRAPS` (and clears `SIGINT_TRAPPED` + `INTERACTIVE_INT` if `signal == SIGINT`).
    2. **Non-empty body (`fn sig<name> { ... }`):**
       - Clears bit `(1 << signal)` from `USER_IGNORED`, installs the unified handler (without `SA_RESTART`), and if `signal == SIGINT` sets `SIGINT_TRAPPED = true` and clears any stale `INTERACTIVE_INT`.
    3. **Deleted (`fn sig<name>` with no body):**
       - Clears bit `(1 << signal)` from `USER_IGNORED` (and `SIGINT_TRAPPED = false` if `signal == SIGINT`).
       - If `INTERACTIVE_ACTIVE` is true:
         - `SIGINT` → restores/keeps the unified interactive unwind handler (never `SIG_DFL` death!).
         - `SIGQUIT` / `SIGTERM` → restores interactive default `SIG_IGN`.
         - Other signals (`SIGHUP`, `SIGALRM`, `SIGUSR1`, `SIGUSR2`) → restores saved pre-shell `sigaction`.
       - If `INTERACTIVE_ACTIVE` is false → restores saved pre-shell `sigaction`.
  - Because every transition updates the actual kernel disposition (rather than returning early when `signal_handlers.contains_key(&signal)`), redefining `fn sigint {}` ↔ `fn sigint { echo caught }` ↔ `fn sigint` always works in any order.
- **Pipeline scope (`PipelineScope`, replacing `PipelineInterrupt`):**
  - Increments `PIPELINE_DEPTH`, acquires a refcount on the shared self-pipe (opening it if non-interactive), and installs the unified handler for `SIGTSTP` and `SIGCHLD` (plus `SIGINT` only if `SIGINT` is neither interactive-active, user-trapped, nor user-ignored).
  - On drop: decrements `PIPELINE_DEPTH`, restores only the handlers this scope installed (e.g., `SIGTSTP` returns to interactive `SIG_IGN` when job control is active; never clobbers interactive, user-trapped, or user-ignored `SIGINT`), clears `PIPELINE_SIGNAL` when `PIPELINE_DEPTH == 0`, and releases its self-pipe refcount.
- **Wait scope (`WaitScope`):**
  - Used around interruptible waits (`Jobs::wait`, `process::wait_interruptible`) when interactive or when user traps are installed.
  - Acquires a refcount on the shared self-pipe and ensures `SIGCHLD` has the unified handler installed (without `SA_RESTART`) so child termination immediately wakes `poll(WAKE_READ)`.
  - On drop: restores `SIGCHLD` (if installed by this scope) and releases its self-pipe refcount.

#### Forked Child Reset (`jobs::reset_interrupt_in_child()` & `Launch::in_child()`)
Every forked child must call `reset_interrupt_in_child()` (in `Shell::enter_subshell`, `PipelineRelay::start`, `Capture::spawn`, `CompletionWorker::start`), and job-control children additionally run `Launch::in_child()`:
- Snapshot `user_ignored = USER_IGNORED` (and any signal that was already `SIG_IGN` on shell entry) before resetting child globals.
- Reset `INTERACTIVE_ACTIVE = false`, `SIGINT_TRAPPED = false`, `USER_IGNORED = 0`, `PIPELINE_DEPTH = 0`, `INTERACTIVE_INT = false`, `PIPELINE_SIGNAL = 0`, `PENDING_TRAPS = 0`.
- Close `WAKE_READ`/`WAKE_WRITE` and reset self-pipe refcount to 0.
- Signal disposition reset in children (matching POSIX XCU 2.11):
  - Any signal whose current `sa_sigaction` is our unified catching handler is reset to `SIG_DFL` (caught traps are always reset to `SIG_DFL` in children).
  - Interactive-default `SIG_IGN` signals (`SIGQUIT`, `SIGTERM`, `SIGTSTP`, `SIGTTIN`, `SIGTTOU`) are reset to `SIG_DFL` in `Launch::in_child()` (and in subshells/captures via `reset_interrupt_in_child()`) **only if** that signal is **not** in `user_ignored` and was **not** already `SIG_IGN` before `rcrs` started.
  - Explicitly user-ignored signals (`fn sigint {}`, `fn sigquit {}`, `fn sigterm {}`, etc.) and pre-shell inherited `SIG_IGN` signals remain `SIG_IGN` across `fork`/`exec`!
  - `Launch::in_child()` also includes `SIGTERM` alongside `SIGINT`, `SIGQUIT`, `SIGTSTP`, `SIGTTIN`, `SIGTTOU`, `SIGPIPE` when resetting shell-owned defaults to `SIG_DFL`, skipping any signal that is user-ignored or pre-shell-ignored.
- **Non-job-control asynchronous jobs (`Command::Background` when `self.jobs.is_none()`):**
  - In the forked child setup closure (after `reset_interrupt_in_child()`), set `SIGINT` and `SIGQUIT` to `SIG_IGN` per POSIX XCU 2.11 and classic `rc`.
- In `Shell::enter_subshell`: disarm `Shell`'s `InteractiveGuard` and `signal_handlers` map without running parent `sigaction` restoration on child drop.

#### FD Reservation
Keep `jobs::reserve_interrupt_descriptors(fds, minimum)` operating on the active `WAKE_READ`/`WAKE_WRITE` descriptors (already invoked by `Shell::reserve_descriptors` before every redirection and pipeline setup).

---

### 2. Interactive Mode Lifecycle (`src/main.rs`, `src/session.rs`, `src/core/eval.rs`)

- **Activation:** In `src/main.rs`, right after creating the interactive `Shell` (for both `editing` and non-editing `Session::read` interactive branches, before `session.startup(&mut shell)`), call `shell.set_interactive(true)?`.
- **Non-interactive paths:** `-c`, script files, and `run_stdin` do **not** call `set_interactive(true)`. They remain on standard OS `SIGINT` semantics unless the script defines `fn sigint`.
- **Idle prompt vs evaluation boundary:**
  - In `Session::edit`: `Editor::read` runs in raw mode (`ISIG` disabled), handling keyboard `Ctrl-C` as byte `0x03` (`Outcome::Interrupted`) and already treating `EINTR` in `poll()` as `Byte::Tick` (`src/editor/input.rs`). Right before `Session::evaluate` calls `shell.run(source)`, clear any stale unconsumed `INTERACTIVE_INT` that may have arrived from an external `kill -INT` while idle at the prompt, so it cannot spuriously abort the newly submitted command. (Queued `PENDING_TRAPS` are kept so user traps still dispatch.)
  - In `Session::read` (`rcrs -i` without raw-mode editor): update `ScriptStdin::read` (`src/main.rs`) or pass an interrupt-aware reader so that when `read`/`poll` gets `EINTR` and an interactive `SIGINT` is pending, `Session::read` clears the flag, discards any partial multiline `source` buffer, prints a newline to stderr, and re-prompts cleanly instead of looping silently or dying. If a user `fn sigint` trap arrived while waiting for input, dispatch `shell.dispatch_signal_traps()` and re-prompt if `source` was empty.
- **No spurious error output on interactive interrupt:** When `Shell::run` unwinds via `Flow::Interrupted(SIGINT)`, it returns `Ok(shell.status())` (not `Err(...)`), so `Session::evaluate` does not print `rcrs: ...`, updates `*status`, does not display a stale data result, and emits the paired semantic-prompt `command_end` marker.
- **Foreground editor / utility callbacks (`run_foreground_utility`, `run_foreground_callback`):**
  - `run_foreground_utility` (used by `$VISUAL`/`$EDITOR` in `src/session/buffer_editor.rs` and `man` in `src/session/help_host.rs`) runs via `run_words` at `entry_depth == 1`, so `Flow::Interrupted(SIGINT)` resets to `Flow::Normal` on return; `run_foreground_utility` restores `$status` and returns the non-zero status so `buffer_editor::edit_file` preserves the draft as specified in `docs/specs/quality-of-life.md`.
  - *(Builder-check call)* Suppress WCE `fn sigint` synthesis (`utility_depth > 0`) **strictly inside `run_foreground_utility`** (canceling `$VISUAL`/`$EDITOR` or `man` should abort that utility without firing the shell's `fn sigint` trap). Leave user-bound key commands (`KeymapConfig::run` in `src/session/keymap.rs`, which invokes `Shell::run_words` directly and can run arbitrary shell functions) on normal interactive interrupt/trap behavior without an extra suppression hook.

---

### 3. Evaluator-Wide Interrupt Unwinding & Trap Dispatch

#### Unified Check & Interrupt Helpers (`src/core/eval.rs`)
Replace `check_pipeline_interrupt()` / `interrupt_pipeline()` with:
- `Shell::check_interrupt(&mut self) -> bool`:
  1. If `matches!(self.flow, Flow::Interrupted(_))` → `true`.
  2. If `self.parent_pipeline_stage` and `jobs::pipeline_interrupt()` is `Some(sig)` → `self.trigger_interrupt(sig); true`.
  3. If `self.interactive` and `jobs::take_interactive_interrupt()` is `true` → `self.trigger_interrupt(libc::SIGINT); true`.
  4. Otherwise → `false`.
- `Shell::trigger_interrupt(&mut self, signal: i32)`:
  - Sets `self.flow = Flow::Interrupted(signal)`.
  - Calls `self.update_status(vec![Outcome::signal(signal)])`.
  - Calls `self.take_data_result()`.
- `Shell::has_pending_trap(&self) -> bool`: checks `jobs::has_pending_traps()`.
- `Shell::dispatch_signal_traps(&mut self) -> Result<(), Error>`:
  - Atomically swaps `PENDING_TRAPS` to 0 and runs each defined signal function in bit order.
  - *(Builder-check call — matches POSIX/Bash/Zsh)* Snapshots and restores `$status` (alongside the existing `data_result` snapshot/restore) around trap execution **unless** the trap sets `Flow::Exit` or `Flow::Errexit` (e.g., `fn sigterm { echo caught; exit 42 }` keeps exit status `42`, whereas `fn sigint { echo caught }` after a `SIGINT`-killed foreground job or inside `if ({ /bin/sleep 10 }) echo yes` does not overwrite `$status` to `0` and flip branch truthiness).
  - `fn sigint` runs through ordinary `rc` function invocation (`call_function` / `call_value`), so `return` inside a trap returns from the trap function itself (and is consumed normally). Only `Flow::Exit`, `Flow::Errexit`, `Flow::Break`, `Flow::Continue` (when inside a loop), or a nested `Flow::Interrupted(_)` escape `dispatch_signal_traps()`; when flow becomes non-`Normal`, stop dispatching remaining work in the current scope so `fn sigint { break }` or `fn sigint { exit 1 }` takes effect immediately.

#### Safe Check & Dispatch Points Across the Evaluator
Ensure every loop, list, stage, and callback checks interrupts and dispatches traps promptly:
1. **`eval_output`:** calls `check_interrupt()` on entry and in `finish_runtime_failure()`.
2. **`eval_list_output`:** calls `check_interrupt()` before each statement and `dispatch_signal_traps()` after each statement (already present; verify it respects non-`Normal` flow set by traps).
3. **`Command::While`:** before each test and after each iteration body, call `check_interrupt()` and `dispatch_signal_traps()` (breaking immediately if flow is no longer `Normal` or after `end_iteration()`). This fixes both default `while (true) true` unwinding and `fn sigint { ... }` inside tight single-command loops.
4. **`Command::For`:** before each iteration body (and after `end_iteration()`), call `check_interrupt()` and `dispatch_signal_traps()`.
5. **`Command::And` / `Command::Or` / `Command::If` / `Command::Not` / `Command::Switch`:** `eval_output` already stops further evaluation when `Flow::Interrupted(_)` is set; verify `Command::Switch` case-pattern matching loop also stops if expansion was interrupted.
6. **`eval_data_pipe` (`src/core/eval/structured.rs`):** check `check_interrupt()` before each stage and `dispatch_signal_traps()` after each stage, breaking immediately if `!matches!(self.flow, Flow::Normal)`.
7. **`apply_byte_result` (`src/core/eval/structured.rs`):** replace `check_pipeline_interrupt()` with `check_interrupt()`.
8. **Structured callbacks (`Shell::callback` & `structured_builtin` in `src/core/eval/structured.rs`):**
   - Before and after `call_value`, check `check_interrupt()` and `dispatch_signal_traps()`.
   - If `!matches!(self.flow, Flow::Normal)` (e.g., `Flow::Interrupted(_)`, `Flow::Exit`, `Flow::Errexit`), return an internal unwind sentinel error from the callback closure to break out of `operations::operate` immediately; in `structured_builtin`, when `self.check_interrupt() || !matches!(self.flow, Flow::Normal)`, discard the sentinel error cleanly without setting status 1 or printing `"command produced no structured result"`.
9. **Word expansion (`Shell::expand` / `Shell::arguments`):**
   - When `WordKind::Substitute` (`capture`) unwinds via `Flow::Interrupted(_)`, do **not** treat it as a normal substitution failure (`Error::substitution_failure`); return `Ok(Vec::new())` with `self.flow = Flow::Interrupted(SIGINT)` so `eval_output` unwinds cleanly without printing a substitution error or running the surrounding command!
   - Between word expansions in `fields` / `word_fields` / `typed_arguments`, bail early if `check_interrupt()` is true.

#### Foreground Job WCE Handling (`run_job_output_with`, `fg`, `pipeline`)
Add a single helper `Shell::handle_foreground_sigint(&mut self, outcomes: &[WaitOutcome]) -> Result<(), Error>` (used after `Jobs::start`, `Jobs::foreground` (`fg`), and `ForegroundPipeline::wait_stage`):
- Checks whether `self.interactive` (or `self.parent_pipeline_stage`), `self.jobs.as_ref().is_some_and(Jobs::has_terminal)`, and any outcome in `outcomes` is `WaitOutcome::Signaled { signal: libc::SIGINT, .. }`.
- Also skips WCE trap synthesis when inside `run_foreground_utility` (`utility_depth > 0`).
- If `SIGINT` death occurred:
  - **`fn sigint {}` (user-ignored `SIGINT`)**: do **not** unwind and do **not** queue a trap (record the job's `outcomes` normally).
  - **No `fn sigint` installed:** call `self.trigger_interrupt(libc::SIGINT)` (sets `Flow::Interrupted(SIGINT)` and updates `$status` via `Outcome::signal(SIGINT)`).
  - **Non-empty `fn sigint { ... }` installed (Option 2):** keep `self.flow = Flow::Normal`, record the job's `outcomes` into `$status`, queue `SIGINT` into `PENDING_TRAPS` (bit-OR deduplicates automatically if `PipelineRelay` already relayed it), and let `dispatch_signal_traps()` invoke `fn sigint` once!
- Note for `run_job_output_with` inside `foreground_pipeline`: preserve existing `WaitOutcome::Stopped(signal)` -> `trigger_interrupt(signal)` behavior unchanged.

#### Interruptible Blocking Waits & Reads
1. **`read_pipeline_input` (`src/core/process.rs`) & `wait_for_interruptible_input` (`src/jobs.rs`):**
   - Generalize `wait_for_pipeline_input(fd)` so that whenever `WAKE_READ >= 0`, `poll([WAKE_READ, fd])` checks for **any** actionable interrupt:
     - `pipeline_interrupt().is_some()` (when inside a pipeline)
     - `interactive_interrupt()` (when interactive and untrapped)
     - `has_pending_traps()` (so user traps like `fn sigint` or `fn sigterm` wake a blocked `capture` or `:read`)
   - When woken by any of those, return `Err(io::ErrorKind::Interrupted.into())` instead of retrying `read()`.
   - In `Shell::capture`:
     - Read loop: if `read_pipeline_input` returns `Interrupted`:
       - If `check_interrupt()` is true → drop `children` (which kills & reaps the capture child) and return cleanly with `Flow::Interrupted(SIGINT)`.
       - If a user trap is pending (`has_pending_trap()`) → run `dispatch_signal_traps()`; if the trap changed `flow` (e.g., `exit`, `errexit`, `break`, `continue`, or `Interrupted`), drop `children` and unwind; otherwise resume reading!
     - Child wait (`children.wait()`): use interruptible wait (below) with the exact same interrupt vs trap handling!
     - **Capture process-group cleanup:** Put `capture` children in the shell's own process group (current behavior) so terminal `Ctrl-C` delivers `SIGINT` directly to both the capture child and any grandchildren (e.g., ``x=`{/bin/sh -c '/bin/sleep 10'}``). When unwinding on `SIGINT`, `process::Children::drop` sends `SIGKILL` and `reap_blocking`s any capture child that ignored `SIGINT` or outlived EOF.
   - In `:read` (`read_document` in `src/core/eval/structured.rs`):
     - *(Builder-check call — matches `wait` and POSIX/Bash/Zsh `read`)* Refactor `read_document` (or its error handling in `structured_builtin`) to distinguish untrapped interactive unwind vs user trap wakeup:
       - On untrapped interactive interrupt (`check_interrupt()` is true): unwind silently with `Flow::Interrupted(SIGINT)` and no error diagnostic.
       - On user trap wakeup (`has_pending_trap()` is true): peek the pending trapped signal(s), set `$status` to dialect-canonical `Outcome::signal(sig)`, run `dispatch_signal_traps()` (which preserves `$status` unless the trap exits), and abort `:read` cleanly without re-blocking forever on stdin and without printing a spurious `rcrs: -: interrupted` diagnostic.
2. **Interruptible `wait` (`Jobs::wait` in `src/jobs.rs` & `process::wait_interruptible` in `src/core/process.rs`):**
   - Install a `WaitScope` (opening/refcounting the wakeup pipe and installing `SIGCHLD` wakeup).
   - Loop:
     1. Check `waitpid_once(target, flags | WNOHANG)` first (race-free because `SIGCHLD` is already installed).
     2. If no child event yet, check if interactive interrupt, pipeline interrupt, or pending trap is set → return `Err(io::ErrorKind::Interrupted)`.
     3. Otherwise `poll(&[WAKE_READ], -1)` and drain `WAKE_READ`, then repeat.
   - In `builtin("wait")` (`src/core/eval.rs`):
     - On `Interrupted`:
       - If `self.check_interrupt()` is true → return `Ok(true)` with `Flow::Interrupted(SIGINT)` set, **leaving all background jobs running** in `self.jobs` / `self.children`.
       - If `self.has_pending_trap()` is true → *(Builder-check call)* peek the lowest pending trapped signal `sig`, record dialect-canonical `self.update_status(vec![Outcome::signal(sig)])` (`signal: interrupt` in Plan9Port, `sigint` in Rakitzis—not literal `128+sig`), run `self.dispatch_signal_traps()?` (which preserves `$status` unless the trap exits), and return from `wait` immediately (leaving background jobs running) rather than re-blocking indefinitely, so `fn sigint { echo stopped }; /bin/sleep 30 & wait; echo after` prints `stopped`, preserves `SIGINT` status on `wait`, and moves on to `echo after`.
3. **Byte pipelines (`Shell::pipeline` & `Jobs::finish_pipeline`):**
   - Preserve all existing local-tail byte pipeline behavior (`PipelineRelay`, `SIGTSTP` suspension into job table, `SIGINT` killing producers and unwinding).
   - Ensure `finish_pipeline` checks both `pipeline_interrupt()` and `interactive_interrupt()` and that dropping `PipelineScope` leaves the outer `InteractiveGuard`'s `SIGINT` handler intact.

---

### 4. Resource Cleanup & Terminal Reclamation on Unwind

| Resource | Cleanup Mechanism on `Flow::Interrupted(_)` |
| --- | --- |
| Temporary redirections (`>file`, `>[2=1]`, `<<EOF`) | `RestoreFds` RAII drop restores original FDs and descriptor flags (`FD_CLOEXEC`) automatically as frames return. |
| Command substitutions (`` `{...} ``) | `process::Children::drop` sends `SIGKILL` and `reap_blocking`s the capture child; read pipe `OwnedFd` closes on drop. |
| Process substitutions (`<{...}`, `>{...}`) | In `eval_output` teardown (`self.substitutions.drain(resource_base..)`): when `matches!(self.flow, Flow::Interrupted(_))`, drop the parent pipe FD **and** send `SIGKILL` + `reap_blocking(pid)` instead of deferring to `self.children`, ensuring sleepers like `cat <{/bin/sleep 10}` terminate immediately and leave no zombies or leaked processes. |
| Foreground jobs & pipelines | `Foreground::drop` restores `tcsetpgrp` and saved `termios` modes; `ForegroundPipeline::terminate` kills and reaps pipeline stages. |
| Temporary variable assignments (`x=1 cmd`) | Restored as frames unwind (`restore_temporary_status` already preserves `$status` across `Flow::Interrupted(_)`!). |
| Partial structured data result | Cleared by `trigger_interrupt` and `run_input`. |
| Top-level `Flow` state | `Shell::run_input` resets `Flow::Interrupted(_)` to `Flow::Normal` when `entry_depth == 1`, leaving `$status` set to `Outcome::signal(SIGINT)` and ready for the next interactive command. |

---

## Verification & PTY Regression Matrix

Add a dedicated integration test suite (`tests/interrupt.rs`) using the same isolated-subprocess / `forkpty` or `openpty` + `TIOCSCTTY` controlling-terminal harness pattern as `tests/jobs.rs` and `tests/editor.rs` (running cleanly on both macOS and Linux, with clean environment and bounded timeouts so no test can hang or leak children).

### Required Test Cases
1. **Tight shell loop:** `while (true) true; echo ran >after` + `Ctrl-C` → shell survives, returns to prompt, `after` does not exist, `$status` indicates interrupt, subsequent `echo survived` succeeds.
2. **Command substitution:** ``x=`{/bin/sleep 10}; echo ran >after`` + `Ctrl-C` → shell survives, capture child is reaped/gone, `after` does not exist, subsequent command succeeds.
3. **Function wrapping foreground external command:** `fn testfn { /bin/sleep 10; echo ran >after }; testfn` + `Ctrl-C` → shell survives, `after` does not exist, subsequent command succeeds.
4. **Simple foreground external command:** `/bin/sleep 10` + `Ctrl-C` → shell survives, interrupt status recorded, subsequent command succeeds.
5. **Byte pipeline:** `true | /bin/sleep 10; echo ran >after` and `/bin/sleep 10 | cat; echo ran >after` + `Ctrl-C` → shell survives, pipeline producers reaped, `after` does not exist, terminal restored.
6. **Nested interactive shell:** launch inner `$0 -p -i`, run `while (true) true`, send `Ctrl-C` → inner shell returns to inner prompt, runs a follow-up command, exits cleanly, outer shell regains terminal and continues.
7. **Structured callback loop:** `:each` / `:map` over a sequence executing a slow step or large loop (followed by `; echo ran >after`) + `Ctrl-C` → unwinds cleanly with no spurious missing-result diagnostic, `after` does not exist, subsequent command succeeds.
8. **`Ctrl-C` while waiting:** `/bin/sleep 30 & wait; echo ran >after` + `Ctrl-C` → `wait` unwinds promptly, `after` does not exist, `jobs` still reports the background job running (then cleaned up before exit).
9. **Multiple commands on one line:** `/bin/sleep 10; echo ran >after` + `Ctrl-C` → `after` does not exist.
10. **Temporary redirection & process substitution cleanup:**
    - `{ /bin/sleep 10 } >redirected` + `Ctrl-C` → stdout is restored to PTY for the next command.
    - `cat <{/bin/sleep 10}; echo ran >after` + `Ctrl-C` → shell survives, `after` does not exist, and the process-substitution sleeper is terminated (verified by PID check).
11. **Explicit `fn sigint` (Option 2 + POSIX `SIG_IGN` empty-body semantics):**
    - `fn sigint { echo caught; break }; while (true) true; echo after` + `Ctrl-C` → prints `caught` and `after`, shell stays alive.
    - `fn sigint { echo caught }; fn testfn { /bin/sleep 10; echo after }; testfn` + `Ctrl-C` → prints `caught` **once** and runs `after`; `$status` inside `if ({ /bin/sleep 10 }) echo yes` stays failure (trap preserves `$status`).
    - `fn sigint { echo caught }; fn sigint; while (true) true; echo after` + `Ctrl-C` → deleting `fn sigint` restores default interactive unwind (shell survives, `after` does not run).
    - `fn sigint { echo caught }; /bin/sleep 30 & wait; echo after` + `Ctrl-C` → prints `caught` promptly, moves on to `after`, background job still running.
    - `fn sigint {}` (empty ignore body) → `Ctrl-C` during a foreground child (e.g., `/bin/sh -c 'trap; echo READY; sleep 10'` or short sleeper) does **not** kill the child (`SIG_IGN` inherited); redefining `fn sigint { echo caught }` switches back to caught; deleting `fn sigint` restores default interactive unwind.
12. **POSIX interactive default ignores (`SIGQUIT` / `SIGTERM` / `SIGTSTP`) & non-job-control `&`:**
    - `Ctrl-\` (`SIGQUIT`, `0x1c`) during `while (true) true` does not kill interactive `rcrs`, while `Ctrl-\` during foreground `/bin/sleep 10` terminates `sleep` (`SIG_DFL` restored in child) and returns to the prompt.
    - `SIGTERM` sent to interactive `rcrs` is ignored by default (while `fn sigterm { echo term }` catches it, and foreground children still receive `SIG_DFL` for `SIGTERM`).
    - Non-job-control background job (`rcrs -c '/bin/sh -c "trap" &'`) inherits `SIG_IGN` for `SIGINT` and `SIGQUIT`.
13. **Non-editing interactive mode (`Session::read`):** `rcrs -p -i` (non-raw / piped or non-editing path) survives `SIGINT` and discards incomplete multiline input.
14. **Non-interactive control:** `rcrs -c 'while (true) true'` (no `fn sigint`) still terminates from `SIGINT`.
15. **Terminal mode reclamation:** after interrupting a foreground command that modifies terminal flags or during shell evaluation, verify `tcgetpgrp` returns to the shell and `ICANON`/`ECHO` modes are intact on the next command.

---

## Left to the Builder

- Exact struct/method naming and internal decomposition of the signal coordinator module inside `src/jobs.rs` (e.g., whether to place the low-level signal/self-pipe helper in a private submodule `src/jobs/interrupt.rs` to keep `src/jobs.rs` readable).
- Exact internal sentinel representation used to unwind `operations::operate` callbacks in `src/core/eval/structured.rs` (while keeping `src/data` strictly Layer 0 with no dependency on `core` or `jobs`).
- Exact helper layout in `tests/interrupt.rs` (synchronization markers, PTY setup helpers, PID cleanup guards) as long as all 15 matrix scenarios are deterministically verified without sleeps/flakes.
- Exact `cargo test`, `tests/module_graph.rs`, `explainer/lab`, and `tests/run-rakitzis.sh` verification sequencing during implementation.
