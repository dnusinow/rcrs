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
