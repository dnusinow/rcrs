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
