//! Internal Unix process, file-descriptor, and single-threaded fork primitives.
//!
//! Callers outside this module only write `unsafe` when invoking
//! [`fork_single_threaded`]; every other syscall wrapper preserves ownership or
//! validates its inputs here.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd, RawFd};
use std::panic;

pub type Pid = libc::pid_t;

pub enum ForkResult {
    Parent(Pid),
    Child,
}

fn syscall(value: i32) -> io::Result<i32> {
    if value < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(value)
    }
}

/// Fork the current process, assuming the entire OS process is single-threaded.
///
/// # Safety
/// The caller must guarantee that no other OS threads exist in the current
/// process (including threads started by dependencies or test harnesses) if the
/// child will execute non-async-signal-safe code such as Rust evaluation,
/// allocation, or I/O. The child must terminate via [`child_exit`] (normally
/// through [`run_in_child`]) without unwinding into parent stack frames.
pub unsafe fn fork_single_threaded() -> io::Result<ForkResult> {
    // SAFETY: caller upholds the single-threaded process contract documented above.
    let pid = syscall(unsafe { libc::fork() })?;
    if pid == 0 {
        Ok(ForkResult::Child)
    } else {
        Ok(ForkResult::Parent(pid))
    }
}

/// Execute `body` in a freshly forked child process, catching any panic so
/// Rust unwinding can never run parent destructors (such as `OwnedFd` drops),
/// and terminate immediately via `_exit`.
pub fn run_in_child(body: impl FnOnce() -> i32) -> ! {
    let code = panic::catch_unwind(panic::AssertUnwindSafe(body)).unwrap_or(1);
    child_exit(code)
}

pub fn child_exit(code: i32) -> ! {
    // SAFETY: `_exit` terminates the current process immediately without
    // unwinding into parent stack frames or flushing inherited stdio buffers.
    unsafe { libc::_exit(code) }
}

pub fn pipe_cloexec() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    #[cfg(target_os = "linux")]
    {
        // SAFETY: `fds` points to a valid two-element buffer for `pipe2`.
        syscall(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) })?;
        // SAFETY: `pipe2` returned two fresh, uniquely owned descriptors.
        Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
    }
    #[cfg(not(target_os = "linux"))]
    {
        // SAFETY: `fds` points to a valid two-element buffer for `pipe`.
        syscall(unsafe { libc::pipe(fds.as_mut_ptr()) })?;
        // SAFETY: `pipe` returned two fresh, uniquely owned descriptors; wrap
        // them immediately so error paths below cannot leak either end.
        let pair = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        set_descriptor_flags(pair.0.as_raw_fd(), libc::FD_CLOEXEC)?;
        set_descriptor_flags(pair.1.as_raw_fd(), libc::FD_CLOEXEC)?;
        Ok(pair)
    }
}

pub fn relocate_above_cloexec(fd: OwnedFd, minimum: RawFd) -> io::Result<OwnedFd> {
    if fd.as_raw_fd() < minimum {
        dup_above_cloexec(fd.as_raw_fd(), minimum)?
            .ok_or_else(|| io::Error::other("descriptor became invalid"))
    } else {
        set_descriptor_flags(fd.as_raw_fd(), libc::FD_CLOEXEC)?;
        Ok(fd)
    }
}

pub fn pipe_above(minimum: RawFd) -> io::Result<(OwnedFd, OwnedFd)> {
    let (read, write) = pipe_cloexec()?;
    Ok((
        relocate_above_cloexec(read, minimum)?,
        relocate_above_cloexec(write, minimum)?,
    ))
}

pub fn dup_above_cloexec(fd: RawFd, minimum: RawFd) -> io::Result<Option<OwnedFd>> {
    // SAFETY: `F_DUPFD_CLOEXEC` only inspects `fd` and returns either a fresh
    // descriptor or `-1` (such as `EBADF` when `fd` is closed).
    match syscall(unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, minimum) }) {
        // SAFETY: `F_DUPFD_CLOEXEC` returned a new, uniquely owned descriptor.
        Ok(dup) => Ok(Some(unsafe { OwnedFd::from_raw_fd(dup) })),
        Err(err) if err.raw_os_error() == Some(libc::EBADF) => Ok(None),
        Err(err) => Err(err),
    }
}

pub fn replace_fd(old: RawFd, new: RawFd) -> io::Result<()> {
    if old == new {
        return make_inheritable(new);
    }
    loop {
        // SAFETY: `dup2` operates solely on kernel descriptor table entries,
        // and retrying it on `EINTR` is safe and idempotent per POSIX.1-2008.
        match syscall(unsafe { libc::dup2(old, new) }) {
            Ok(_) => return Ok(()),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}

pub fn install_fd(source: OwnedFd, target: RawFd) -> io::Result<()> {
    if source.as_raw_fd() == target {
        make_inheritable(target)?;
        // Transfer ownership of `target` out of `OwnedFd` so dropping does not close it.
        let _ = source.into_raw_fd();
        Ok(())
    } else {
        replace_fd(source.as_raw_fd(), target)
    }
}

pub fn close_fd(fd: RawFd) {
    // SAFETY: callers pass a descriptor they are intentionally closing; errors
    // (such as `EBADF` on an already-closed stream) are ignored during teardown.
    unsafe { libc::close(fd) };
}

pub fn descriptor_flags(fd: RawFd) -> io::Result<Option<i32>> {
    // SAFETY: `F_GETFD` reads descriptor flags without mutating Rust memory.
    match syscall(unsafe { libc::fcntl(fd, libc::F_GETFD) }) {
        Ok(flags) => Ok(Some(flags)),
        Err(err) if err.raw_os_error() == Some(libc::EBADF) => Ok(None),
        Err(err) => Err(err),
    }
}

pub fn set_descriptor_flags(fd: RawFd, flags: i32) -> io::Result<()> {
    // SAFETY: `F_SETFD` updates descriptor flags without mutating Rust memory.
    syscall(unsafe { libc::fcntl(fd, libc::F_SETFD, flags) }).map(|_| ())
}

pub fn make_inheritable(fd: RawFd) -> io::Result<()> {
    set_descriptor_flags(fd, 0)
}

pub fn set_nonblocking(fd: RawFd) -> io::Result<()> {
    // SAFETY: `F_GETFL` and `F_SETFL` operate on kernel file status flags;
    // existing flags are preserved by OR-ing `O_NONBLOCK` onto the fetched value.
    let flags = syscall(unsafe { libc::fcntl(fd, libc::F_GETFL) })?;
    syscall(unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) }).map(|_| ())
}

/// Moves `pid` (or the calling process when `pid == 0`) into process group
/// `pgid` (or its own PID when `pgid == 0`).
///
/// Treats `EPERM`/`EACCES` as success when `getpgid(pid)` confirms the target
/// is already in the requested process group, handling the standard
/// parent/child `setpgid` race on macOS and Linux while still propagating
/// genuine failures. Uses only POSIX async-signal-safe syscalls.
pub fn set_process_group(pid: Pid, pgid: Pid) -> io::Result<()> {
    // SAFETY: `setpgid` only updates process-group metadata in the kernel.
    match syscall(unsafe { libc::setpgid(pid, pgid) }) {
        Ok(_) => Ok(()),
        Err(error) if matches!(error.raw_os_error(), Some(libc::EPERM | libc::EACCES)) => {
            let expected = if pgid == 0 {
                if pid == 0 {
                    // SAFETY: `getpid` is always safe and async-signal-safe.
                    unsafe { libc::getpid() }
                } else {
                    pid
                }
            } else {
                pgid
            };
            // SAFETY: `getpgid` is async-signal-safe and only queries kernel metadata.
            let current = unsafe { libc::getpgid(pid) };
            if current > 0 && current == expected {
                Ok(())
            } else {
                Err(error)
            }
        }
        Err(error) => Err(error),
    }
}

pub fn kill_process_group(pgid: Pid, signal: i32) -> io::Result<()> {
    if pgid <= 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "process group id must be positive",
        ));
    }
    // SAFETY: `pgid` is checked positive, so `-pgid` cannot overflow or target
    // the caller's process group or all processes.
    syscall(unsafe { libc::kill(-pgid, signal) }).map(|_| ())
}

pub fn kill_process(pid: Pid, signal: i32) -> io::Result<()> {
    if pid <= 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "process id must be positive",
        ));
    }
    // SAFETY: `pid` is checked positive, so `kill` targets only that process.
    syscall(unsafe { libc::kill(pid, signal) }).map(|_| ())
}

/// Calls `waitpid` once for any valid POSIX `target` (positive PID, `-pgid`,
/// `-1`, or `0`).
pub fn waitpid_once(target: Pid, flags: i32) -> io::Result<Option<(Pid, i32)>> {
    let mut status = 0;
    // SAFETY: `status` is a valid writable `c_int` for `waitpid`.
    let pid = syscall(unsafe { libc::waitpid(target, &mut status, flags) })?;
    Ok((pid > 0).then_some((pid, status)))
}

/// Calls `waitpid` for any valid POSIX `target`, retrying on `EINTR`.
pub fn waitpid_retry(target: Pid, flags: i32) -> io::Result<Option<(Pid, i32)>> {
    loop {
        match waitpid_once(target, flags) {
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
}

pub fn reap_nonblocking(pid: Pid) -> bool {
    // Treat ECHILD (and any unrecoverable waitpid error) as finished so cleanup cannot spin.
    matches!(waitpid_retry(pid, libc::WNOHANG), Ok(Some(_)) | Err(_))
}

pub fn reap_blocking(pid: Pid) {
    loop {
        match waitpid_retry(pid, 0) {
            Ok(None) => continue,
            // Treat ECHILD (and any unrecoverable waitpid error) as finished so cleanup cannot spin.
            Ok(Some(_)) | Err(_) => return,
        }
    }
}

/// Owns an unreaped process group leader (whose PID equals its PGID) and kills
/// the entire process group before reaping it on drop.
pub struct ProcessGroupGuard {
    pgid: Option<Pid>,
}

impl ProcessGroupGuard {
    pub fn new(pgid: Pid) -> Self {
        Self { pgid: Some(pgid) }
    }

    pub fn pid(&self) -> Option<Pid> {
        self.pgid
    }

    pub fn disarm(&mut self) {
        self.pgid = None;
    }

    pub fn kill_and_reap(&mut self) {
        if let Some(pgid) = self.pgid.take() {
            match kill_process_group(pgid, libc::SIGKILL) {
                Ok(()) => {}
                Err(err) if err.raw_os_error() == Some(libc::ESRCH) => {}
                Err(_) if pgid <= 0 => return,
                Err(_) => {}
            }
            // The unreaped leader keeps its PID reserved until reaped here,
            // avoiding PID-reuse races when signaling `-pgid` above.
            reap_blocking(pgid);
        }
    }
}

impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        self.kill_and_reap();
    }
}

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
        assert_eq!(guard.pid(), Some(leader));
        drop(guard);
        assert!(reap_nonblocking(leader));
        // Both leader and grandchild must be gone (ESRCH or zombie outside our children).
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while unsafe { libc::kill(grandchild, 0) } == 0 {
            assert!(std::time::Instant::now() < deadline, "grandchild survived");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        // Disarmed guard must not kill a live process when dropped.
        let mut live_child = Command::new("/bin/sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        let mut guard = ProcessGroupGuard::new(live_child.id() as Pid);
        guard.disarm();
        assert_eq!(guard.pid(), None);
        drop(guard);
        assert!(live_child.try_wait().unwrap().is_none());
        live_child.kill().unwrap();
        live_child.wait().unwrap();
    }

    #[test]
    fn reap_helpers_treat_echild_as_reaped_without_spinning() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .spawn()
            .unwrap();
        let pid = child.id() as Pid;
        assert!(child.wait().unwrap().success());
        assert!(reap_nonblocking(pid));
        reap_blocking(pid);
    }

    #[test]
    fn run_in_child_catches_panic_without_running_parent_drop() {
        if std::env::var_os("RCRS_ISOLATED_UNIX_TEST").is_none() {
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "unix::tests::run_in_child_catches_panic_without_running_parent_drop",
                    "--test-threads=1",
                    "--nocapture",
                ])
                .env("RCRS_ISOLATED_UNIX_TEST", "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                output.status.success() && stdout.contains("test result: ok. 1 passed;"),
                "isolated test failed: status={:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
                output.status
            );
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
            ForkResult::Child => run_in_child(|| -> i32 {
                std::panic::set_hook(Box::new(|_| {}));
                panic!("intentional child panic")
            }),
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

    #[test]
    fn set_process_group_succeeds_when_child_already_joined_group() {
        if std::env::var_os("RCRS_ISOLATED_SETPGID_TEST").is_none() {
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "unix::tests::set_process_group_succeeds_when_child_already_joined_group",
                    "--test-threads=1",
                    "--nocapture",
                ])
                .env("RCRS_ISOLATED_SETPGID_TEST", "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                output.status.success() && stdout.contains("test result: ok. 1 passed;"),
                "isolated test failed: status={:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
                output.status
            );
            return;
        }

        // Case 1: child already called setpgid(0, 0) and exec'd (EACCES/EPERM race).
        let child = Command::new("/bin/sh")
            .args(["-c", "exec sleep 30"])
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let execd_pid = child.id() as Pid;
        let _guard = ProcessGroupGuard::new(execd_pid);
        assert!(
            set_process_group(execd_pid, execd_pid).is_ok(),
            "set_process_group should succeed when child is already in target group"
        );
        assert!(
            set_process_group(execd_pid, 1).is_err(),
            "set_process_group must still fail when child is not in target group"
        );
        drop(_guard);

        // Case 2: child won setpgid(0, 0) before exec while blocked on a gate pipe.
        let (ready_r, ready_w) = pipe_cloexec().unwrap();
        let (gate_r, gate_w) = pipe_cloexec().unwrap();
        // SAFETY: isolated single-threaded test subprocess (--test-threads=1).
        match unsafe { fork_single_threaded() }.unwrap() {
            ForkResult::Child => run_in_child(|| {
                drop(ready_r);
                drop(gate_w);
                if set_process_group(0, 0).is_err() {
                    return 1;
                }
                let _ = unsafe { libc::write(ready_w.as_raw_fd(), b"1".as_ptr().cast(), 1) };
                let mut byte = 0u8;
                let _ = unsafe { libc::read(gate_r.as_raw_fd(), (&mut byte as *mut u8).cast(), 1) };
                0
            }),
            ForkResult::Parent(pid) => {
                drop(ready_w);
                drop(gate_r);
                let mut guard = ProcessGroupGuard::new(pid);
                let mut ready = [0u8; 1];
                std::io::Read::read_exact(&mut std::fs::File::from(ready_r), &mut ready).unwrap();
                set_process_group(pid, pid).unwrap();
                drop(gate_w);
                let (_, status) = waitpid_retry(pid, 0).unwrap().unwrap();
                guard.disarm();
                assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0);
            }
        }
    }
}
