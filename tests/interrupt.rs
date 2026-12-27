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
    shell.run(b"fn sigint; while (true) true; after=yes").unwrap();
    let mut st = 0;
    unsafe { libc::waitpid(poker, &mut st, 0) };
    assert!(shell.variable(b"after").unwrap_or_default().is_empty());
    assert_eq!(
        shell.variable(b"status").unwrap(),
        vec!["signal: interrupt"]
    );
}

#[allow(dead_code)]
fn _keep_io_import(_: io::Result<()>) {}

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
    fn spawn(label: &str, args: &[&str], extra_env: &[(&str, &str)], cwd: Option<&std::path::Path>) -> Self {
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

    #[allow(dead_code)]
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

    let read_err_until = |stderr: &mut std::process::ChildStderr, buf: &mut Vec<u8>, needle: &[u8]| {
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

    assert_eq!(unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) }, 0);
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
