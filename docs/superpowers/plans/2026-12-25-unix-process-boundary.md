# Unix Process Boundary and Fork Safety Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Centralize duplicated raw `libc` Unix pipe, file-descriptor, `waitpid`, process-group, and single-threaded `fork` primitives into one audited internal `src/unix.rs` module, fix all four latent plumbing defects found in the architecture review, and enforce single-threaded fork isolation across the test suite.

**Architecture:** Expose `#[doc(hidden)] pub mod unix;` from `src/lib.rs` so both library modules (`core`, `jobs`, `completion`) and binary modules (`session`, `tutorial`) share identical low-level Unix primitives and one explicit `unsafe` fork boundary (`unix::fork_single_threaded` + `unix::run_in_child`). Keep each subsystem's distinct high-level policy (TTY job control, 500 ms prompt/menu capture wire protocol, cooperative socket completion workers, 125 ms provider exchange, and 3-pipe tutorial polling) in its own module.

**Tech Stack:** Rust (edition 2024), `libc` 0.2 (zero new runtime dependencies), macOS and Linux POSIX APIs, Cargo integration & PTY tests.

**Spec:** [docs/superpowers/specs/2026-12-25-unix-process-boundary-design.md](../specs/2026-12-25-unix-process-boundary-design.md)

## Global Constraints

- Platforms: macOS (Apple Silicon and Intel) and Linux (`x86_64` and `aarch64`), Rust edition 2024.
- Dependencies: zero new normal dependencies in `Cargo.toml` (`libc` only for Unix FFI); `publish = false`.
- Crate boundary: shared Unix primitives live in the library crate as `#[doc(hidden)] pub mod unix;` in `src/lib.rs`; existing `pub mod` exports remain intact.
- Process model: standalone CLI, strictly single-threaded during shell evaluation; `--lsp` remains separated before any `Shell` is constructed; no background threads introduced into the evaluating CLI.
- Behavior preservation: no user-visible changes to shell semantics, exit codes, job-control UX, worker deadlines/limits, or cooperative `completion_worker` shutdown (`250 ms` `REAP_GRACE`, `MAX_RETIRED = 8`, `1 MiB` reply limit).
- Baseline verification: `cargo test --locked -- --test-threads=1`, `cargo test --locked`, `tests/run-rakitzis.sh target/debug/rcrs`, and `scripts/release/smoke.py` must all pass.

## Review Focus

- **Closed standard stream (`0`/`1`/`2`) colliding with a freshly allocated pipe:** `pipe_above(3)` and `install_fd(source, target)` must never close or clobber the target FD when `source == target` or when stdin/stdout/stderr starts closed (pinned in Tasks 1 and 2).
- **Panic inside a forked child before `_exit`:** `run_in_child` must catch panics and exit via `_exit(1)` without unwinding into parent stack frames or dropping parent `OwnedFd`s (pinned in Task 1).
- **Already-reaped, disarmed, or invalid (`<= 0`) PIDs:** `kill_process_group`/`kill_process` must reject `pid <= 0` with `InvalidInput`; `reap_blocking`/`reap_nonblocking` must treat `ECHILD` as already reaped without spinning; `ProcessGroupGuard::disarm()` must suppress `Drop` signaling (pinned in Task 1).
- **Hung completion worker with a same-PGID child ignoring cooperative shutdown:** Forced escalation after `REAP_GRACE` (and on `Drop`) must kill `-worker_pid` so same-group children such as rc subshells do not survive as orphans (pinned in Task 5).
- **Parallel `cargo test` invoking post-fork Rust code in a multithreaded test harness:** Every test that executes non-async-signal-safe Rust code after `fork()`/`forkpty()` must run inside an isolated single-threaded subprocess so bare `cargo test --locked` upholds the fork safety contract (pinned in Tasks 5 and 6).

---

## File Map

- **Create:** `src/unix.rs` — Audited internal `libc` wrappers for pipes, FDs, `O_NONBLOCK`, `waitpid`, process-group signaling, `ProcessGroupGuard`, `fork_single_threaded`, and `run_in_child`, plus unit tests.
- **Modify:** `src/lib.rs` — Crate-level CLI-internal & single-threaded-evaluator docs; `#[doc(hidden)] pub mod unix;`.
- **Modify:** `src/core/process.rs` — Thin evaluator-specific wrapper (`Outcome`, `Children`, `read_pipeline_input`) delegating raw Unix ops to `crate::unix`.
- **Modify:** `src/core/eval.rs` — Explicit `unsafe { crate::unix::fork_single_threaded() }` + `run_in_child` at both fork sites; `pipe_above(3)` + `install_fd` in `capture` and `ProcessSubstitute`; `dup_above_cloexec` in `run_foreground_callback`; documented borrowed-pipe teardown in `pipeline`.
- **Modify:** `src/jobs.rs` — Delegate `channel`, `duplicate`, `wait_once`, `wait_event`, `O_NONBLOCK` preservation, `PipelineRelay` fork, and `kill` helpers to `crate::unix`.
- **Modify:** `src/session/capture.rs` — Replace local pipe, FD relocation, `O_NONBLOCK`, `fork`, `waitpid`, and `Drop` kill/reap with `rcrs::unix`.
- **Modify:** `src/session/completion_worker.rs` — Use `rcrs::unix::fork_single_threaded`, `run_in_child`, `kill_process_group`, `reap_nonblocking`, and `reap_blocking`; isolate unit tests and add same-PGID escalation test.
- **Modify:** `src/completion/provider.rs` — Replace local `Process` guard and `nonblocking()` with `crate::unix::ProcessGroupGuard` and `crate::unix::set_nonblocking`; document `.process_group(0)` + cooperative shutdown boundary.
- **Modify:** `src/tutorial/process.rs` — Replace local `Running` guard and `nonblocking()` with `rcrs::unix::ProcessGroupGuard` and `rcrs::unix::set_nonblocking`.
- **Modify:** `tests/jobs.rs` — Switch from `#[path = "../src/jobs.rs"]` to `use rcrs::jobs::{...}`; isolate `pty_transfers_a_pipeline_and_restores_modes_across_stop_and_resume` in a single-threaded subprocess.
- **Modify:** `tests/core_language.rs` — Add closed-stdout substitution regression tests; isolate in-process pipeline tests into single-threaded subprocesses.
- **Modify:** `tests/native_namespaces.rs` — Isolate the two in-process command-substitution tests into single-threaded subprocesses.

---

### Task 1: Create `src/unix.rs` and document CLI-internal boundary in `src/lib.rs`

**Files:**
- Create: `src/unix.rs`
- Modify: `src/lib.rs`
- Test: `src/unix.rs` (inline `#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `libc`, `std::io`, `std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd, RawFd}`, `std::panic`
- Produces (`rcrs::unix` / `crate::unix`):
  - `pub type Pid = libc::pid_t;`
  - `pub enum ForkResult { Parent(Pid), Child }`
  - `pub unsafe fn fork_single_threaded() -> io::Result<ForkResult>`
  - `pub fn run_in_child(body: impl FnOnce() -> i32) -> !`
  - `pub fn child_exit(code: i32) -> !`
  - `pub fn pipe_cloexec() -> io::Result<(OwnedFd, OwnedFd)>`
  - `pub fn relocate_above_cloexec(fd: OwnedFd, minimum: RawFd) -> io::Result<OwnedFd>`
  - `pub fn pipe_above(minimum: RawFd) -> io::Result<(OwnedFd, OwnedFd)>`
  - `pub fn dup_above_cloexec(fd: RawFd, minimum: RawFd) -> io::Result<Option<OwnedFd>>`
  - `pub fn replace_fd(old: RawFd, new: RawFd) -> io::Result<()>`
  - `pub fn install_fd(source: OwnedFd, target: RawFd) -> io::Result<()>`
  - `pub fn close_fd(fd: RawFd)`
  - `pub fn descriptor_flags(fd: RawFd) -> io::Result<Option<i32>>`
  - `pub fn set_descriptor_flags(fd: RawFd, flags: i32) -> io::Result<()>`
  - `pub fn make_inheritable(fd: RawFd) -> io::Result<()>`
  - `pub fn set_nonblocking(fd: RawFd) -> io::Result<()>`
  - `pub fn set_process_group(pid: Pid, pgid: Pid) -> io::Result<()>`
  - `pub fn kill_process_group(pgid: Pid, signal: i32) -> io::Result<()>`
  - `pub fn kill_process(pid: Pid, signal: i32) -> io::Result<()>`
  - `pub fn waitpid_once(target: Pid, flags: i32) -> io::Result<Option<(Pid, i32)>>`
  - `pub fn waitpid_retry(target: Pid, flags: i32) -> io::Result<Option<(Pid, i32)>>`
  - `pub fn reap_nonblocking(pid: Pid) -> bool`
  - `pub fn reap_blocking(pid: Pid)`
  - `pub struct ProcessGroupGuard` with `pub fn new(pgid: Pid) -> Self`, `pub fn pid(&self) -> Option<Pid>`, `pub fn disarm(&mut self)`, `pub fn kill_and_reap(&mut self)`, and `impl Drop`

- [ ] **Step 1: Add crate-level docs and `#[doc(hidden)] pub mod unix;` to `src/lib.rs`, and create `src/unix.rs` with failing unit tests**

Add crate-level documentation in `src/lib.rs` stating that `rcrs`'s library target is internal to the CLI binary and test suite (`publish = false`), that `Shell` and `unix::fork_single_threaded` require a process-wide single-threaded execution model, and that `--lsp` / `--analyze` are separate entry points. Export `#[doc(hidden)] pub mod unix;`.

Create `src/unix.rs` containing stub signatures (returning `unimplemented!()`) and the following unit tests (using `std::process::Command::process_group(0)` for process-group tests and an isolated single-threaded subprocess for the `run_in_child` panic test so no test runs post-fork Rust in a multithreaded harness):

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    #[test]
    fn pipe_cloexec_sets_close_on_exec_on_both_ends() {
        let (read, write) = pipe_cloexec().unwrap();
        for fd in [&read, &write] {
            let flags = descriptor_flags(fd.as_raw_fd()).unwrap().unwrap();
            assert_eq!(flags & libc::FD_CLOEXEC, libc::FD_CLOEXEC);
        }
    }

    #[test]
    fn pipe_above_relocates_both_ends_and_keeps_cloexec() {
        let (read, write) = pipe_above(20).unwrap();
        assert!(read.as_raw_fd() >= 20);
        assert!(write.as_raw_fd() >= 20);
        for fd in [&read, &write] {
            let flags = descriptor_flags(fd.as_raw_fd()).unwrap().unwrap();
            assert_eq!(flags & libc::FD_CLOEXEC, libc::FD_CLOEXEC);
        }
    }

    #[test]
    fn set_nonblocking_preserves_existing_file_status_flags() {
        let file = OpenOptions::new().append(true).open("/dev/null").unwrap();
        set_nonblocking(file.as_raw_fd()).unwrap();
        let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
        assert!(flags >= 0);
        assert_ne!(flags & libc::O_APPEND, 0);
        assert_ne!(flags & libc::O_NONBLOCK, 0);
    }

    #[test]
    fn install_fd_handles_distinct_and_identical_descriptors() {
        let (src, _keep) = pipe_above(30).unwrap();
        let (target_holder, _keep2) = pipe_above(40).unwrap();
        let target = target_holder.as_raw_fd();
        install_fd(src, target).unwrap();
        assert_eq!(descriptor_flags(target).unwrap(), Some(0));

        // Re-install target onto itself: must remain open and inheritable.
        let owned_target = target_holder;
        set_descriptor_flags(owned_target.as_raw_fd(), libc::FD_CLOEXEC).unwrap();
        install_fd(owned_target, target).unwrap();
        assert_eq!(descriptor_flags(target).unwrap(), Some(0));
        close_fd(target);
    }

    #[test]
    fn kill_helpers_reject_non_positive_pids() {
        for bad in [0, -1, -42] {
            assert_eq!(
                kill_process_group(bad, libc::SIGKILL).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
            assert_eq!(
                kill_process(bad, libc::SIGKILL).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }

    #[test]
    fn process_group_guard_kills_leader_and_grandchild_on_drop_and_disarm_skips_kill() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "/bin/sleep 30 & printf '%s\\n' $!; wait"])
            .process_group(0)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let leader = child.id() as Pid;
        let mut stdout = child.stdout.take().unwrap();
        let mut line = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(&mut stdout), &mut line).unwrap();
        let grandchild: Pid = line.trim().parse().unwrap();

        let guard = ProcessGroupGuard::new(leader);
        drop(guard);
        assert!(reap_nonblocking(leader));
        // Both leader and grandchild must be gone (ESRCH or zombie outside our children).
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while unsafe { libc::kill(grandchild, 0) } == 0 {
            assert!(std::time::Instant::now() < deadline, "grandchild survived");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        // Disarmed guard must not kill a live process when dropped.
        let mut ok_child = Command::new("/bin/true").process_group(0).spawn().unwrap();
        let mut guard = ProcessGroupGuard::new(ok_child.id() as Pid);
        assert!(ok_child.wait().unwrap().success());
        guard.disarm();
        drop(guard);
    }

    #[test]
    fn reap_helpers_treat_echild_as_reaped_without_spinning() {
        let mut child = Command::new("/bin/true").spawn().unwrap();
        let pid = child.id() as Pid;
        assert!(child.wait().unwrap().success());
        assert!(reap_nonblocking(pid));
        reap_blocking(pid);
    }

    #[test]
    fn run_in_child_catches_panic_without_running_parent_drop() {
        if std::env::var_os("RCRS_ISOLATED_UNIX_TEST").is_none() {
            let status = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "unix::tests::run_in_child_catches_panic_without_running_parent_drop",
                    "--test-threads=1",
                    "--nocapture",
                ])
                .env("RCRS_ISOLATED_UNIX_TEST", "1")
                .status()
                .unwrap();
            assert!(status.success(), "{status:?}");
            return;
        }
        let (read, write) = pipe_cloexec().unwrap();
        struct DropMarker(RawFd);
        impl Drop for DropMarker {
            fn drop(&mut self) {
                let _ = unsafe { libc::write(self.0, b"D".as_ptr().cast(), 1) };
            }
        }
        let _marker = DropMarker(write.as_raw_fd());
        // SAFETY: isolated single-threaded test subprocess (--test-threads=1).
        match unsafe { fork_single_threaded() }.unwrap() {
            ForkResult::Child => run_in_child(|| -> i32 { panic!("intentional child panic") }),
            ForkResult::Parent(pid) => {
                drop(_marker);
                drop(write);
                let (_, status) = waitpid_retry(pid, 0).unwrap().unwrap();
                assert!(libc::WIFEXITED(status));
                assert_eq!(libc::WEXITSTATUS(status), 1);
                let mut buf = Vec::new();
                std::io::Read::read_to_end(&mut std::fs::File::from(read), &mut buf).unwrap();
                assert_eq!(buf, b"D"); // Only parent's Drop ran, never child's.
            }
        }
    }
}
```

- [ ] **Step 2: Run unit tests to verify they fail**

Run: `cargo test --locked --lib unix`
Expected: FAIL with `not yet implemented`.

- [ ] **Step 3: Implement `src/unix.rs`**

Implement every signature listed in **Interfaces**:
- `pipe_cloexec`: `#[cfg(target_os = "linux")]` uses `libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC)`; `#[cfg(not(target_os = "linux"))]` uses `libc::pipe` wrapped immediately into `(OwnedFd, OwnedFd)` before `fcntl(F_SETFD, FD_CLOEXEC)`.
- `relocate_above_cloexec`: if `fd.as_raw_fd() < minimum`, uses `F_DUPFD_CLOEXEC` at `minimum` and drops the original; else sets `FD_CLOEXEC` and returns `fd`.
- `install_fd`: if `source.as_raw_fd() == target`, calls `make_inheritable(target)` then `let _ = source.into_raw_fd();`; else calls `replace_fd(source.as_raw_fd(), target)` and drops `source`.
- `set_nonblocking`: reads `F_GETFL`, then writes `F_SETFL` with `flags | O_NONBLOCK`.
- `kill_process_group` / `kill_process`: return `Err(io::Error::new(io::ErrorKind::InvalidInput, ...))` whenever `pgid <= 0` / `pid <= 0`.
- `run_in_child`: calls `std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)).unwrap_or(1)` and passes the code to `child_exit`.
- `reap_nonblocking` / `reap_blocking`: retry `EINTR`; treat `ECHILD` as reaped (`true` / return) so cleanup never spins.
- `ProcessGroupGuard`: holds `pgid: Option<Pid>`, implements `new`, `pid`, `disarm`, `kill_and_reap` (ignores `ESRCH` from `kill_process_group`, then calls `reap_blocking`), and `Drop` calling `kill_and_reap`.

- [ ] **Step 4: Run unit tests to verify they pass**

Run: `cargo test --locked --lib unix`
Expected: PASS (all 8 tests in `unix::tests` pass).

- [ ] **Step 5: Commit**

```bash
git add src/lib.rs src/unix.rs
git commit -m "Add internal unix process and FD primitives module"
```

---

### Task 2: Migrate `src/core/process.rs` and `src/core/eval.rs` onto `crate::unix`

**Files:**
- Modify: `src/core/process.rs`
- Modify: `src/core/eval.rs`
- Test: `tests/core_language.rs`

**Interfaces:**
- Consumes (`crate::unix`): `ForkResult`, `fork_single_threaded`, `run_in_child`, `child_exit`, `pipe_cloexec`, `pipe_above`, `dup_above_cloexec`, `replace_fd`, `install_fd`, `close_fd`, `descriptor_flags`, `set_descriptor_flags`, `make_inheritable`, `kill_process`, `waitpid_retry`, `reap_blocking`
- Produces (`crate::core::process`): `Outcome`, `Children`, `wait(pid: i32, nonblocking: bool) -> io::Result<Option<Outcome>>`, `read_pipeline_input(...)` (removes safe `process::spawn` and duplicate low-level FD wrappers)

- [ ] **Step 1: Write failing regression tests for closed-stdout command & process substitution in `tests/core_language.rs`**

Add `closed_stdout_substitutions_do_not_clobber_pipe_descriptors` in `tests/core_language.rs` launching `CARGO_BIN_EXE_rcrs` with `--dialect=plan9port` and `--dialect=rakitzis`:
- Command substitution with fd 1 closed: `{ x=\`{echo ok}; ~ $x ok } >[1=]` exits 0.
- Process substitution with fd 0 and fd 1 closed: `{ cat <{echo ok} >[1=2] } >[1=] <[0=]` produces `ok\n` on stderr and exits 0.

- [ ] **Step 2: Run the new test to verify baseline behavior**

Run: `cargo test --locked --test core_language closed_stdout_substitutions_do_not_clobber_pipe_descriptors`
Expected: runs cleanly (if it fails today due to fd 0/1 pipe collision, confirms the bug; if it passes, pins the invariant before refactoring `eval.rs`).

- [ ] **Step 3: Refactor `src/core/process.rs` to delegate to `crate::unix`**

Remove duplicate `result`, `spawn`, `channel`, `channel_above`, `replace`, `close_fd`, `make_inheritable`, `descriptor_flags`, `set_descriptor_flags`, `duplicate_above`, and `child_exit` from `src/core/process.rs` (or keep only evaluator-specific `Outcome`, `wait`, `Children`, and `read_pipeline_input`). Implement `process::wait` on top of `unix::waitpid_retry` and `Children::drop` on top of `unix::kill_process` + `unix::reap_blocking`.

- [ ] **Step 4: Migrate `src/core/eval.rs` onto `crate::unix`**

Update `src/core/eval.rs`:
- Replace `process::channel`, `channel_above`, `replace`, `close_fd`, `make_inheritable`, `descriptor_flags`, `set_descriptor_flags`, `duplicate_above` calls with `crate::unix::*`.
- In `run_foreground_callback`: replace manual `libc::fcntl(libc::fileno(temporary), libc::F_DUPFD_CLOEXEC, 3)` with `crate::unix::dup_above_cloexec(unsafe { libc::fileno(temporary) }, 3)`; replace `process::spawn()` + `process::child_exit(...)` with `unsafe { crate::unix::fork_single_threaded() }` (with a `// SAFETY:` block documenting the single-threaded CLI evaluator invariant) and `crate::unix::run_in_child(...)`.
- In `fork_eval_output`: replace `process::spawn()` + `process::child_exit(code)` with `unsafe { crate::unix::fork_single_threaded() }` (with `// SAFETY:` block) and `crate::unix::run_in_child(...)`.
- In `capture` and `WordKind::ProcessSubstitute`: allocate pipes with `crate::unix::pipe_above(3)?`; move the child/parent ends cleanly into child setup (e.g., `let mut parent_end = Some(parent_end); let mut child_end = Some(child_end);` or `install_fd(child_end, target)` + `drop(parent_end)` inside the child closure, dropping `child_end` in the parent) so raw `close_fd` is never called on an `OwnedFd` still held in the parent frame.
- In `pipeline`: keep `pipe_above(minimum)` (all ends `FD_CLOEXEC`) and document on the child pipe-closing loop that `run_in_child` prevents unwinding into the parent's `pipes: Vec<(OwnedFd, OwnedFd)>` before `_exit`.
- In `redirect`: replace the `if file.as_raw_fd() == redirect.fd { make_inheritable(file.into_raw_fd()) } else { replace(...) }` block with `crate::unix::install_fd(file.into(), redirect.fd)?`.

- [ ] **Step 5: Run core language tests and Rakitzis trip suite**

Run:
`cargo test --locked --test core_language -- --test-threads=1 && cargo test --locked --test data_runtime -- --test-threads=1 && cargo test --locked --test structured_cli -- --test-threads=1 && tests/run-rakitzis.sh target/debug/rcrs`
Expected: all tests PASS and `trip complete`.

- [ ] **Step 6: Commit**

```bash
git add src/core/process.rs src/core/eval.rs tests/core_language.rs
git commit -m "Route core evaluator process and FD ops through crate::unix"
```

---

### Task 3: Migrate `src/jobs.rs` and switch `tests/jobs.rs` to `rcrs::jobs`

**Files:**
- Modify: `src/jobs.rs`
- Modify: `tests/jobs.rs`

**Interfaces:**
- Consumes (`crate::unix`): `ForkResult`, `fork_single_threaded`, `run_in_child`, `pipe_cloexec`, `dup_above_cloexec`, `set_nonblocking`, `set_process_group`, `kill_process_group`, `kill_process`, `waitpid_once`, `waitpid_retry`, `reap_blocking`
- Produces: unchanged `rcrs::jobs` public API (`Jobs`, `Launch`, `Started`, `WaitOutcome`, `ForegroundPipeline`, `PipelineInterrupt`, `reserve_interrupt_descriptors`, `reset_pipeline_interrupt_in_child`, `wait_for_pipeline_input`)

- [ ] **Step 1: Switch `tests/jobs.rs` to import `rcrs::jobs` and verify it compiles**

Replace `#[allow(dead_code)] #[path = "../src/jobs.rs"] mod jobs;` with `use rcrs::jobs::{self, Jobs, Started, WaitOutcome};`. Add a concise comment on `fork_child` and `exit_warns_for_a_child_that_stopped_since_last_poll` documenting that those children only run async-signal-safe setup + `_exit`.

Run: `cargo test --locked --test jobs -- --test-threads=1`
Expected: PASS (confirms `tests/jobs.rs` uses only `rcrs::jobs`'s public interface).

- [ ] **Step 2: Migrate `src/jobs.rs` onto `crate::unix`**

In `src/jobs.rs`:
- Delete local `channel()`, `duplicate()`, `wait_once()`, and `wait_event()`; replace all call sites with `crate::unix::pipe_cloexec`, `crate::unix::dup_above_cloexec` (unwrapping `Some` where the FD is known open), `crate::unix::waitpid_once`, and `crate::unix::waitpid_retry`.
- In `PipelineInterrupt::install`: replace `sys(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) })?` with `crate::unix::set_nonblocking(fd.as_raw_fd())?` (fixes flag clobbering).
- In `PipelineRelay::start`: replace `sys(unsafe { libc::fork() })?` with `unsafe { crate::unix::fork_single_threaded() }?` (with `// SAFETY:` block) and `crate::unix::run_in_child(...)`.
- In `Job::signal`, `Launch::drop`, and `PipelineRelay::drop`: replace raw `libc::kill` and blocking wait with `crate::unix::kill_process_group`, `crate::unix::kill_process`, and `crate::unix::reap_blocking`.
- Keep `Terminal`, `Foreground`, `without_sigttou`, `handle_signal`, `PipelineInterrupt`, and `RELAY_PARENT` signal handler intact inside `src/jobs.rs`.

- [ ] **Step 3: Run job control tests**

Run: `cargo test --locked --test jobs -- --test-threads=1`
Expected: PASS.

- [ ] **Step 4: Commit**

```bash
git add src/jobs.rs tests/jobs.rs
git commit -m "Migrate jobs module onto crate::unix and import rcrs::jobs in tests"
```

---

### Task 4: Migrate background helpers (`capture.rs`, `provider.rs`, `tutorial/process.rs`) onto `unix`

**Files:**
- Modify: `src/session/capture.rs`
- Modify: `src/completion/provider.rs`
- Modify: `src/tutorial/process.rs`

**Interfaces:**
- Consumes (`rcrs::unix` / `crate::unix`): `ForkResult`, `fork_single_threaded`, `run_in_child`, `pipe_above`, `relocate_above_cloexec`, `replace_fd`, `close_fd`, `set_nonblocking`, `set_process_group`, `waitpid_once`, `ProcessGroupGuard`
- Produces: unchanged public/module APIs for `session::capture::Capture`, `session::capture::run_foreground`, `completion::provider::exchange`, and `tutorial::process::run_process`

- [ ] **Step 1: Refactor `src/session/capture.rs` onto `rcrs::unix`**

In `src/session/capture.rs`:
- Replace `worker: Option<libc::pid_t>` with `worker: Option<rcrs::unix::ProcessGroupGuard>` (or hold `ProcessGroupGuard` directly and check `worker.pid()`).
- In `Capture::spawn`:
  - Replace manual `libc::pipe` + `private_descriptor` with `rcrs::unix::pipe_above(libc::STDERR_FILENO + 1)?`.
  - Replace `F_SETFL(O_NONBLOCK)` with `rcrs::unix::set_nonblocking(read.as_raw_fd())?` (fixes flag clobbering).
  - Replace `libc::fork()` + `libc::_exit(code)` with `unsafe { rcrs::unix::fork_single_threaded() }?` (with `// SAFETY:` block) and `rcrs::unix::run_in_child(...)`.
  - Use `rcrs::unix::set_process_group(pid, pid)` (ignoring `EACCES`/`ESRCH` race just as before).
- In `Capture::poll`: use `rcrs::unix::waitpid_once(pid, libc::WNOHANG)` and call `worker.disarm()` once reaped.
- In `Capture::cancel` / `Drop`: delegate to `ProcessGroupGuard::kill_and_reap()` (removing the manual `libc::kill(-worker, SIGKILL)` + `waitpid` loop and local `private_descriptor`/`syscall` helpers).
- In `configure_child`: use `rcrs::unix::set_process_group(0, 0)`, `rcrs::unix::relocate_above_cloexec`, `rcrs::unix::replace_fd`, and `rcrs::unix::close_fd`.

- [ ] **Step 2: Refactor `src/completion/provider.rs` onto `crate::unix`**

In `src/completion/provider.rs`:
- Delete local `struct Process` and `fn nonblocking(fd: RawFd)`.
- Keep `.process_group(0)` on `Command`, wrap `child.id() as crate::unix::Pid` in `crate::unix::ProcessGroupGuard::new(...)` alongside `child`, and call `guard.disarm()` immediately after `child.try_wait()` returns `Some(status)`.
- Replace `nonblocking(...)` calls with `crate::unix::set_nonblocking(...)`.
- Add a brief comment explaining why `provider.rs` keeps `.process_group(0)` (so a 125 ms provider timeout kills only the provider without killing an enclosing `CompletionWorker` or shell) and relies on cooperative `check_cancellation()` when running inside `CompletionWorker`.

- [ ] **Step 3: Refactor `src/tutorial/process.rs` onto `rcrs::unix`**

In `src/tutorial/process.rs`:
- Delete local `struct Running` and `fn nonblocking(fd: RawFd)`.
- Wrap `child.id() as rcrs::unix::Pid` in `rcrs::unix::ProcessGroupGuard::new(...)` alongside `child`, calling `guard.disarm()` when `child.try_wait()` returns `Some(status)`.
- Replace `nonblocking(fd)` with `rcrs::unix::set_nonblocking(fd)`.

- [ ] **Step 4: Run editor, completion, prompt, menu, and tutorial integration tests**

Run:
`cargo test --locked --test editor -- --test-threads=1 && cargo test --locked --test completion -- --test-threads=1 && cargo test --locked --test completion_catalog -- --test-threads=1 && cargo test --locked --test prompt_ports -- --test-threads=1 && cargo test --locked --test menu_examples -- --test-threads=1 && cargo test --locked --test tutorial -- --test-threads=1`
Expected: PASS across all six test binaries.

- [ ] **Step 5: Commit**

```bash
git add src/session/capture.rs src/completion/provider.rs src/tutorial/process.rs
git commit -m "Use shared unix guards and FD helpers in capture, provider, and tutorial"
```

---

### Task 5: Migrate `src/session/completion_worker.rs` and fix process-group escalation

**Files:**
- Modify: `src/session/completion_worker.rs`

**Interfaces:**
- Consumes (`rcrs::unix`): `Pid`, `ForkResult`, `fork_single_threaded`, `run_in_child`, `set_process_group`, `kill_process_group`, `reap_nonblocking`, `reap_blocking`
- Produces: unchanged `CompletionWorker` API (`start`, `poll`, `cancel`, `Drop`), now killing `-pid` on forced escalation and isolating its unit tests in single-threaded subprocesses

- [ ] **Step 1: Add failing regression test for same-PGID descendant cleanup on worker escalation, and isolate existing test**

In `src/session/completion_worker.rs` (`mod tests`):
- Add a tiny helper `run_isolated(test_name: &str, body: impl FnOnce())` that re-execs `std::env::current_exe()` with `["--exact", test_name, "--test-threads=1", "--nocapture"]` and `RCRS_ISOLATED_WORKER_TEST=1` when the env var is absent, and executes `body()` when present.
- Wrap `completed_reply_survives_a_late_editor_poll` in `run_isolated(...)`.
- Add `forced_escalation_kills_same_group_descendants` wrapped in `run_isolated(...)`:
  - Inside `worker.start(...)`, spawn a child `/bin/sleep 30` **without** calling `.process_group(0)` (so it stays in the worker's process group, matching an rc subshell/substitution), write the child's PID to a pipe back to the test, then sleep in a loop ignoring cooperative cancellation.
  - Read the grandchild PID, call `worker.cancel()`, fast-forward `worker.retired[0].1` past `Instant::now()`, and call `worker.reap()` (and `drop(worker)`).
  - Assert that within 2 seconds `unsafe { libc::kill(grandchild_pid, 0) } == -1` with `ESRCH` (both worker and same-PGID child are dead and reaped).

- [ ] **Step 2: Run the new test to verify it fails against the current `kill(pid, SIGKILL)`**

Run: `cargo test --locked --bin rcrs forced_escalation_kills_same_group_descendants`
Expected: FAIL — `grandchild_pid` remains alive because `completion_worker.rs` currently calls `libc::kill(pid, libc::SIGKILL)` instead of `-pid`.

- [ ] **Step 3: Migrate `src/session/completion_worker.rs` onto `rcrs::unix` and fix `-pid` escalation**

In `src/session/completion_worker.rs`:
- Route `CompletionWorker::start` through `unsafe { rcrs::unix::fork_single_threaded() }` (with `// SAFETY:` block) and `rcrs::unix::run_in_child(...)`, using `rcrs::unix::set_process_group(0, 0)` in the child and `rcrs::unix::set_process_group(pid, pid)` in the parent.
- In `CompletionWorker::reap` and `Drop`: replace `libc::kill(pid, libc::SIGKILL)` with `let _ = rcrs::unix::kill_process_group(pid, libc::SIGKILL);`, and replace local `fn wait(...)` with `rcrs::unix::reap_nonblocking(pid)` and `rcrs::unix::reap_blocking(pid)`.
- Document clearly in a comment next to `kill_process_group` that forced escalation terminates the worker and all same-PGID descendants (such as rc subshells/substitutions), while external helpers spawned by `completion/provider.rs` use separate process groups and rely on cooperative `Shutdown::Both` + `ProcessGroupGuard::drop()`.

- [ ] **Step 4: Run `completion_worker` tests (both serial and default parallel)**

Run: `cargo test --locked --bin rcrs completion_worker`
Expected: PASS (both `completed_reply_survives_a_late_editor_poll` and `forced_escalation_kills_same_group_descendants` pass).

- [ ] **Step 5: Commit**

```bash
git add src/session/completion_worker.rs
git commit -m "Route completion_worker through unix and kill worker process group on escalation"
```

---

### Task 6: Suite-wide single-threaded fork test isolation and end-to-end verification

**Files:**
- Modify: `tests/jobs.rs`
- Modify: `tests/core_language.rs`
- Modify: `tests/native_namespaces.rs`

**Interfaces:**
- Consumes: `std::env::current_exe`, `CARGO_BIN_EXE_rcrs`, and all refactored modules from Tasks 1–5
- Produces: zero tests executing non-async-signal-safe Rust code post-fork inside a multithreaded `libtest` binary

- [ ] **Step 1: Isolate `pty_transfers_a_pipeline_and_restores_modes_across_stop_and_resume` in `tests/jobs.rs`**

At the top of `pty_transfers_a_pipeline_and_restores_modes_across_stop_and_resume`, if `RCRS_ISOLATED_JOBS_PTY` is unset, re-exec `std::env::current_exe()` with `["--exact", "pty_transfers_a_pipeline_and_restores_modes_across_stop_and_resume", "--test-threads=1", "--nocapture"]` and `RCRS_ISOLATED_JOBS_PTY=1`, asserting `status.success()`, and return. This guarantees `libc::forkpty()` + Rust `pty_session()` runs in a clean single-threaded process even under bare `cargo test`.

- [ ] **Step 2: Isolate in-process forking tests in `tests/core_language.rs` and `tests/native_namespaces.rs`**

Apply the same single-threaded subprocess guard (re-execing `current_exe()` with `--exact <test_name> --test-threads=1 --nocapture` and a dedicated env sentinel when unset, or invoking `CARGO_BIN_EXE_rcrs` where no in-process `OwnedFd`/`Value` inspection is required) to:
- `tests/core_language.rs`:
  - `status_preserves_dialect_pipeline_and_signal_encodings`
  - `local_pipeline_restores_closed_destinations_and_reaps_short_producers`
- `tests/native_namespaces.rs`:
  - `namespace_object_is_live_and_local`
  - `shell_control_bindings_survive_namespace_scope`

Audit all remaining `tests/*.rs` files for any other in-process `Shell::new` test executing pipes, subshells, command/process substitutions, or background jobs; isolate any found.

- [ ] **Step 3: Verify no raw `libc::fork` or duplicate `pipe`/`O_NONBLOCK` plumbing remains outside `src/unix.rs` and async-signal-safe tests**

Run: `grep -rn "libc::fork\|libc::pipe\|O_NONBLOCK" src/ tests/`
Expected:
- In `src/`: `libc::fork`, `libc::pipe`/`libc::pipe2`, and `O_NONBLOCK` appear **only** inside `src/unix.rs` (excluding `src/editor/input.rs` or non-process files like `src/config.rs`/`src/history.rs`/`src/lsp/workspace.rs` which use `O_NONBLOCK` on `open()`).
- In `tests/`: `libc::fork` appears only in async-signal-safe `tests/jobs.rs` helpers (and `forkpty` inside the isolated `pty_transfers_a_pipeline_and_restores_modes_across_stop_and_resume` test).

- [ ] **Step 4: Run full test suites (multithreaded and serial), Rakitzis trip suite, and archive smoke test**

Run:
1. `cargo test --locked` (default parallel `libtest` — proves suite-wide fork safety without `--test-threads=1`)
2. `cargo test --locked -- --test-threads=1` (matches CI serial lane)
3. `tests/run-rakitzis.sh target/debug/rcrs`
4. `cargo build --locked --release && scripts/release/package.sh target/release/rcrs <host-target> /tmp/rcrs-unix-boundary-pkg && python3 scripts/release/smoke.py /tmp/rcrs-unix-boundary-pkg/*.tar.gz` (using the native host target, e.g., `aarch64-apple-darwin` on Apple Silicon or `x86_64-unknown-linux-gnu` on x86_64 Linux, and cleaning up `/tmp/rcrs-unix-boundary-pkg` afterward)

Expected: every check exits 0 with zero failures.

- [ ] **Step 5: Commit**

```bash
git add tests/jobs.rs tests/core_language.rs tests/native_namespaces.rs
git commit -m "Isolate remaining fork-and-eval tests in single-threaded subprocesses"
```
