# Unix Process Boundary and Fork Safety Design

**Date:** 2026-12-25  
**Status:** Draft (pending review)  
**Scope:** Focused modularity and safety slice consolidating the overlapping Unix process, file-descriptor, and fork-safety findings from [01-modularity.md](../../architecture-review/01-modularity.md) (M5), [03-dependencies.md](../../architecture-review/03-dependencies.md) (P1 Unix FFI), [04-language-choice.md](../../architecture-review/04-language-choice.md) (P1 post-fork and FD ownership), and [07-security.md](../../architecture-review/07-security.md) (S7-09).

---

## Intent and Why

`rcrs` is a standalone Unix shell whose core execution model intentionally uses `fork()` followed by continued Rust evaluation for subshells, command substitutions, pipelines, foreground callbacks, prompt/menu capture, and asynchronous tab completion. Today, the low-level Unix plumbing behind those features is duplicated across six modules (`src/core/process.rs`, `src/core/eval.rs`, `src/jobs.rs`, `src/session/capture.rs`, `src/session/completion_worker.rs`, `src/completion/provider.rs`, and `src/tutorial/process.rs`).

That duplication has already introduced subtle inconsistencies and hidden safety assumptions:

1. **Repeated raw `libc` boilerplate with drifting behavior:**
   - Close-on-exec pipes are implemented 3 separate times (`core/process.rs`, `jobs.rs`, `session/capture.rs`), all using two-step `pipe` + `fcntl(FD_CLOEXEC)` even on Linux where atomic `pipe2` is available.
   - Relocating descriptors above stdin/stdout/stderr (`F_DUPFD_CLOEXEC`) is implemented 3 times.
   - Setting `O_NONBLOCK` is implemented 4 times—and two of them (`jobs.rs`, `session/capture.rs`) call `F_SETFL(O_NONBLOCK)` directly, clobbering any existing file status flags, instead of `F_GETFL | O_NONBLOCK`.
   - `EINTR`-retrying `waitpid` loops are implemented 4 times.
   - RAII "kill process group and reap on drop" guards are implemented 3 times, while `session/completion_worker.rs` puts its worker in a dedicated process group (`setpgid(0, 0)`) yet sends `SIGKILL` to `pid` instead of `-pid` on timeout/drop, risking surviving descendant subprocesses.
2. **Implicit fork-safety contract:**
   - Continuing arbitrary Rust evaluation after `fork()` is only sound when the evaluating process is strictly single-threaded. Today `core::process::spawn()` wraps `libc::fork()` in a safe function with no `unsafe` boundary, the other three fork sites call `libc::fork()` directly, and `src/lib.rs` exports `Shell` publicly as if it were safe to embed in an arbitrary multithreaded Rust application.
3. **Fragile child FD ownership:**
   - Child setup closures in `src/core/eval.rs` manually call `close_fd(owned.as_raw_fd())` on `OwnedFd` values still living in parent stack frames, relying on `_exit()` to prevent Rust destructors from double-closing them.
   - `capture` and `ProcessSubstitute` create pipes with `channel()` (which may allocate fd `0` or `1` if a standard stream is closed) without a single ownership-safe `install_fd` primitive.

This design creates one small, audited internal `unix` module wrapping `libc` directly (zero new dependencies), moves all shared low-level primitives and safety contracts there, fixes the concrete defects above, and leaves each subsystem's distinct high-level execution policy untouched.

---

## Goals, Non-Goals, and Anti-Goals

### Goals

1. **Single internal Unix primitives module (`src/unix.rs`):** Centralize close-on-exec pipes, FD relocation/installation, `O_NONBLOCK` preservation, descriptor flag queries, `EINTR`-safe `waitpid`, process-group signaling, an RAII process-group cleanup guard, and a single `unsafe` fork entry point.
2. **Explicit single-threaded CLI & fork contract:**
   - Document `src/lib.rs` and `Shell` as internal to the `rcrs` CLI binary and test suite (`publish = false`), not a general multithreaded Rust embedding API.
   - Route every production `fork()` call through one `unsafe fn fork_single_threaded()` primitive with explicit `// SAFETY:` comments at each call site.
   - Guarantee that forked children cannot unwind into parent destructors (including `OwnedFd`s) even on panic before calling `_exit()`.
3. **Fix all concrete plumbing defects found in the audit:**
   - Atomic `pipe2(O_CLOEXEC)` on Linux with audited `pipe` + `F_SETFD(FD_CLOEXEC)` on macOS.
   - `set_nonblocking` always preserves existing flags (`F_GETFL | O_NONBLOCK`).
   - `session/completion_worker.rs` kills the worker process group (`-pid`) on timeout/drop escalation rather than only `pid` (covering all same-PGID worker descendants, such as rc subshells/substitutions; separately-grouped external helpers in `completion/provider.rs` retain `.process_group(0)` + cooperative shutdown).
   - Ownership-safe `install_fd(OwnedFd, RawFd)` handling both `old == new` and `old != new`; clean FD handling across `eval.rs` (`capture`, `ProcessSubstitute`, `pipeline`, `run_foreground_callback`).
4. **Suite-wide single-threaded fork test isolation:**
   - Stop `tests/jobs.rs` from bypassing the library crate via `#[path = "../src/jobs.rs"]`; import `rcrs::jobs` directly.
   - Uphold `fork_single_threaded()`'s safety contract across the entire test suite so no test executes non-async-signal-safe Rust code post-fork inside Cargo's multithreaded `libtest` harness (migrating existing forking in-process tests in `tests/jobs.rs`, `tests/core_language.rs`, `tests/native_namespaces.rs`, and `completion_worker`, plus all new regression tests, into clean single-threaded subprocesses).

### Non-Goals

- **No new runtime crate dependencies** (no `rustix`, `nix`, async runtime, or process-management crate).
- **No general Rust library embedding API** for `Shell`. `rcrs` remains a standalone Unix CLI shell.
- **No unified background-worker runner.** `session/capture.rs`, `session/completion_worker.rs`, `completion/provider.rs`, and `tutorial/process.rs` keep their own I/O loops, deadlines, output limits, wire protocols, and cancellation policies.
- **No behavioral changes to shell execution or interactive UX.** Specifically, the P0 interactive Ctrl-C unwinding fix (`05-feature-gaps.md`), `posix_spawn` external-command optimization (`04-language-choice.md` P2), and terminal/termios handling in `src/editor/input.rs` are out of scope for this slice.
- **No changes to LSP threading.** `src/main.rs` already branches directly into `--lsp` without constructing a `Shell`; this separation is preserved as-is.

### Anti-Goals

- Introducing any background thread into the evaluating CLI process or accepting a dependency that spawns helper threads.
- Merging interactive TTY job control (`jobs.rs`) with ephemeral background workers (`capture.rs`, `completion_worker.rs`, `provider.rs`, `tutorial/process.rs`) into a generic "process manager."
- Breaking `completion_worker`'s cooperative `UnixStream::shutdown` + 250 ms grace period or delayed-poll behavior.
- Weakening real PTY, descriptor-collision, or process-group tests by substituting mocks.

---

## Constraints

- **Platforms:** macOS (Apple Silicon and Intel) and Linux (`x86_64` and `aarch64`), Rust edition 2024.
- **Dependencies:** `Cargo.toml` normal dependencies remain unchanged (`libc` only for Unix FFI).
- **Crate boundary:** Both library modules (`core`, `jobs`, `completion`) and binary modules (`session`, `tutorial`) must use the same primitives without duplicating them. Because Cargo treats `src/lib.rs` and `src/main.rs` as separate crates, the shared module lives in the library crate as `#[doc(hidden)] pub mod unix;`.
- **Verification baseline:** All existing Cargo tests (`cargo test --locked -- --test-threads=1`), the Rakitzis trip suite (`tests/run-rakitzis.sh`), and the release archive smoke test (`scripts/release/smoke.py`) must pass with no regressions.

---

## Approaches Considered

Three approaches were evaluated after settling on a standalone CLI model and zero new dependencies:

1. **Approach 1 — Shared internal `unix` primitives module, keeping worker policies separate *(Selected)*:** Centralize low-level Unix syscalls, RAII process-group cleanup, and the explicit `unsafe` fork boundary in `src/unix.rs`, while keeping each subsystem's high-level polling loop, deadlines, wire format, and TTY rules intact. Fixes every concrete bug and removes the copy-pasted syscall glue with minimal regression risk.
2. **Approach 2 — Shared `unix` primitives plus a unified background-worker runner:** Also factor `capture`, `completion_worker`, `provider`, and `tutorial` into one shared polling/timeout engine. Rejected because those four helpers have genuinely different I/O models (blocking 3-pipe `poll`, blocking cooperative provider exchange, event-loop-polled framed/raw pipes, and Unix-socket two-stage shutdown with a retired-PID grace queue); unifying them risks subtle timing regressions for modest line savings.
3. **Approach 3 — Patch defects in place with no shared module:** Fix `O_NONBLOCK`, `kill(-pid)`, `unsafe` fork, and docs in place. Rejected because it leaves 3–4 copies of `pipe`, `fcntl`, `waitpid`, and `fork` scattered across 6 files for future changes to drift again.

---

## Detailed Design

### 1. Crate Boundary and Visibility (`src/lib.rs`, `src/unix.rs`)

- Add crate-level documentation to `src/lib.rs` explicitly stating:
  - The library target exists to share implementation between the `rcrs` CLI binary and the repository's integration tests (`publish = false`).
  - `Shell` and `unix::fork_single_threaded` require a process-wide single-threaded execution model and are not a general-purpose multithreaded Rust embedding API.
  - `--lsp` and `--analyze` are separate entry points; the LSP reader thread never shares a process with shell evaluation.
- Export `#[doc(hidden)] pub mod unix;` from `src/lib.rs`.
- Keep existing `pub mod` exports (`core`, `jobs`, `editor`, `completion`, etc.) intact so existing integration tests continue to compile without churn; narrowing unrelated public module surfaces is deferred to the extension/API boundary slice (M1).

### 2. The `src/unix.rs` Primitive Surface

`src/unix.rs` owns all shared raw `libc` process and file-descriptor primitives. Every `unsafe` block inside `src/unix.rs` carries a local safety rationale; callers outside `src/unix.rs` only write `unsafe` when invoking `fork_single_threaded`.

#### A. Fork and Non-Unwinding Child Boundary

```rust
pub type Pid = libc::pid_t;

pub enum ForkResult {
    Parent(Pid),
    Child,
}

/// Fork the current process, assuming the entire OS process is single-threaded.
///
/// # Safety
/// The caller must guarantee that no other OS threads exist in the current
/// process (including threads started by dependencies or test harnesses) if the
/// child will execute non-async-signal-safe code such as Rust evaluation,
/// allocation, or I/O. The child must terminate via [`child_exit`] without
/// unwinding into parent stack frames.
pub unsafe fn fork_single_threaded() -> io::Result<ForkResult>;

/// Execute `body` in a freshly forked child process, catching any panic so
/// Rust unwinding can never run parent destructors (such as `OwnedFd` drops),
/// and terminate immediately via `_exit`.
pub fn run_in_child(body: impl FnOnce() -> i32) -> !;

pub fn child_exit(code: i32) -> !;
```

- `run_in_child` wraps `body` in `std::panic::catch_unwind(AssertUnwindSafe(body))` and exits with the returned code (or `1` on panic) via `libc::_exit`. This structurally eliminates the hazard flagged in `04-language-choice.md` where an unexpected panic in a forked child could unwind across parent frames and run parent `OwnedFd`/`Drop` destructors.
- All four production fork sites (`core/eval.rs`, `jobs.rs`, `session/capture.rs`, `session/completion_worker.rs`) call `unsafe { unix::fork_single_threaded() }` and enter `unix::run_in_child(...)` on the `ForkResult::Child` branch, each with a concise `// SAFETY:` comment explaining why the process is single-threaded at that site.

#### B. Pipes and File Descriptors

- `pipe_cloexec() -> io::Result<(OwnedFd, OwnedFd)>`
  - On Linux (`#[cfg(target_os = "linux")]`): uses `libc::pipe2(&mut fds, libc::O_CLOEXEC)` so descriptors are atomically close-on-exec from creation.
  - On macOS (`#[cfg(not(target_os = "linux"))]`, where `pipe2` is unavailable): uses `libc::pipe` followed immediately by `F_SETFD(FD_CLOEXEC)` on both ends, wrapped in `OwnedFd` before setting flags so error paths cannot leak descriptors.
- `relocate_above_cloexec(fd: OwnedFd, minimum: RawFd) -> io::Result<OwnedFd>`
  - If `fd.as_raw_fd() < minimum`, duplicates it via `F_DUPFD_CLOEXEC` at `>= minimum` and drops the original; otherwise returns `fd` (ensuring `FD_CLOEXEC` is set).
- `pipe_above(minimum: RawFd) -> io::Result<(OwnedFd, OwnedFd)>`
  - Combines `pipe_cloexec()` and `relocate_above_cloexec(..., minimum)`.
- `dup_above_cloexec(fd: RawFd, minimum: RawFd) -> io::Result<Option<OwnedFd>>`
  - Returns `Ok(None)` when `fd` is closed (`EBADF`), `Ok(Some(OwnedFd))` otherwise.
- `replace_fd(old: RawFd, new: RawFd) -> io::Result<()>`
  - If `old == new`, clears `FD_CLOEXEC` (`make_inheritable(new)`); otherwise calls `dup2(old, new)`.
- `install_fd(source: OwnedFd, target: RawFd) -> io::Result<()>`
  - Ownership-safe descriptor installation: if `source.as_raw_fd() == target`, clears `FD_CLOEXEC` and transfers ownership out of `OwnedFd` via `into_raw_fd()` so dropping does not close `target`; otherwise calls `dup2(source.as_raw_fd(), target)` and drops `source`.
- `descriptor_flags(fd: RawFd) -> io::Result<Option<i32>>`, `set_descriptor_flags(fd: RawFd, flags: i32) -> io::Result<()>`, `make_inheritable(fd: RawFd) -> io::Result<()>`, `close_fd(fd: RawFd)`.
- `set_nonblocking(fd: RawFd) -> io::Result<()>`
  - Always reads current status flags with `F_GETFL` first and writes `flags | O_NONBLOCK` with `F_SETFL`, never clobbering existing flags.

#### C. Wait, Process Groups, and RAII Cleanup Guard

- `set_process_group(pid: Pid, pgid: Pid) -> io::Result<()>`
- `kill_process_group(pgid: Pid, signal: i32) -> io::Result<()>` (sends to `-pgid`, guarding against `pgid <= 0` so a zero/negative bug can never broadcast a signal to the caller's own group or all processes).
- `kill_process(pid: Pid, signal: i32) -> io::Result<()>` (guards against `pid <= 0`).
- `waitpid_once(target: Pid, flags: i32) -> io::Result<Option<(Pid, i32)>>` and `waitpid_retry(target: Pid, flags: i32) -> io::Result<Option<(Pid, i32)>>` (retries on `EINTR`).
- `reap_nonblocking(pid: Pid) -> bool` and `reap_blocking(pid: Pid)` (reaps a child while retrying `EINTR`, returning whether it has been reaped; treats `ECHILD` as already reaped so cleanup cannot spin).
- `ProcessGroupGuard`:
  - Owns an unreaped process group leader `pid: Option<Pid>` (which is also the PGID because the child called `setpgid(0, 0)` or `CommandExt::process_group(0)`).
  - `new(pgid: Pid) -> Self`, `pid(&self) -> Option<Pid>`, `disarm(&mut self)` (call once the child has been reaped normally), and `kill_and_reap(&mut self)` (sends `SIGKILL` to `-pgid`, then `reap_blocking(pgid)`).
  - `Drop` calls `kill_and_reap()`. Because the leader's PID remains reserved in the kernel until reaped, signaling `-pgid` before reaping is free of PID-reuse races.

### 3. Call-Site Migrations

| Module | What changes | What stays owned there |
| --- | --- | --- |
| `src/core/process.rs` | Remove duplicate `spawn`, `channel`, `channel_above`, `replace`, `close_fd`, `make_inheritable`, `descriptor_flags`, `set_descriptor_flags`, `duplicate_above`, `child_exit`, and raw `waitpid` loop; delegate to `crate::unix`. | Evaluator-specific `Outcome`, `Children`, and `read_pipeline_input`. |
| `src/core/eval.rs` | Route both fork sites (`run_foreground_callback` and `fork_eval_output`) through `unsafe { unix::fork_single_threaded() }` + `unix::run_in_child`. In `capture` and `ProcessSubstitute`, allocate pipes with `pipe_above(3)` and transfer/close descriptors cleanly via `install_fd` and `drop` on the child side (`Option<OwnedFd>` moved into setup or explicit drop before evaluation). In `pipeline`, document that `pipes` are allocated via `pipe_above(minimum)` with `FD_CLOEXEC`, close borrowed descriptors in the child before evaluating, and rely on `run_in_child` so unwinding cannot drop parent `OwnedFd`s. In `run_foreground_callback`, replace manual `fcntl(F_DUPFD_CLOEXEC, 3)` with `unix::dup_above_cloexec`. | AST evaluation, `RestoreFds`, `reserve_descriptors`, status/pipeline semantics. |
| `src/jobs.rs` | Remove local `channel`, `duplicate`, `wait_once`, `wait_event`, and `F_SETFL(O_NONBLOCK)`; delegate to `crate::unix` (fixing `O_NONBLOCK` preservation). Route `PipelineRelay::start` through `unsafe { unix::fork_single_threaded() }` + `unix::run_in_child`. Use `unix::kill_process_group` / `unix::kill_process` / `unix::reap_blocking` where applicable. | Job table, `Launch` gate, `Terminal` (`tcsetpgrp`/termios), `Foreground`, `without_sigttou`, `PipelineInterrupt`, `PipelineRelay` protocol. |
| `src/session/capture.rs` | Replace local `pipe`, `private_descriptor`, `F_SETFL(O_NONBLOCK)`, `fork`, `waitpid`, and `cancel`/`Drop` with `rcrs::unix` (`pipe_above(3)`, `set_nonblocking`, `fork_single_threaded` + `run_in_child`, `waitpid_once`, `ProcessGroupGuard`). | 500 ms deadline, framed vs. raw wire protocol (`capture/wire.rs`), nonblocking `poll()` state machine. |
| `src/session/completion_worker.rs` | Route `fork` through `rcrs::unix::fork_single_threaded` + `run_in_child`. Replace `kill(pid, SIGKILL)` with `rcrs::unix::kill_process_group(pid, libc::SIGKILL)` in both `reap()` and `Drop` (killing the worker and all same-PGID descendants such as rc subshells/substitutions). Replace local `wait()` helper with `rcrs::unix::reap_nonblocking` / `reap_blocking`. Document that external helpers spawned by `completion/provider.rs` use their own process groups and rely on cooperative `Shutdown::Both` + `ProcessGroupGuard::drop()` rather than forced `-worker_pid` `SIGKILL`. | `UnixStream` IPC, cooperative `Shutdown::Both`, 250 ms `REAP_GRACE`, `MAX_RETIRED = 8`, 1 MiB reply limit. |
| `src/completion/provider.rs` | Remove local `Process` guard and `nonblocking()`; use `crate::unix::ProcessGroupGuard` and `crate::unix::set_nonblocking`. Retain `.process_group(0)` so each provider can be killed independently on its 125 ms timeout without killing the enclosing completion worker or shell, and document the cooperative-shutdown relationship with `CompletionWorker`. | 125 ms provider deadline, cooperative cancellation check, provider TSV/argument protocol. |
| `src/tutorial/process.rs` | Remove local `Running` guard and `nonblocking()`; use `rcrs::unix::ProcessGroupGuard` and `rcrs::unix::set_nonblocking`. | Synchronous 3-pipe `poll()` loop, 128 KiB output limit, tutorial timeout handling. |

### 4. Test Isolation and Verification Plan

1. **`tests/jobs.rs` library import:** Replace `#[path = "../src/jobs.rs"] mod jobs;` with `use rcrs::jobs::{Jobs, Launch, Started, WaitOutcome};` so `jobs.rs` compiles normally against `crate::unix`.
2. **Suite-wide single-threaded fork test isolation:**
   - No test in the repository may execute non-async-signal-safe Rust code after `fork()` or `forkpty()` inside Cargo's multithreaded `libtest` harness, so the fork-safety contract holds even when contributors run bare `cargo test` without `--test-threads=1`.
   - Keep existing `tests/jobs.rs` unit tests whose forked children only perform async-signal-safe `in_child` / `raise(SIGSTOP)` + `_exit`, with explicit comments documenting why they are async-signal-safe.
   - Migrate existing tests that run nontrivial post-fork Rust code in-process into clean single-threaded subprocesses:
     - `tests/jobs.rs`: `pty_transfers_a_pipeline_and_restores_modes_across_stop_and_resume` (which calls `forkpty()` and runs Rust `pty_session()`). Isolate it via a clean single-threaded subprocess (e.g., a `harness = false` test target or re-execing the test binary into a single-threaded child before `forkpty()`).
     - `tests/core_language.rs`: `status_preserves_dialect_pipeline_and_signal_encodings` and `local_pipeline_restores_closed_destinations_and_reaps_short_producers` (which currently run pipelines on in-process `Shell::new` instances). Migrate the forking portions to `CARGO_BIN_EXE_rcrs` or a clean single-threaded subprocess helper (note: `local_pipeline_restores_closed_destinations_and_reaps_short_producers` inspects an inherited high-FD `FD_CLOEXEC` flag after running a pipeline, so it can either run in an isolated single-threaded subprocess or pass an inherited descriptor into `CARGO_BIN_EXE_rcrs`).
     - `tests/native_namespaces.rs`: tests running command substitutions (`` `{...} ``) on in-process `Shell::new` instances. Migrate to clean single-threaded subprocesses (or audit all remaining `tests/*.rs` files for any other in-process `Shell::run` tests that invoke `fork_single_threaded()` and migrate them as well).
     - `src/session/completion_worker.rs`: run `completed_reply_survives_a_late_editor_poll` and new worker regression tests inside an isolated single-threaded subprocess.
3. **New targeted regression tests:**
   - **`unix` primitives:**
     - `pipe_cloexec` sets `FD_CLOEXEC` on both ends.
     - `set_nonblocking` preserves existing status flags (e.g., `O_APPEND` on a file descriptor) while adding `O_NONBLOCK`.
     - `install_fd` transfers ownership correctly both when `source != target` and when `source == target` (target remains open and inheritable after `install_fd` returns).
     - `ProcessGroupGuard` kills both a spawned process-group leader and a grandchild process it spawned when dropped, and leaves neither alive.
     - `kill_process_group(0, ...)` / `kill_process_group(-1, ...)` returns `Err(InvalidInput)` without sending a signal.
   - **Completion worker same-group descendant cleanup:** In an isolated single-threaded subprocess, a `CompletionWorker` spawns a blocking child process that remains in the worker's own process group (modeling an rc subshell/substitution); after cooperative cancellation is ignored and `REAP_GRACE` expires, forced `-worker_pid` `SIGKILL` escalation terminates and reaps both the worker and its same-PGID child.
   - **Closed-stdout substitution / FD collision:** Running command substitution and process substitution when fd 1 (or a redirected target fd) is closed or collides with a fresh pipe still succeeds without closing the wrong descriptor.
4. **Full suite verification (macOS and Linux CI):**
   - `cargo test --locked -- --test-threads=1` (existing serial CI lane) and a plain `cargo test --locked` check confirming fork-safety under multithreaded `libtest`.
   - `tests/run-rakitzis.sh target/debug/rcrs`
   - `scripts/release/smoke.py` on a packaged archive.

---

## Left to the Builder

- Exact helper naming and internal layout of `src/unix.rs` (single file vs. small `src/unix/` directory), provided the public/internal invariants and contracts above are preserved.
- Exact mechanism for launching isolated single-threaded subprocesses for `tests/jobs.rs`'s PTY test, `local_pipeline_restores_closed_destinations_and_reaps_short_producers`, `tests/native_namespaces.rs`, and `completion_worker` tests (e.g., `CARGO_BIN_EXE_rcrs`, a `harness = false` Cargo integration target, or re-execing the test binary with an env sentinel).
- Whether `jobs.rs` uses `unix::waitpid_once` / `unix::waitpid_retry` directly or adds a small decoded `WaitEvent` enum in `unix.rs` if that cleanly serves both `core/process.rs` and `jobs.rs`.
- Whether `src/completion/provider.rs` and `src/tutorial/process.rs` wrap `std::process::Child` alongside `ProcessGroupGuard` in a tiny local helper so `Child::try_wait()` and `guard.disarm()` stay paired.
