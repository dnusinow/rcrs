use std::process::Command;

#[test]
fn reports_its_version() {
    let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .arg("--version")
        .output()
        .unwrap();

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        concat!("rcrs ", env!("CARGO_PKG_VERSION"), "\n")
    );
}

#[test]
fn initializes_an_rc_file_and_preserves_user_edits() {
    let root = std::env::temp_dir().join(format!("rcrs-init-test-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let result = std::panic::catch_unwind(|| {
        let config_root = root.join("custom config");
        let rc = config_root.join("rcrs/rc");
        let init = || {
            Command::new(env!("CARGO_BIN_EXE_rcrs"))
                .arg("--init")
                .env("XDG_CONFIG_HOME", &config_root)
                .env("HOME", &root)
                .output()
                .unwrap()
        };
        let output = init();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains(rc.to_str().unwrap()));
        let starter = std::fs::read_to_string(&rc).unwrap();
        assert_eq!(starter, include_str!("../examples/rcrc"));
        assert!(
            starter
                .lines()
                .all(|line| line.is_empty() || line.starts_with('#'))
        );
        let check = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .arg("--check")
            .arg(&rc)
            .output()
            .unwrap();
        assert!(check.status.success(), "{check:?}");

        std::fs::write(&rc, b"fn hello { echo hello }\n").unwrap();
        let output = init();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(std::fs::read(&rc).unwrap(), b"fn hello { echo hello }\n");
        assert!(!root.join(".config").exists());
    });
    std::fs::remove_dir_all(root).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[test]
fn checks_source_without_running_it() {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["--check", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"echo must-not-run\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    assert!(output.stdout.is_empty());
    let mut invalid = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["--check", "-"])
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    invalid
        .stdin
        .take()
        .unwrap()
        .write_all(b"echo 'unterminated")
        .unwrap();
    let result = invalid.wait_with_output().unwrap();
    assert!(!result.status.success());
    assert!(!result.stderr.is_empty());
}

#[test]
fn runs_command_strings_with_positional_arguments() {
    let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["-c", "echo $1", "two words"])
        .output()
        .unwrap();

    assert!(output.status.success(), "{:?}", output.stderr);
    assert_eq!(output.stdout, b"two words\n");
}

#[test]
fn rejects_invalid_dialect() {
    let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["--dialect=unknown", "-c", "echo hello"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("dialect"));
}

#[test]
fn preview_retains_fast_callback_when_another_times_out() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["--dialect=plan9port", "-i"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            b"fn slow { /bin/sleep 2; echo slow }; fn fast { echo fast }; theme define demo (-- segment primary function name slow -- segment primary function name fast); theme preview demo\n",
        )
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(String::from_utf8_lossy(&output.stdout).contains("primary: fast\n"));
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    assert!(diagnostics.contains("\"slow\": prompt function timed out"));
    assert!(!diagnostics.contains("\"fast\""));
}

#[test]
fn interactive_shell_exports_its_executable_as_shell() {
    use std::io::Write;
    use std::os::unix::ffi::OsStrExt;
    use std::process::Stdio;

    let executable = env!("CARGO_BIN_EXE_rcrs");
    let mut child = Command::new(executable)
        .args(["-p", "-i"])
        .env("SHELL", "/bin/zsh")
        .env("RCRS_HISTORY_PERSIST", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            b"echo $SHELL\n/usr/bin/printenv SHELL\nSHELL=/bin/sh\n/usr/bin/printenv SHELL\n",
        )
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let values: Vec<_> = output
        .stdout
        .strip_suffix(b"\n")
        .unwrap()
        .split(|&byte| byte == b'\n')
        .collect();
    let path = std::fs::canonicalize(executable).unwrap();
    assert_eq!(
        values,
        [
            path.as_os_str().as_bytes(),
            path.as_os_str().as_bytes(),
            b"/bin/sh"
        ]
    );

    let script = Command::new(executable)
        .args(["-c", "/usr/bin/printenv SHELL"])
        .env("SHELL", "/bin/zsh")
        .output()
        .unwrap();
    assert!(script.status.success(), "{script:?}");
    assert_eq!(script.stdout, b"/bin/zsh\n");
}
