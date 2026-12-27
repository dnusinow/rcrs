use rcrs::core::{Dialect, Shell};
use std::ffi::OsString;
use std::io;
use std::process::{Command, Stdio};

fn run_isolated_test(name: &str, env_var: &str) -> bool {
    if std::env::var_os(env_var).is_some() {
        return true;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--test-threads=1", "--nocapture"])
        .env(env_var, "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && stdout.contains("test result: ok. 1 passed;"),
        "isolated test {name} failed: status={:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        output.status
    );
    false
}

fn new_interactive_shell() -> Shell {
    let mut shell = Shell::from_environment(
        Dialect::Plan9Port,
        OsString::from("rcrs"),
        Vec::new(),
        true,
        false,
    )
    .unwrap();
    shell.set_interactive(true).unwrap();
    shell
}

#[test]
fn trap_preserves_status_in_conditional_and_returns_locally() {
    if !run_isolated_test(
        "trap_preserves_status_in_conditional_and_returns_locally",
        "RCRS_ISOLATED_INT_TRAP_STATUS",
    ) {
        return;
    }

    let mut shell = new_interactive_shell();
    shell
        .run(
            br#"
            hits=()
            wrong=()
            after_fn=()
            fn sigint {
                hits=($hits hit)
                return
                hits=($hits unreachable)
            }
            fn outer {
                if ({ /bin/sh -c 'kill -INT $$' }) wrong=yes
                after_fn=yes
            }
            outer
            "#,
        )
        .unwrap();
    assert_eq!(shell.variable(b"hits").unwrap(), vec!["hit"]);
    assert!(
        shell.variable(b"wrong").unwrap_or_default().is_empty(),
        "if condition must stay false when sigint trap runs"
    );
    assert_eq!(shell.variable(b"after_fn").unwrap(), vec!["yes"]);
}

#[test]
fn consecutive_interrupts_restore_temporary_assignments_and_flow() {
    if !run_isolated_test(
        "consecutive_interrupts_restore_temporary_assignments_and_flow",
        "RCRS_ISOLATED_INT_CONSECUTIVE",
    ) {
        return;
    }

    let mut shell = new_interactive_shell();
    shell.run(b"x=orig").unwrap();
    let fd_directory = if cfg!(target_os = "linux") {
        "/proc/self/fd"
    } else {
        "/dev/fd"
    };
    let open_fds = || {
        std::fs::read_dir(fd_directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<std::collections::BTreeSet<_>>()
    };
    let before = open_fds();

    // First interrupt during a temporary assignment wrapping a blocking wait/command.
    let parent = unsafe { libc::getpid() };
    let poker = unsafe { libc::fork() };
    assert!(poker >= 0);
    if poker == 0 {
        unsafe {
            libc::usleep(60_000);
            libc::kill(parent, libc::SIGINT);
            libc::_exit(0);
        }
    }
    shell.run(b"x=temp /bin/sleep 10; after1=yes").unwrap();
    let mut st = 0;
    unsafe { libc::waitpid(poker, &mut st, 0) };
    assert_eq!(shell.variable(b"x").unwrap(), vec!["orig"]);
    assert!(shell.variable(b"after1").unwrap_or_default().is_empty());
    assert_eq!(
        shell.variable(b"status").unwrap(),
        vec!["signal: interrupt"]
    );

    // Second consecutive interrupt inside a tight shell loop.
    let poker2 = unsafe { libc::fork() };
    assert!(poker2 >= 0);
    if poker2 == 0 {
        unsafe {
            libc::usleep(60_000);
            libc::kill(parent, libc::SIGINT);
            libc::_exit(0);
        }
    }
    shell.run(b"while (true) true; after2=yes").unwrap();
    unsafe { libc::waitpid(poker2, &mut st, 0) };
    assert!(shell.variable(b"after2").unwrap_or_default().is_empty());
    assert_eq!(
        shell.variable(b"status").unwrap(),
        vec!["signal: interrupt"]
    );

    // Third command runs cleanly with Normal flow (and `true` resets $status to 0).
    assert_eq!(shell.run(b"after3=ok; true").unwrap(), 0);
    assert_eq!(shell.variable(b"after3").unwrap(), vec!["ok"]);
    assert_eq!(
        open_fds(),
        before,
        "interrupts must restore open descriptors"
    );
    assert_eq!(unsafe { libc::waitpid(-1, &mut st, libc::WNOHANG) }, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD),
        "interrupts must leave no live or unreaped children"
    );
}

#[test]
fn non_job_control_background_command_ignores_sigint_and_sigquit() {
    let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args([
            "-c",
            "/bin/sh -c 'kill -INT $$; kill -QUIT $$; echo survived' & wait",
        ])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "status={:?}, stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "survived\n");
}

#[test]
fn fn_sigint_empty_ignores_in_child_and_transitions_cleanly() {
    if !run_isolated_test(
        "fn_sigint_empty_ignores_in_child_and_transitions_cleanly",
        "RCRS_ISOLATED_INT_EMPTY_IGNORE",
    ) {
        return;
    }

    let mut shell = new_interactive_shell();
    // Empty fn sigint {} installs SIG_IGN and children inherit SIG_IGN.
    shell
        .run(b"fn sigint {}; x=`{/bin/sh -c 'kill -INT $$; echo child_ok'}")
        .unwrap();
    assert_eq!(shell.variable(b"x").unwrap(), vec!["child_ok"]);

    // Redefining directly to non-empty trap catches SIGINT without deleting first.
    shell
        .run(b"caught=(); fn sigint { caught=yes }; /bin/kill -INT $pid")
        .unwrap();
    assert_eq!(shell.variable(b"caught").unwrap(), vec!["yes"]);

    // Deleting fn sigint restores default interactive unwind (never kills shell).
    let parent = unsafe { libc::getpid() };
    let poker = unsafe { libc::fork() };
    assert!(poker >= 0);
    if poker == 0 {
        unsafe {
            libc::usleep(60_000);
            libc::kill(parent, libc::SIGINT);
            libc::_exit(0);
        }
    }
    shell
        .run(b"fn sigint; while (true) true; after=yes")
        .unwrap();
    let mut st = 0;
    unsafe { libc::waitpid(poker, &mut st, 0) };
    assert!(shell.variable(b"after").unwrap_or_default().is_empty());
    assert_eq!(
        shell.variable(b"status").unwrap(),
        vec!["signal: interrupt"]
    );
}

fn wait_for_pid_gone(pid: libc::pid_t, timeout_secs: u64) {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    loop {
        if unsafe { libc::kill(pid, 0) } != 0
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "child PID {pid} did not terminate within {timeout_secs}s"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn read_pid_file(path: &std::path::Path, timeout_secs: u64) -> libc::pid_t {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    loop {
        if let Ok(content) = std::fs::read_to_string(path)
            && let Ok(pid) = content.trim().parse::<libc::pid_t>()
            && pid > 0
        {
            return pid;
        }
        assert!(
            Instant::now() < deadline,
            "PID file {} never populated",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(15));
    }
}

#[test]
fn structured_callback_unwinds_cleanly_on_interrupt_without_missing_result_error() {
    if !run_isolated_test(
        "structured_callback_unwinds_cleanly_on_interrupt_without_missing_result_error",
        "RCRS_ISOLATED_INT_CALLBACK",
    ) {
        return;
    }

    // Redirect stderr to a pipe so we can verify no spurious diagnostic is printed.
    let (err_r, err_w) = rcrs::unix::pipe_cloexec().unwrap();
    let saved_stderr = rcrs::unix::dup_above_cloexec(libc::STDERR_FILENO, 10)
        .unwrap()
        .unwrap();
    rcrs::unix::replace_fd(std::os::fd::AsRawFd::as_raw_fd(&err_w), libc::STDERR_FILENO).unwrap();
    drop(err_w);

    let mut shell = new_interactive_shell();
    let parent = unsafe { libc::getpid() };
    let poker = unsafe { libc::fork() };
    assert!(poker >= 0);
    if poker == 0 {
        unsafe {
            libc::usleep(60_000);
            libc::kill(parent, libc::SIGINT);
            libc::_exit(0);
        }
    }

    let result = shell.run(b":map lam{ /bin/sleep 10; yield $1 } {{1, 2, 3}}; after=yes");
    let mut st = 0;
    unsafe { libc::waitpid(poker, &mut st, 0) };

    rcrs::unix::replace_fd(
        std::os::fd::AsRawFd::as_raw_fd(&saved_stderr),
        libc::STDERR_FILENO,
    )
    .unwrap();
    drop(saved_stderr);
    let mut stderr = String::new();
    std::io::Read::read_to_string(&mut std::fs::File::from(err_r), &mut stderr).unwrap();

    result.unwrap();
    assert!(
        !stderr.contains("command produced no structured result"),
        "unexpected stderr diagnostic on interrupted callback: {stderr:?}"
    );
    assert!(stderr.is_empty(), "expected empty stderr, got: {stderr:?}");
    assert!(shell.variable(b"after").unwrap_or_default().is_empty());
    assert_eq!(
        shell.variable(b"status").unwrap(),
        vec!["signal: interrupt"]
    );

    // Also verify a trap calling `exit 7` inside `:map` unwinds cleanly with
    // status 7 and without printing `command produced no structured result`.
    let (err_r2, err_w2) = rcrs::unix::pipe_cloexec().unwrap();
    let saved_stderr2 = rcrs::unix::dup_above_cloexec(libc::STDERR_FILENO, 10)
        .unwrap()
        .unwrap();
    rcrs::unix::replace_fd(
        std::os::fd::AsRawFd::as_raw_fd(&err_w2),
        libc::STDERR_FILENO,
    )
    .unwrap();
    drop(err_w2);

    let poker2 = unsafe { libc::fork() };
    assert!(poker2 >= 0);
    if poker2 == 0 {
        unsafe {
            libc::usleep(60_000);
            libc::kill(parent, libc::SIGINT);
            libc::_exit(0);
        }
    }
    let exit_code = shell
        .run(b"fn sigint { exit 0 }; :map lam{ /bin/sleep 10; yield $1 } {{1, 2, 3}}; after2=yes")
        .unwrap();
    unsafe { libc::waitpid(poker2, &mut st, 0) };

    rcrs::unix::replace_fd(
        std::os::fd::AsRawFd::as_raw_fd(&saved_stderr2),
        libc::STDERR_FILENO,
    )
    .unwrap();
    drop(saved_stderr2);
    let mut stderr2 = String::new();
    std::io::Read::read_to_string(&mut std::fs::File::from(err_r2), &mut stderr2).unwrap();

    assert!(
        stderr2.is_empty(),
        "expected empty stderr on trap exit inside :map, got: {stderr2:?}"
    );
    assert!(shell.exited());
    assert_eq!(exit_code, 0);
    assert!(shell.variable(b"after2").unwrap_or_default().is_empty());
}

#[test]
fn read_builtin_unwinds_on_sigint_and_aborts_cleanly_on_user_trap() {
    if !run_isolated_test(
        "read_builtin_unwinds_on_sigint_and_aborts_cleanly_on_user_trap",
        "RCRS_ISOLATED_INT_READ",
    ) {
        return;
    }

    use std::os::fd::AsRawFd;

    let (in_r, _in_w) = rcrs::unix::pipe_cloexec().unwrap();
    let (err_r, err_w) = rcrs::unix::pipe_cloexec().unwrap();
    let saved_stdin = rcrs::unix::dup_above_cloexec(libc::STDIN_FILENO, 10)
        .unwrap()
        .unwrap();
    let saved_stderr = rcrs::unix::dup_above_cloexec(libc::STDERR_FILENO, 11)
        .unwrap()
        .unwrap();
    rcrs::unix::replace_fd(in_r.as_raw_fd(), libc::STDIN_FILENO).unwrap();
    rcrs::unix::replace_fd(err_w.as_raw_fd(), libc::STDERR_FILENO).unwrap();
    drop(in_r);
    drop(err_w);

    let mut shell = new_interactive_shell();
    let parent = unsafe { libc::getpid() };

    // Subcase A: untrapped interactive SIGINT unwinds :read silently.
    let poker1 = unsafe { libc::fork() };
    assert!(poker1 >= 0);
    if poker1 == 0 {
        unsafe {
            libc::usleep(60_000);
            libc::kill(parent, libc::SIGINT);
            libc::_exit(0);
        }
    }
    shell.run(b":read json -; after_a=yes").unwrap();
    let mut st = 0;
    unsafe { libc::waitpid(poker1, &mut st, 0) };
    assert!(shell.variable(b"after_a").unwrap_or_default().is_empty());
    assert_eq!(
        shell.variable(b"status").unwrap(),
        vec!["signal: interrupt"]
    );

    // Subcase B: user fn sigint wakes :read, runs trap, preserves SIGINT status,
    // aborts :read cleanly without diagnostic, and continues to after_b.
    let poker2 = unsafe { libc::fork() };
    assert!(poker2 >= 0);
    if poker2 == 0 {
        unsafe {
            libc::usleep(60_000);
            libc::kill(parent, libc::SIGINT);
            libc::_exit(0);
        }
    }
    shell
        .run(b"caught=(); read_st=(); fn sigint { caught=yes }; :read json -; read_st=$status; after_b=yes")
        .unwrap();
    unsafe { libc::waitpid(poker2, &mut st, 0) };

    rcrs::unix::replace_fd(saved_stdin.as_raw_fd(), libc::STDIN_FILENO).unwrap();
    rcrs::unix::replace_fd(saved_stderr.as_raw_fd(), libc::STDERR_FILENO).unwrap();
    drop(saved_stdin);
    drop(saved_stderr);
    let mut stderr = String::new();
    std::io::Read::read_to_string(&mut std::fs::File::from(err_r), &mut stderr).unwrap();

    assert!(
        stderr.is_empty(),
        "expected no error diagnostic from interrupted :read, got: {stderr:?}"
    );
    assert_eq!(shell.variable(b"caught").unwrap(), vec!["yes"]);
    assert_eq!(
        shell.variable(b"read_st").unwrap(),
        vec!["signal: interrupt"]
    );
    assert_eq!(shell.variable(b"after_b").unwrap(), vec!["yes"]);
}

#[test]
fn name_callable_distinguishes_empty_lambda_from_builtin_ref() {
    if !run_isolated_test(
        "name_callable_distinguishes_empty_lambda_from_builtin_ref",
        "RCRS_ISOLATED_INT_NAME_CALLABLE",
    ) {
        return;
    }

    let mut shell = new_interactive_shell();
    shell.run(b"fn sigint=lam{}").unwrap();
    assert!(
        rcrs::jobs::is_user_ignored(libc::SIGINT),
        "empty lambda assigned to sigint must install SIG_IGN"
    );
    assert!(!rcrs::jobs::is_sigint_trapped());

    shell.run(b"fn sigint={:ref :keys}").unwrap();
    assert!(
        !rcrs::jobs::is_user_ignored(libc::SIGINT),
        "builtin ref assigned to sigint must not be misclassified as empty SIG_IGN"
    );
    assert!(rcrs::jobs::is_sigint_trapped());
}

struct ScratchDir(std::path::PathBuf);

impl ScratchDir {
    fn new(label: &str) -> Self {
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rcrs-int-{label}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct PtyShell {
    child: std::process::Child,
    master: std::fs::File,
    transcript: Vec<u8>,
    _scratch: ScratchDir,
}

impl PtyShell {
    fn spawn(
        label: &str,
        args: &[&str],
        extra_env: &[(&str, &str)],
        cwd: Option<&std::path::Path>,
    ) -> Self {
        use std::os::fd::FromRawFd;
        use std::os::unix::process::CommandExt;

        let scratch = ScratchDir::new(label);
        let home = scratch.path().join("home");
        let cfg = scratch.path().join("config");
        let state = scratch.path().join("state");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::create_dir_all(&state).unwrap();

        let mut master = -1;
        let mut slave = -1;
        let mut size = libc::winsize {
            ws_row: 24,
            ws_col: 100,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        assert_eq!(
            unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::addr_of_mut!(size),
                )
            },
            0
        );
        let master = unsafe { std::fs::File::from_raw_fd(master) };
        let slave = unsafe { std::fs::File::from_raw_fd(slave) };

        let mut cmd = Command::new(env!("CARGO_BIN_EXE_rcrs"));
        cmd.args(args)
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", &cfg)
            .env("XDG_STATE_HOME", &state)
            .env("TERM", "xterm")
            .env("NO_COLOR", "1")
            .env("RCRS_TERMINAL_INTEGRATION", "0")
            .env("RCRS_HISTORY_PERSIST", "0")
            .current_dir(cwd.unwrap_or(scratch.path()))
            .stdin(slave.try_clone().unwrap())
            .stdout(slave.try_clone().unwrap())
            .stderr(slave);
        for &(k, v) in extra_env {
            cmd.env(k, v);
        }
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1
                    || libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY as _, 0) == -1
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = cmd.spawn().unwrap();
        Self {
            child,
            master,
            transcript: Vec::new(),
            _scratch: scratch,
        }
    }

    fn pid(&self) -> libc::pid_t {
        self.child.id() as libc::pid_t
    }

    fn dir(&self) -> &std::path::Path {
        self._scratch.path()
    }

    fn send(&mut self, bytes: &[u8]) {
        use std::io::Write;
        self.master.write_all(bytes).unwrap();
        self.master.flush().unwrap();
    }

    fn clear(&mut self) {
        self.transcript.clear();
    }

    fn expect(&mut self, needle: &str, timeout_secs: u64) -> String {
        use std::io::Read;
        use std::os::fd::AsRawFd;
        use std::time::{Duration, Instant};

        let deadline = Instant::now() + Duration::from_secs(timeout_secs);
        let needle_bytes = needle.as_bytes();
        loop {
            if let Some(pos) = self
                .transcript
                .windows(needle_bytes.len())
                .position(|w| w == needle_bytes)
            {
                let end = pos + needle_bytes.len();
                let matched = String::from_utf8_lossy(&self.transcript[..end]).into_owned();
                self.transcript.drain(..end);
                return matched;
            }
            let now = Instant::now();
            assert!(
                now < deadline,
                "PTY timed out waiting for {needle:?}; transcript so far:\n{}",
                String::from_utf8_lossy(&self.transcript)
            );
            let remaining_ms = (deadline - now).as_millis().min(100) as i32;
            let mut pfd = libc::pollfd {
                fd: self.master.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut pfd, 1, remaining_ms) };
            if ready > 0 && (pfd.revents & (libc::POLLIN | libc::POLLHUP)) != 0 {
                let mut chunk = [0u8; 4096];
                match self.master.read(&mut chunk) {
                    Ok(0) => {
                        panic!(
                            "PTY closed while waiting for {needle:?}; transcript:\n{}",
                            String::from_utf8_lossy(&self.transcript)
                        );
                    }
                    Ok(n) => self.transcript.extend_from_slice(&chunk[..n]),
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        panic!(
                            "PTY read error ({e}) while waiting for {needle:?}; transcript:\n{}",
                            String::from_utf8_lossy(&self.transcript)
                        );
                    }
                }
            }
        }
    }

    fn wait_for_foreground_change(&self, timeout_secs: u64) -> libc::pid_t {
        use std::os::fd::AsRawFd;
        use std::time::{Duration, Instant};
        let shell_pid = self.pid();
        let deadline = Instant::now() + Duration::from_secs(timeout_secs);
        loop {
            let fg = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
            if fg > 0 && fg != shell_pid {
                return fg;
            }
            assert!(
                Instant::now() < deadline,
                "foreground pgrp never moved away from shell {shell_pid}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn setup_prompt(&mut self, prompt: &str) {
        self.expect("\x1b[?2004h", 10);
        self.clear();
        let cmd = format!("theme use rc; prompt=('{prompt}' '')\r");
        self.send(cmd.as_bytes());
        self.expect(&format!("\x1b[?2004h{prompt}"), 10);
        self.clear();
    }

    fn exit_cleanly(mut self) -> std::process::ExitStatus {
        use std::io::Read;
        use std::os::fd::AsRawFd;
        use std::time::{Duration, Instant};

        self.send(b"exit 0\r");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "shell did not exit; transcript:\n{}",
                String::from_utf8_lossy(&self.transcript)
            );
            let mut pfd = libc::pollfd {
                fd: self.master.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            if unsafe { libc::poll(&mut pfd, 1, 50) } > 0 {
                let mut buf = [0u8; 1024];
                let _ = self.master.read(&mut buf);
            }
        }
    }
}

impl Drop for PtyShell {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[test]
fn idle_external_sigint_at_prompt_does_not_abort_next_command() {
    let mut pty = PtyShell::spawn("idle-sigint", &["-p", "-i"], &[], None);
    pty.setup_prompt("IDLE> ");

    // Send an external SIGINT directly to the interactive shell while idle at the prompt.
    assert_eq!(unsafe { libc::kill(pty.pid(), libc::SIGINT) }, 0);
    std::thread::sleep(std::time::Duration::from_millis(100));

    pty.send(b"echo NEXT_OK\r");
    pty.expect("NEXT_OK", 5);
    pty.expect("\x1b[?2004hIDLE> ", 5);
    assert!(pty.exit_cleanly().success());
}

#[test]
fn non_editing_interactive_session_survives_sigint_and_discards_incomplete_multiline() {
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::time::{Duration, Instant};

    let scratch = ScratchDir::new("session-read");
    let mut child = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["-p", "-i"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("HOME", scratch.path())
        .env("XDG_CONFIG_HOME", scratch.path())
        .env("XDG_STATE_HOME", scratch.path())
        .env("NO_COLOR", "1")
        .env("RCRS_HISTORY_PERSIST", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let mut err_buf = Vec::new();

    let read_err_until =
        |stderr: &mut std::process::ChildStderr, buf: &mut Vec<u8>, needle: &[u8]| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !buf.windows(needle.len()).any(|w| w == needle) {
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for {:?} on stderr; got: {:?}",
                    String::from_utf8_lossy(needle),
                    String::from_utf8_lossy(buf)
                );
                let mut pfd = libc::pollfd {
                    fd: stderr.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                if unsafe { libc::poll(&mut pfd, 1, 50) } > 0 {
                    let mut chunk = [0u8; 256];
                    let n = stderr.read(&mut chunk).unwrap();
                    assert!(n > 0, "stderr EOF while waiting for {needle:?}");
                    buf.extend_from_slice(&chunk[..n]);
                }
            }
        };

    // Wait for initial prompt `% `, set distinctive primary/continuation prompts.
    read_err_until(&mut stderr, &mut err_buf, b"% ");
    err_buf.clear();
    stdin.write_all(b"prompt=('P1> ' 'P2> ')\n").unwrap();
    stdin.flush().unwrap();
    read_err_until(&mut stderr, &mut err_buf, b"P1> ");
    err_buf.clear();

    // Enter incomplete multiline command, wait for continuation prompt, then SIGINT.
    stdin.write_all(b"if (true) {\n").unwrap();
    stdin.flush().unwrap();
    read_err_until(&mut stderr, &mut err_buf, b"P2> ");
    err_buf.clear();

    assert_eq!(
        unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) },
        0
    );
    read_err_until(&mut stderr, &mut err_buf, b"P1> ");

    // Next simple command must execute cleanly (the discarded `if (true) {` must not linger).
    stdin.write_all(b"echo AFTER_ML\nexit 0\n").unwrap();
    stdin.flush().unwrap();
    drop(stdin);

    let status = child.wait().unwrap();
    let mut out = String::new();
    stdout.read_to_string(&mut out).unwrap();
    assert!(
        status.success(),
        "non-editing interactive shell failed: {status:?}, stderr={:?}",
        String::from_utf8_lossy(&err_buf)
    );
    assert_eq!(out, "AFTER_ML\n");
}

#[test]
fn startup_profile_command_is_interruptible_without_killing_shell() {
    let scratch = ScratchDir::new("startup-profile");
    let cfg_dir = scratch.path().join("config/rcrs");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    let after = scratch.path().join("profile-after");
    let profile = format!(
        "/bin/sh -c 'echo PROFILE_START; exec /bin/sleep 10'\necho ran > '{}'\n",
        after.display()
    );
    std::fs::write(cfg_dir.join("rc"), profile).unwrap();

    let cfg_str = scratch.path().join("config").to_string_lossy().into_owned();
    let mut pty = PtyShell::spawn(
        "startup-pty",
        &["-i"],
        &[("XDG_CONFIG_HOME", &cfg_str)],
        Some(scratch.path()),
    );
    pty.expect("PROFILE_START", 10);
    pty.wait_for_foreground_change(5);
    pty.send(b"\x03");
    // Shell must survive startup interrupt and enter the editor prompt.
    pty.expect("\x1b[?2004h", 10);
    pty.clear();
    pty.send(b"echo ALIVE_AFTER_PROFILE\r");
    pty.expect("ALIVE_AFTER_PROFILE", 5);
    assert!(!after.exists(), "startup profile continued after Ctrl-C");
    assert!(pty.exit_cleanly().success());
}

#[test]
fn pty_ctrl_c_tight_while_loop() {
    let mut pty = PtyShell::spawn("while-loop", &["-p", "-i"], &[], None);
    pty.setup_prompt("LOOP> ");
    let after = pty.dir().join("after");

    let cmd = format!(
        "echo LOOP_READY; while (true) true; echo ran > '{}'\r",
        after.display()
    );
    pty.send(cmd.as_bytes());
    pty.expect("\x1b[?2004lLOOP_READY", 5);
    std::thread::sleep(std::time::Duration::from_millis(60));
    pty.send(b"\x03");
    pty.expect("\x1b[?2004hLOOP> ", 5);
    pty.clear();

    assert!(!after.exists(), "command after while loop ran after Ctrl-C");
    pty.send(b"echo 'ST='^$status; echo SURVIVED\r");
    pty.expect("ST=signal: interrupt", 5);
    pty.expect("SURVIVED", 5);
    assert!(pty.exit_cleanly().success());
}

#[test]
fn pty_ctrl_c_command_substitution() {
    let mut pty = PtyShell::spawn("cmd-sub", &["-p", "-i"], &[], None);
    pty.setup_prompt("SUB> ");
    let after = pty.dir().join("after");
    let pid_file = pty.dir().join("cap.pid");

    let cmd = format!(
        "x=`{{/bin/sh -c 'echo $$ > \"{}\"; echo CAP_READY >&2; exec /bin/sleep 10'}}; echo ran > '{}'\r",
        pid_file.display(),
        after.display()
    );
    pty.send(cmd.as_bytes());
    pty.expect("\x1b[?2004lCAP_READY", 5);
    let cap_pid = read_pid_file(&pid_file, 5);
    pty.send(b"\x03");
    pty.expect("\x1b[?2004hSUB> ", 5);
    pty.clear();

    assert!(!after.exists(), "command after capture ran after Ctrl-C");
    wait_for_pid_gone(cap_pid, 5);
    pty.send(b"echo 'ST='^$status; echo SUB_SURVIVED\r");
    pty.expect("ST=signal: interrupt", 5);
    pty.expect("SUB_SURVIVED", 5);
    assert!(pty.exit_cleanly().success());
}

#[test]
fn pty_ctrl_c_function_wrapping_foreground_external() {
    let mut pty = PtyShell::spawn("fn-wrap", &["-p", "-i"], &[], None);
    pty.setup_prompt("FN> ");
    let after = pty.dir().join("after");

    let cmd = format!(
        "fn testfn {{ /bin/sh -c 'echo FN_READY; exec /bin/sleep 10'; echo ran > '{}' }}; testfn\r",
        after.display()
    );
    pty.send(cmd.as_bytes());
    pty.expect("\x1b[?2004lFN_READY", 5);
    pty.wait_for_foreground_change(5);
    pty.send(b"\x03");
    pty.expect("\x1b[?2004hFN> ", 5);
    pty.clear();

    assert!(!after.exists(), "subsequent statement inside function ran");
    pty.send(b"echo FN_SURVIVED\r");
    pty.expect("FN_SURVIVED", 5);
    assert!(pty.exit_cleanly().success());
}

#[test]
fn pty_ctrl_c_simple_foreground_external_and_rakitzis_status() {
    // Plan9Port dialect
    let mut pty = PtyShell::spawn("fg-p9", &["-p", "-i"], &[], None);
    pty.setup_prompt("FG> ");
    pty.send(b"/bin/sh -c 'echo FG_READY; exec /bin/sleep 10'\r");
    pty.expect("\x1b[?2004lFG_READY", 5);
    pty.wait_for_foreground_change(5);
    pty.send(b"\x03");
    pty.expect("\x1b[?2004hFG> ", 5);
    pty.clear();
    pty.send(b"echo 'ST='^$status; echo FG_OK\r");
    pty.expect("ST=signal: interrupt", 5);
    pty.expect("FG_OK", 5);
    assert!(pty.exit_cleanly().success());

    // Rakitzis dialect
    let mut rak = PtyShell::spawn("fg-rak", &["--dialect=rakitzis", "-p", "-i"], &[], None);
    rak.setup_prompt("RAK> ");
    rak.send(b"while (true) true\r");
    std::thread::sleep(std::time::Duration::from_millis(120));
    rak.send(b"\x03");
    rak.expect("\x1b[?2004hRAK> ", 5);
    rak.clear();
    rak.send(b"echo 'ST='^$status; echo RAK_OK\r");
    rak.expect("ST=sigint", 5);
    rak.expect("RAK_OK", 5);
    assert!(rak.exit_cleanly().success());
}

#[test]
fn pty_ctrl_c_byte_pipelines_and_post_pipeline_loop() {
    let mut pty = PtyShell::spawn("pipelines", &["-p", "-i"], &[], None);
    pty.setup_prompt("PIPE> ");
    let after1 = pty.dir().join("after1");
    let after2 = pty.dir().join("after2");
    let after3 = pty.dir().join("after3");
    let prod_pid_file = pty.dir().join("prod.pid");

    // Local tail foreground stage: `true | /bin/sleep 10`
    let cmd1 = format!(
        "true | /bin/sh -c 'echo P1_READY; exec /bin/sleep 10'; echo ran > '{}'\r",
        after1.display()
    );
    pty.send(cmd1.as_bytes());
    pty.expect("\x1b[?2004lP1_READY", 5);
    pty.wait_for_foreground_change(5);
    pty.send(b"\x03");
    pty.expect("\x1b[?2004hPIPE> ", 5);
    pty.clear();
    assert!(!after1.exists());

    // Upstream sleeper feeding cat: `/bin/sleep 10 | cat`
    let cmd2 = format!(
        "/bin/sh -c 'echo $$ > \"{}\"; echo P2_READY; exec /bin/sleep 10' | cat; echo ran > '{}'\r",
        prod_pid_file.display(),
        after2.display()
    );
    pty.send(cmd2.as_bytes());
    pty.expect("\x1b[?2004lP2_READY", 5);
    let prod_pid = read_pid_file(&prod_pid_file, 5);
    pty.wait_for_foreground_change(5);
    pty.send(b"\x03");
    pty.expect("\x1b[?2004hPIPE> ", 5);
    pty.clear();
    assert!(!after2.exists());
    wait_for_pid_gone(prod_pid, 5);

    // Post-pipeline shell loop: PipelineScope teardown must leave outer interactive SIGINT intact.
    let cmd3 = format!(
        "echo P3_READY; while (true) true; echo ran > '{}'\r",
        after3.display()
    );
    pty.send(cmd3.as_bytes());
    pty.expect("\x1b[?2004lP3_READY", 5);
    std::thread::sleep(std::time::Duration::from_millis(60));
    pty.send(b"\x03");
    pty.expect("\x1b[?2004hPIPE> ", 5);
    pty.clear();
    assert!(!after3.exists());

    pty.send(b"echo PIPE_ALL_OK\r");
    pty.expect("PIPE_ALL_OK", 5);
    assert!(pty.exit_cleanly().success());
}

#[test]
fn pty_ctrl_c_nested_interactive_shell() {
    let mut pty = PtyShell::spawn("nested", &["-p", "-i"], &[], None);
    pty.setup_prompt("OUTER> ");

    pty.send(b"$0 -p -i\r");
    pty.wait_for_foreground_change(5);
    pty.expect("\x1b[?2004h", 10);
    pty.clear();
    pty.send(b"theme use rc; prompt=('INNER> ' '')\r");
    pty.expect("\x1b[?2004hINNER> ", 10);
    pty.clear();

    // Ctrl-C inside inner shell must return to INNER> without killing outer shell.
    pty.send(b"echo IN_LOOP; while (true) true\r");
    pty.expect("\x1b[?2004lIN_LOOP", 5);
    std::thread::sleep(std::time::Duration::from_millis(60));
    pty.send(b"\x03");
    pty.expect("\x1b[?2004hINNER> ", 5);
    pty.clear();

    pty.send(b"echo INNER_OK\r");
    pty.expect("INNER_OK", 5);
    pty.expect("\x1b[?2004hINNER> ", 5);
    pty.clear();

    // Exit inner shell and confirm outer shell reclaims terminal and continues.
    pty.send(b"exit 0\r");
    pty.expect("\x1b[?2004hOUTER> ", 10);
    pty.clear();
    pty.send(b"echo OUTER_OK\r");
    pty.expect("OUTER_OK", 5);
    assert!(pty.exit_cleanly().success());
}

#[test]
fn pty_ctrl_c_structured_callback_loop() {
    let mut pty = PtyShell::spawn("callback-pty", &["-p", "-i"], &[], None);
    pty.setup_prompt("CB> ");
    let after = pty.dir().join("after");

    let cmd = format!(
        ":map lam{{ /bin/sh -c 'echo CB_READY; exec /bin/sleep 10'; yield $1 }} {{{{1, 2, 3}}}}; echo ran > '{}'\r",
        after.display()
    );
    pty.send(cmd.as_bytes());
    pty.expect("\x1b[?2004lCB_READY", 5);
    pty.wait_for_foreground_change(5);
    pty.send(b"\x03");
    let out = pty.expect("\x1b[?2004hCB> ", 5);
    pty.clear();

    assert!(
        !out.contains("no structured value"),
        "unexpected diagnostic in PTY transcript: {out:?}"
    );
    assert!(!after.exists(), "command after :map ran after Ctrl-C");
    pty.send(b"echo CB_OK\r");
    pty.expect("CB_OK", 5);
    assert!(pty.exit_cleanly().success());
}

#[test]
fn pty_ctrl_c_while_waiting_leaves_background_job_alive() {
    let mut pty = PtyShell::spawn("wait-pty", &["-p", "-i"], &[], None);
    pty.setup_prompt("WAIT> ");
    let after = pty.dir().join("after");

    let cmd = format!(
        "/bin/sleep 30 & bgpid=$apid; echo WAITING; wait; echo ran > '{}'\r",
        after.display()
    );
    pty.send(cmd.as_bytes());
    pty.expect("\x1b[?2004lWAITING", 5);
    std::thread::sleep(std::time::Duration::from_millis(80));
    pty.send(b"\x03");
    pty.expect("\x1b[?2004hWAIT> ", 5);
    pty.clear();

    assert!(!after.exists(), "command after interrupted wait ran");
    pty.send(b"jobs\r");
    pty.expect("Running", 5);
    pty.expect("\x1b[?2004hWAIT> ", 5);
    pty.clear();

    // Clean up background job before exiting.
    pty.send(b"/bin/kill -9 $bgpid; wait $bgpid; echo WAIT_CLEAN\r");
    pty.expect("WAIT_CLEAN", 5);
    assert!(pty.exit_cleanly().success());
}

#[test]
fn pty_ctrl_c_multiple_commands_on_one_line() {
    let mut pty = PtyShell::spawn("multi-cmd", &["-p", "-i"], &[], None);
    pty.setup_prompt("LINE> ");
    let after = pty.dir().join("after");

    let cmd = format!(
        "/bin/sh -c 'echo L1_READY; exec /bin/sleep 10'; echo ran > '{}'\r",
        after.display()
    );
    pty.send(cmd.as_bytes());
    pty.expect("\x1b[?2004lL1_READY", 5);
    pty.wait_for_foreground_change(5);
    pty.send(b"\x03");
    pty.expect("\x1b[?2004hLINE> ", 5);
    pty.clear();

    assert!(!after.exists(), "second command on line ran after Ctrl-C");
    pty.send(b"echo LINE_OK\r");
    pty.expect("LINE_OK", 5);
    assert!(pty.exit_cleanly().success());
}

#[test]
fn pty_ctrl_c_temp_redirection_and_process_substitution_cleanup() {
    let mut pty = PtyShell::spawn("redir-psub", &["-p", "-i"], &[], None);
    pty.setup_prompt("RP> ");
    let redirected = pty.dir().join("redirected");
    let psub_pid_file = pty.dir().join("psub.pid");
    let after = pty.dir().join("after");

    // Temporary redirection restored on Ctrl-C.
    let cmd1 = format!(
        "{{ /bin/sh -c 'echo REDIR_READY >&2; exec /bin/sleep 10' }} > '{}'\r",
        redirected.display()
    );
    pty.send(cmd1.as_bytes());
    pty.expect("\x1b[?2004lREDIR_READY", 5);
    pty.wait_for_foreground_change(5);
    pty.send(b"\x03");
    pty.expect("\x1b[?2004hRP> ", 5);
    pty.clear();

    pty.send(b"echo STDOUT_RESTORED\r");
    pty.expect("STDOUT_RESTORED", 5);
    pty.expect("\x1b[?2004hRP> ", 5);
    pty.clear();
    let redir_contents = std::fs::read_to_string(&redirected).unwrap_or_default();
    assert!(
        !redir_contents.contains("STDOUT_RESTORED"),
        "stdout remained redirected after Ctrl-C"
    );

    // Process substitution sleeper terminated and reaped on Ctrl-C.
    let cmd2 = format!(
        "cat <{{/bin/sh -c 'echo $$ > \"{}\"; echo PSUB_READY >&2; exec /bin/sleep 10'}}; echo ran > '{}'\r",
        psub_pid_file.display(),
        after.display()
    );
    pty.send(cmd2.as_bytes());
    pty.expect("\x1b[?2004lPSUB_READY", 5);
    let psub_pid = read_pid_file(&psub_pid_file, 5);
    pty.wait_for_foreground_change(5);
    pty.send(b"\x03");
    pty.expect("\x1b[?2004hRP> ", 5);
    pty.clear();

    assert!(!after.exists(), "command after process substitution ran");
    wait_for_pid_gone(psub_pid, 5);
    assert!(pty.exit_cleanly().success());
}

#[test]
fn pty_explicit_fn_sigint_option_2_and_empty_ignore_transitions() {
    let mut pty = PtyShell::spawn("sigint-trap", &["-p", "-i"], &[], None);
    pty.setup_prompt("TRAP> ");
    let after = pty.dir().join("after");

    // 1. Trap in tight loop: prints CAUGHT_LOOP, breaks, runs AFTER_LOOP.
    pty.send(
        b"fn sigint { echo CAUGHT_LOOP; break }; echo L_GO; while (true) true; echo AFTER_LOOP\r",
    );
    pty.expect("\x1b[?2004lL_GO", 5);
    std::thread::sleep(std::time::Duration::from_millis(60));
    pty.send(b"\x03");
    let out1 = pty.expect("\x1b[?2004hTRAP> ", 5);
    pty.clear();
    assert!(out1.contains("CAUGHT_LOOP"), "out1={out1:?}");
    assert!(out1.contains("AFTER_LOOP"), "out1={out1:?}");

    // 2. Trap with foreground external child (Option 2): runs ONCE and continues,
    //    preserving failure status in `if`.
    pty.send(
        b"fn sigint { echo CAUGHT_FG }; fn f { if ({ /bin/sh -c 'echo FG_GO; exec /bin/sleep 10' }) echo WRONG_IF; echo AFTER_FG }; f\r",
    );
    pty.expect("\x1b[?2004lFG_GO", 5);
    pty.wait_for_foreground_change(5);
    pty.send(b"\x03");
    let out2 = pty.expect("\x1b[?2004hTRAP> ", 5);
    pty.clear();
    assert_eq!(
        out2.matches("CAUGHT_FG").count(),
        1,
        "fn sigint should fire exactly once: {out2:?}"
    );
    assert!(
        !out2.contains("WRONG_IF"),
        "trap flipped if status: {out2:?}"
    );
    assert!(out2.contains("AFTER_FG"), "out2={out2:?}");

    // 3. Trap with byte pipeline (PipelineRelay + WCE deduplication): fires ONCE.
    pty.send(
        b"fn sigint { echo CAUGHT_PIPE }; true | /bin/sh -c 'echo PIPE_GO; exec /bin/sleep 10'; echo AFTER_PIPE\r",
    );
    pty.expect("\x1b[?2004lPIPE_GO", 5);
    pty.wait_for_foreground_change(5);
    pty.send(b"\x03");
    let out3 = pty.expect("\x1b[?2004hTRAP> ", 5);
    pty.clear();
    assert_eq!(
        out3.matches("CAUGHT_PIPE").count(),
        1,
        "fn sigint in pipeline should fire exactly once: {out3:?}"
    );
    assert!(out3.contains("AFTER_PIPE"), "out3={out3:?}");

    // 4. Trap interrupting `wait`: prints CAUGHT_WAIT, continues, background job alive.
    pty.send(b"fn sigint { echo CAUGHT_WAIT }; /bin/sleep 30 & wpid=$apid; echo W_GO; wait; echo AFTER_WAIT\r");
    pty.expect("\x1b[?2004lW_GO", 5);
    std::thread::sleep(std::time::Duration::from_millis(80));
    pty.send(b"\x03");
    let out4 = pty.expect("\x1b[?2004hTRAP> ", 5);
    pty.clear();
    assert!(out4.contains("CAUGHT_WAIT"), "out4={out4:?}");
    assert!(out4.contains("AFTER_WAIT"), "out4={out4:?}");
    pty.send(b"/bin/kill -9 $wpid; wait $wpid\r");
    pty.expect("\x1b[?2004hTRAP> ", 5);
    pty.clear();

    // 5. Empty fn sigint {} installs SIG_IGN inherited by foreground child;
    //    then deleting fn sigint restores default interactive unwind.
    pty.send(b"fn sigint {}; /bin/sh -c 'echo IGN_GO; /bin/sleep 0.3; echo IGN_SURVIVED'\r");
    pty.expect("\x1b[?2004lIGN_GO", 5);
    pty.wait_for_foreground_change(5);
    pty.send(b"\x03");
    let out5 = pty.expect("\x1b[?2004hTRAP> ", 5);
    pty.clear();
    assert!(
        out5.contains("IGN_SURVIVED"),
        "foreground child must inherit SIG_IGN from empty fn sigint {{}}: {out5:?}"
    );

    let cmd6 = format!(
        "fn sigint; echo DEL_GO; while (true) true; echo ran > '{}'\r",
        after.display()
    );
    pty.send(cmd6.as_bytes());
    pty.expect("\x1b[?2004lDEL_GO", 5);
    std::thread::sleep(std::time::Duration::from_millis(60));
    pty.send(b"\x03");
    pty.expect("\x1b[?2004hTRAP> ", 5);
    pty.clear();
    assert!(!after.exists(), "deleting fn sigint must restore unwind");
    assert!(pty.exit_cleanly().success());
}

#[test]
fn pty_posix_sigquit_and_sigterm_interactive_defaults() {
    let mut pty = PtyShell::spawn("posix-ign", &["-p", "-i"], &[], None);
    pty.setup_prompt("POS> ");

    // 1. Ctrl-\ (SIGQUIT) during shell loop does NOT kill interactive shell; Ctrl-C still unwinds.
    pty.send(b"echo Q_LOOP; while (true) true\r");
    pty.expect("\x1b[?2004lQ_LOOP", 5);
    std::thread::sleep(std::time::Duration::from_millis(60));
    pty.send(b"\x1c");
    std::thread::sleep(std::time::Duration::from_millis(80));
    pty.send(b"\x03");
    pty.expect("\x1b[?2004hPOS> ", 5);
    pty.clear();

    // 2. Ctrl-\ (SIGQUIT) during foreground external child terminates child (SIG_DFL restored).
    pty.send(b"/bin/sh -c 'echo Q_CHILD; exec /bin/sleep 10'\r");
    pty.expect("\x1b[?2004lQ_CHILD", 5);
    pty.wait_for_foreground_change(5);
    pty.send(b"\x1c");
    pty.expect("\x1b[?2004hPOS> ", 5);
    pty.clear();

    // 3. SIGTERM to interactive shell is ignored by default, overridden by fn sigterm,
    //    while foreground child still gets SIG_DFL for SIGTERM.
    assert_eq!(unsafe { libc::kill(pty.pid(), libc::SIGTERM) }, 0);
    std::thread::sleep(std::time::Duration::from_millis(80));
    pty.send(b"echo TERM_IGNORED_OK\r");
    pty.expect("TERM_IGNORED_OK", 5);
    pty.expect("\x1b[?2004hPOS> ", 5);
    pty.clear();

    pty.send(b"fn sigterm { echo TERM_CAUGHT }; /bin/kill -TERM $pid\r");
    pty.expect("TERM_CAUGHT", 5);
    pty.expect("\x1b[?2004hPOS> ", 5);
    pty.clear();

    pty.send(b"fn sigterm; /bin/sh -c 'echo TERM_CHILD; exec /bin/sleep 10'\r");
    pty.expect("\x1b[?2004lTERM_CHILD", 5);
    let child_pgid = pty.wait_for_foreground_change(5);
    assert_eq!(unsafe { libc::kill(-child_pgid, libc::SIGTERM) }, 0);
    pty.expect("\x1b[?2004hPOS> ", 5);
    pty.clear();

    pty.send(b"echo POSIX_ALL_OK\r");
    pty.expect("POSIX_ALL_OK", 5);
    assert!(pty.exit_cleanly().success());
}

#[test]
fn pty_non_interactive_script_still_dies_on_sigint() {
    use std::io::Read;
    use std::os::unix::process::ExitStatusExt;

    let mut child = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["-c", "echo NI_READY; while (true) true"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut buf = [0u8; 9];
    stdout.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"NI_READY\n");

    assert_eq!(
        unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) },
        0
    );
    let status = child.wait().unwrap();
    assert_eq!(
        status.signal(),
        Some(libc::SIGINT),
        "non-interactive script must still terminate from SIGINT: {status:?}"
    );
}

#[test]
fn pty_terminal_modes_and_pgrp_reclaimed_after_interrupt() {
    use std::os::fd::AsRawFd;

    let mut pty = PtyShell::spawn("tty-modes", &["-p", "-i"], &[], None);
    pty.setup_prompt("TTY> ");
    let shell_pid = pty.pid();

    pty.send(b"/bin/sh -c 'stty -echo -icanon; echo RAW_CHILD; exec /bin/sleep 10'\r");
    pty.expect("\x1b[?2004lRAW_CHILD", 5);
    pty.wait_for_foreground_change(5);
    pty.send(b"\x03");
    pty.expect("\x1b[?2004hTTY> ", 5);
    pty.clear();

    let fg = unsafe { libc::tcgetpgrp(pty.master.as_raw_fd()) };
    assert_eq!(fg, shell_pid, "foreground pgrp was not reclaimed by shell");

    // Verify cooked modes (icanon & echo) are restored for the next command.
    pty.send(
        b"/bin/sh -c 'stty -a | grep -Eq \"(^|[[:space:]])icanon([[:space:];]|$)\" && stty -a | grep -Eq \"(^|[[:space:]])echo([[:space:];]|$)\" && echo MODES_OK'\r",
    );
    pty.expect("MODES_OK", 5);
    assert!(pty.exit_cleanly().success());
}

#[test]
fn interrupted_command_substitution_does_not_overwrite_var_truncate_redirect_or_reset_status() {
    if !run_isolated_test(
        "interrupted_command_substitution_does_not_overwrite_var_truncate_redirect_or_reset_status",
        "RCRS_ISOLATED_INT_SUB_SIDE_EFFECTS",
    ) {
        return;
    }

    let scratch = ScratchDir::new("sub-side-effects");
    let redir_file = scratch.path().join("must-not-exist");
    let mut shell = new_interactive_shell();
    let parent = unsafe { libc::getpid() };

    let poke_after_60ms = || {
        let poker = unsafe { libc::fork() };
        assert!(poker >= 0);
        if poker == 0 {
            unsafe {
                libc::usleep(60_000);
                libc::kill(parent, libc::SIGINT);
                libc::_exit(0);
            }
        }
        poker
    };

    // 1. Variable assignment must not overwrite `x=keep` with empty list.
    shell.run(b"x=keep").unwrap();
    let p1 = poke_after_60ms();
    shell.run(b"x=`{/bin/sleep 3}").unwrap();
    let mut st = 0;
    unsafe { libc::waitpid(p1, &mut st, 0) };
    assert_eq!(
        shell.variable(b"x").unwrap(),
        vec!["keep"],
        "interrupted substitution must not wipe x"
    );
    assert_eq!(
        shell.variable(b"status").unwrap(),
        vec!["signal: interrupt"]
    );

    // 2. Simple command with redirection must not open/truncate redirect target or reset $status.
    let p2 = poke_after_60ms();
    let cmd = format!("echo `{{/bin/sleep 3}} > '{}'", redir_file.display());
    shell.run(cmd.as_bytes()).unwrap();
    unsafe { libc::waitpid(p2, &mut st, 0) };
    assert!(
        !redir_file.exists(),
        "interrupted substitution must not create/truncate redirection target"
    );
    assert_eq!(
        shell.variable(b"status").unwrap(),
        vec!["signal: interrupt"]
    );

    // 3. Pattern match must not match empty list against `*` and overwrite $status to 0.
    let p3 = poke_after_60ms();
    shell.run(b"~ `{/bin/sleep 3} '*'").unwrap();
    unsafe { libc::waitpid(p3, &mut st, 0) };
    assert_eq!(
        shell.variable(b"status").unwrap(),
        vec!["signal: interrupt"]
    );
}

#[test]
fn pending_trap_during_pipeline_does_not_busy_spin() {
    if !run_isolated_test(
        "pending_trap_during_pipeline_does_not_busy_spin",
        "RCRS_ISOLATED_INT_PIPE_SPIN",
    ) {
        return;
    }

    fn cpu_time_ms() -> u64 {
        let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
        assert_eq!(
            unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) },
            0
        );
        let usage = unsafe { usage.assume_init() };
        let user_ms =
            (usage.ru_utime.tv_sec as u64) * 1000 + (usage.ru_utime.tv_usec as u64) / 1000;
        let sys_ms = (usage.ru_stime.tv_sec as u64) * 1000 + (usage.ru_stime.tv_usec as u64) / 1000;
        user_ms + sys_ms
    }

    let mut shell = new_interactive_shell();
    // Run with Jobs active (even without controlling terminal, wait_pipeline_member is used).
    shell.set_terminal(None).unwrap();
    let parent = unsafe { libc::getpid() };
    let poker = unsafe { libc::fork() };
    assert!(poker >= 0);
    if poker == 0 {
        unsafe {
            libc::usleep(50_000);
            libc::kill(parent, libc::SIGUSR1);
            libc::_exit(0);
        }
    }

    let before_cpu = cpu_time_ms();
    shell
        .run(b"caught=(); fn sigusr1 { caught=yes }; true | /bin/sleep 0.35")
        .unwrap();
    let delta_cpu = cpu_time_ms().saturating_sub(before_cpu);
    let mut st = 0;
    unsafe { libc::waitpid(poker, &mut st, 0) };

    assert_eq!(shell.variable(b"caught").unwrap(), vec!["yes"]);
    assert!(
        delta_cpu < 100,
        "pipeline wait busy-spun while SIGUSR1 trap was pending: used {delta_cpu}ms CPU during 350ms sleep"
    );
}

#[test]
fn non_job_control_pipeline_unwinds_immediately_on_interactive_sigint() {
    if !run_isolated_test(
        "non_job_control_pipeline_unwinds_immediately_on_interactive_sigint",
        "RCRS_ISOLATED_INT_NON_JC_PIPE",
    ) {
        return;
    }

    let mut shell = new_interactive_shell(); // self.jobs is None
    let parent = unsafe { libc::getpid() };
    let poker = unsafe { libc::fork() };
    assert!(poker >= 0);
    if poker == 0 {
        unsafe {
            libc::usleep(60_000);
            libc::kill(parent, libc::SIGINT);
            libc::_exit(0);
        }
    }

    let start = std::time::Instant::now();
    shell.run(b"/bin/sleep 3 | /bin/cat; after=yes").unwrap();
    let elapsed = start.elapsed();
    let mut st = 0;
    unsafe { libc::waitpid(poker, &mut st, 0) };

    assert!(
        elapsed < std::time::Duration::from_millis(1500),
        "non-job-control interactive pipeline blocked instead of unwinding: {elapsed:?}"
    );
    assert!(shell.variable(b"after").unwrap_or_default().is_empty());
    assert_eq!(
        shell.variable(b"status").unwrap(),
        vec!["signal: interrupt"]
    );
}

#[test]
fn idle_external_sigint_does_not_abort_prompt_hook_after_editor_interrupt() {
    let mut pty = PtyShell::spawn(
        "idle-hook",
        &["--dialect=rakitzis", "--rc-compat", "-p", "-i"],
        &[],
        None,
    );
    pty.expect("\x1b[?2004h", 10);
    pty.clear();
    pty.send(b"prompt=('HK> ' ''); fn prompt { echo HOOK_RAN }\r");
    pty.expect("HOOK_RAN", 5);
    pty.expect("\x1b[?2004hHK> ", 5);
    pty.clear();

    // Send an external SIGINT while idle in Editor::read, then cancel draft with Ctrl-C
    // (Outcome::Interrupted bypasses Session::evaluate). The next iteration's prompt hook must run.
    assert_eq!(unsafe { libc::kill(pty.pid(), libc::SIGINT) }, 0);
    std::thread::sleep(std::time::Duration::from_millis(80));
    pty.send(b"\x03");
    let out = pty.expect("\x1b[?2004hHK> ", 5);
    assert!(
        out.contains("HOOK_RAN"),
        "stale idle SIGINT aborted prompt hook after Outcome::Interrupted: {out:?}"
    );
    assert!(pty.exit_cleanly().success());
}

#[test]
fn compat_subshell_does_not_export_signal_functions_to_external_children() {
    let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args([
            "--dialect=rakitzis",
            "--rc-compat",
            "-c",
            "fn sigint { echo hi }; @{ /usr/bin/env }",
        ])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("fn_sigint"),
        "subshell must not export signal handler fn_sigint: {stdout}"
    );
}
