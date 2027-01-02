mod common;

use rcrs::core::{Dialect, Shell, check};

fn run_isolated_test(test_name: &str, sentinel: &str) -> bool {
    if std::env::var_os(sentinel).is_some() {
        return false;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name, "--test-threads=1", "--nocapture"])
        .env(sentinel, "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && stdout.contains("test result: ok. 1 passed;"),
        "isolated test {test_name} failed: status={:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        output.status
    );
    true
}

#[test]
fn parent_redirection_restores_close_on_exec_flag() {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let file = std::fs::File::open("/dev/null").unwrap();
    let raw = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 50) };
    assert!(raw >= 0);
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    let mut shell =
        rcrs::core::Shell::new(rcrs::core::Dialect::Plan9Port, "rcrs".into(), Vec::new());
    let source = format!("echo restored >[{}]/dev/null", fd.as_raw_fd());
    shell.run(source.as_bytes()).unwrap();
    let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) };
    assert_eq!(flags & libc::FD_CLOEXEC, libc::FD_CLOEXEC);
}

#[test]
fn check_accepts_nested_lists_quotes_and_control_flow() {
    check(
        b"x=((a b) ('c''d' '')); fn sample { if (~ $#x 4) echo $x(3) }",
        Dialect::Plan9Port,
    )
    .unwrap();
}

#[test]
fn check_distinguishes_incomplete_source() {
    assert!(
        check(b"fn unfinished {", Dialect::Plan9Port)
            .unwrap_err()
            .is_incomplete()
    );
    assert!(!check(b")", Dialect::Plan9Port).unwrap_err().is_incomplete());
}

#[test]
fn executes_an_rc_function_and_preserves_list_boundaries() {
    let mut shell = Shell::new(Dialect::Plan9Port, "rcrs".into(), vec![]);
    assert_eq!(
        shell
            .run(b"x=('one two' '' three); fn f { ~ $#* 3 && ~ $2 '' }; f $x")
            .unwrap(),
        0,
    );
    assert_ne!(shell.run(b"~ $#x 1").unwrap(), 0);
}

#[test]
fn parses_the_plan9port_syntax_corpus() {
    check(
        include_bytes!("upstream/plan9port/test.rc"),
        Dialect::Plan9Port,
    )
    .unwrap();
}

#[test]
fn pipeline_descriptor_overlaps_are_safe() {
    let result = common::rcrs_command()
        .args(["-c", "echo foo >[1=3] |[0=3] cat"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"foo\n");
}

#[test]
fn rakitzis_exports_a_function_without_losing_nested_scope() {
    let result = common::rcrs_command()
        .args([
            "--dialect=rakitzis",
            "-c",
            "fn f { if (false) { echo wrong; exit 7 }; echo correct }; $0 -c f",
        ])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"correct\n");
}

#[test]
fn rakitzis_keeps_standalone_assignment_chains() {
    let mut shell = Shell::new(Dialect::Rakitzis, "rcrs".into(), vec![]);
    shell.run(b"a=first b=second").unwrap();
    shell.run(b"a=temporary b=ignored true").unwrap();
    assert_eq!(shell.variable(b"a").unwrap(), ["first"]);
    assert_eq!(shell.variable(b"b").unwrap(), ["second"]);
}

#[test]
fn escaped_newline_requires_input_for_the_following_line() {
    for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
        assert!(
            check(b"echo text \\\n", dialect)
                .unwrap_err()
                .is_incomplete()
        );
        check(b"echo text \\\nmore", dialect).unwrap();
    }
}

#[test]
fn tilde_expands_in_native_home_paths_and_path_lists() {
    for dialect in ["plan9port", "rakitzis"] {
        let command = |script: &str, compat: bool| {
            let mut cmd = common::rcrs_command();
            cmd.arg(format!("--dialect={dialect}"));
            if compat {
                cmd.arg("--rc-compat");
            }
            cmd.env("HOME", "/home/my user")
                .args(["-c", script])
                .output()
                .unwrap()
        };
        let result = command(
            "path=(/usr/bin ~/bin); /usr/bin/printenv PATH; /bin/echo ~ ~^'/My Notes' ~/notes '~/notes' a/~ ~someone; ~ /usr/bin /usr/*",
            false,
        );
        assert!(result.status.success(), "{result:?}");
        assert_eq!(
            result.stdout,
            b"/usr/bin:/home/my user/bin\n/home/my user /home/my user/My Notes /home/my user/notes ~/notes a/~ ~someone\n"
        );
        let result = command("/bin/echo ~/notes ~", true);
        assert!(result.status.success(), "{result:?}");
        assert_eq!(result.stdout, b"~/notes ~\n");
    }
}

#[test]
fn tilde_uses_live_home_and_falls_back_to_rc_home() {
    let result = common::rcrs_command()
        .args(["-c", "home=(/rc /ignored); HOME=(); /bin/echo ~/src; HOME=/live /bin/echo ~; home=(); /bin/echo ~/src; HOME=(/a /b); /bin/echo ~"])
        .output()
        .unwrap();
    assert_eq!(result.stdout, b"/rc/src\n/live\n~/src\n");
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("HOME must contain a single pathname")
    );
}

#[test]
fn directory_stack_shares_cd_resolution_and_survives_failed_changes() {
    let dir = std::env::temp_dir().join(format!("rcrs-directory-stack-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(dir.clone());
    let dir = dir.canonicalize().unwrap();
    for name in ["one", "two three", "gone"] {
        std::fs::create_dir(dir.join(name)).unwrap();
    }
    for dialect in ["plan9port", "rakitzis"] {
        let result = common::rcrs_command()
            .current_dir(&dir)
            .arg(format!("--dialect={dialect}"))
            .args(["-c", "cdpath=..; cd ./one; pushd gone && popd"])
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert!(result.stdout.is_empty(), "{result:?}");
        assert!(result.stderr.is_empty(), "{result:?}");
    }
    let result = common::rcrs_command()
        .current_dir(&dir)
        .args([
            "-c",
            "cdpath=.; if (popd) exit 1; pushd one && pushd ../'two three' && pushd && /bin/pwd; @ { popd; /bin/pwd }; dirs; popd && /bin/pwd; popd && /bin/pwd; cd gone; pushd ../one; /bin/rmdir ../gone; if (popd) exit 2; dirs; if (pushd missing) exit 3; dirs",
        ])
        .output()
        .unwrap();
    let initial = dir.display();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        String::from_utf8(result.stdout).unwrap(),
        format!(
            "{initial}/one\n{initial}/two three\n{initial}/one\n'{initial}/two three'\n{initial}\n{initial}/two three\n{initial}\n{initial}/one\n{initial}/gone\n{initial}/one\n{initial}/gone\n"
        )
    );
    assert!(String::from_utf8_lossy(&result.stderr).contains("popd"));
}

#[test]
fn native_mode_synchronizes_physical_pwd_and_oldpwd() {
    let dir = std::env::temp_dir().join(format!("rcrs-pwd-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("one")).unwrap();
    std::fs::create_dir_all(dir.join("two")).unwrap();
    std::os::unix::fs::symlink(dir.join("two"), dir.join("link-two")).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(dir.clone());
    let dir = dir.canonicalize().unwrap();
    let one = dir.join("one");
    let two = dir.join("two");

    for dialect in ["plan9port", "rakitzis"] {
        let output = common::rcrs_command()
            .current_dir(&one)
            .env("PWD", "/stale/inherited/pwd")
            .env_remove("OLDPWD")
            .env_remove("RCRS_DIALECT")
            .env_remove("RCRS_COMPAT")
            .arg(format!("--dialect={dialect}"))
            .args([
                "-c",
                concat!(
                    "/usr/bin/printenv PWD; ",
                    "cd ../link-two && /usr/bin/printenv PWD && /usr/bin/printenv OLDPWD; ",
                    "if (cd ../missing) exit 1; ",
                    "/usr/bin/printenv PWD; /usr/bin/printenv OLDPWD; ",
                    "@ { cd ../one; /usr/bin/printenv PWD; /usr/bin/printenv OLDPWD }; ",
                    "/usr/bin/printenv PWD; ",
                    "pushd ../one && /usr/bin/printenv PWD && /usr/bin/printenv OLDPWD; ",
                    "popd && /usr/bin/printenv PWD && /usr/bin/printenv OLDPWD"
                ),
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{dialect}: {output:?}");
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!(
                "{one}\n{two}\n{one}\n{two}\n{one}\n{one}\n{two}\n{two}\n{one}\n{two}\n{two}\n{one}\n",
                one = one.display(),
                two = two.display()
            ),
            "{dialect}"
        );
    }

    // Classic mode leaves inherited PWD untouched for upstream compatibility.
    let classic = common::rcrs_command()
        .current_dir(&one)
        .env("PWD", "/stale/inherited/pwd")
        .env_remove("RCRS_DIALECT")
        .env_remove("RCRS_COMPAT")
        .args(["--rc-compat", "-c", "cd ../two; /usr/bin/printenv PWD"])
        .output()
        .unwrap();
    assert!(classic.status.success(), "{classic:?}");
    assert_eq!(
        String::from_utf8(classic.stdout).unwrap(),
        "/stale/inherited/pwd\n"
    );
}

#[test]
fn native_umask_changes_file_creation_mode_and_isolates_subshells() {
    use std::os::unix::fs::PermissionsExt;

    let dir = std::env::temp_dir().join(format!("rcrs-umask-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(dir.clone());

    for dialect in ["plan9port", "rakitzis"] {
        let sub = dir.join(dialect);
        std::fs::create_dir_all(&sub).unwrap();
        let output = common::rcrs_command()
            .current_dir(&sub)
            .env_remove("RCRS_DIALECT")
            .env_remove("RCRS_COMPAT")
            .arg(format!("--dialect={dialect}"))
            .args([
                "-c",
                concat!(
                    "whatis umask; ",
                    "umask 022 && /bin/echo hi > open && ",
                    "umask 077 && /bin/echo hi > secret && ",
                    "/bin/sh -c 'echo child > child_secret' && ",
                    "@ { umask 022; /bin/echo hi > subshell_open }; ",
                    "/bin/echo hi > after_subshell && ",
                    "if (umask bad) exit 2; ",
                    "if (umask 999) exit 3; ",
                    "if (umask 022 extra) exit 4; ",
                    "umask"
                ),
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{dialect}: {output:?}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.contains("builtin umask\n"), "{dialect}: {stdout:?}");
        assert!(stdout.ends_with("077\n"), "{dialect}: {stdout:?}");

        let mode = |name: &str| {
            std::fs::metadata(sub.join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(mode("open"), 0o644, "{dialect}");
        assert_eq!(mode("secret"), 0o600, "{dialect}");
        assert_eq!(mode("child_secret"), 0o600, "{dialect}");
        assert_eq!(mode("subshell_open"), 0o644, "{dialect}");
        assert_eq!(mode("after_subshell"), 0o600, "{dialect}");
    }
}

#[test]
fn native_sigexit_preserves_status_and_runs_on_fatal_errors() {
    use std::io::Write;

    for dialect in ["plan9port", "rakitzis"] {
        // Explicit exit status is preserved when sigexit completes normally.
        let preserved = common::rcrs_command()
            .env_remove("RCRS_DIALECT")
            .env_remove("RCRS_COMPAT")
            .arg(format!("--dialect={dialect}"))
            .args(["-c", "fn sigexit { /bin/echo cleaned }; exit 7"])
            .output()
            .unwrap();
        assert_eq!(preserved.status.code(), Some(7), "{dialect}: {preserved:?}");
        assert_eq!(String::from_utf8(preserved.stdout).unwrap(), "cleaned\n");

        // Explicit exit inside sigexit overrides the original status.
        let overridden = common::rcrs_command()
            .env_remove("RCRS_DIALECT")
            .env_remove("RCRS_COMPAT")
            .arg(format!("--dialect={dialect}"))
            .args(["-c", "fn sigexit { /bin/echo cleaned; exit 42 }; exit 7"])
            .output()
            .unwrap();
        assert_eq!(
            overridden.status.code(),
            Some(42),
            "{dialect}: {overridden:?}"
        );
        assert_eq!(String::from_utf8(overridden.stdout).unwrap(), "cleaned\n");

        // Fatal evaluation error still dispatches sigexit and exits non-zero.
        let fatal = common::rcrs_command()
            .env_remove("RCRS_DIALECT")
            .env_remove("RCRS_COMPAT")
            .arg(format!("--dialect={dialect}"))
            .args(["-c", "fn sigexit { /bin/echo cleaned }; return 7"])
            .output()
            .unwrap();
        assert_eq!(fatal.status.code(), Some(1), "{dialect}: {fatal:?}");
        assert_eq!(String::from_utf8_lossy(&fatal.stdout), "cleaned\n");
        assert!(
            String::from_utf8_lossy(&fatal.stderr).contains("return outside of function"),
            "{dialect}: {fatal:?}"
        );

        // Stdin parse error after registering sigexit still runs sigexit.
        let mut child = common::rcrs_command()
            .env_remove("RCRS_DIALECT")
            .env_remove("RCRS_COMPAT")
            .arg(format!("--dialect={dialect}"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"fn sigexit { /bin/echo cleaned }\n)\n")
            .unwrap();
        let stdin_err = child.wait_with_output().unwrap();
        assert_eq!(stdin_err.status.code(), Some(1), "{dialect}: {stdin_err:?}");
        assert_eq!(String::from_utf8(stdin_err.stdout).unwrap(), "cleaned\n");

        // Subshell does not run parent sigexit.
        let subshell = common::rcrs_command()
            .env_remove("RCRS_DIALECT")
            .env_remove("RCRS_COMPAT")
            .arg(format!("--dialect={dialect}"))
            .args(["-c", "fn sigexit { /bin/echo once }; @ { true }"])
            .output()
            .unwrap();
        assert!(subshell.status.success(), "{dialect}: {subshell:?}");
        assert_eq!(String::from_utf8(subshell.stdout).unwrap(), "once\n");
    }
}

#[test]
fn writable_status_controls_branching() {
    for (dialect, name, success) in [
        (Dialect::Plan9Port, "plan9port", "''"),
        (Dialect::Rakitzis, "rakitzis", "0"),
    ] {
        for native in [false, true] {
            if dialect == Dialect::Rakitzis && !native {
                continue;
            }
            let mut shell = Shell::new(dialect, "rcrs".into(), vec![]);
            shell.set_structured_data(native);
            assert_eq!(shell.run(b"status=4 && printf wrong").unwrap(), 4);
            assert_eq!(shell.variable(b"status").unwrap(), ["4"]);
            assert_eq!(shell.run(b"ordinary=value").unwrap(), 4);
            assert_eq!(shell.run(b"status=1 true").unwrap(), 4);
            assert_eq!(shell.variable(b"status").unwrap(), ["4"]);
            let source = format!("status=4 && printf wrong; status={success} && printf ok");
            let output = common::rcrs_command()
                .args([
                    "--dialect",
                    name,
                    if native {
                        "--structured-data"
                    } else {
                        "--rc-compat"
                    },
                    "-c",
                    &source,
                ])
                .output()
                .unwrap();
            assert!(output.status.success(), "{name}: {output:?}");
            assert_eq!(output.stdout, b"ok");
        }
    }
}

#[test]
fn classic_rakitzis_status_assignment_is_ignored() {
    let mut shell = Shell::new(Dialect::Rakitzis, "rcrs".into(), vec![]);
    assert_eq!(shell.run(b"status=4").unwrap(), 0);
    assert_eq!(shell.variable(b"status").unwrap(), ["0"]);
    assert_eq!(shell.run(b"false; status=0").unwrap(), 1);
    assert_eq!(shell.variable(b"status").unwrap(), ["1"]);
    assert_eq!(shell.run(b"status=4 true").unwrap(), 0);
    assert_eq!(shell.variable(b"status").unwrap(), ["0"]);
}

#[test]
fn status_preserves_dialect_pipeline_and_signal_encodings() {
    if run_isolated_test(
        "status_preserves_dialect_pipeline_and_signal_encodings",
        "RCRS_ISOLATED_STATUS_ENCODINGS",
    ) {
        return;
    }
    for (dialect, name, pipeline, signal, code) in [
        (
            Dialect::Plan9Port,
            "plan9port",
            vec!["3|4"],
            "signal: kill",
            3,
        ),
        (Dialect::Rakitzis, "rakitzis", vec!["3", "4"], "sigterm", 1),
    ] {
        for native in [false, true] {
            let mut shell = Shell::new(dialect, "rcrs".into(), vec![]);
            shell.set_structured_data(native);
            assert_eq!(
                shell
                    .run(b"/bin/sh -c 'exit 3' | /bin/sh -c 'exit 4'")
                    .unwrap(),
                code
            );
            assert_eq!(shell.variable(b"status").unwrap(), pipeline);
            if native || dialect == Dialect::Rakitzis {
                shell
                    .run(b"fn f { /bin/sh -c 'exit 3' | /bin/sh -c 'exit 4'; return $status }")
                    .unwrap();
                assert_eq!(shell.run(b"f").unwrap(), code);
                assert_eq!(shell.variable(b"status").unwrap(), pipeline);
            }
            assert_eq!(shell.run(b"/bin/sh -c 'kill -TERM $$'").unwrap(), 1);
            assert_eq!(shell.variable(b"status").unwrap(), [signal]);
            for source in [
                "/bin/sh -c 'exit 3' | /bin/sh -c 'exit 4'; exit $status",
                "/bin/sh -c 'exit 3' | /bin/sh -c 'exit 4'; exit",
            ] {
                let output = common::rcrs_command()
                    .args([
                        "--dialect",
                        name,
                        if native {
                            "--structured-data"
                        } else {
                            "--rc-compat"
                        },
                        "-c",
                        source,
                    ])
                    .output()
                    .unwrap();
                assert_eq!(output.status.code(), Some(code), "{output:?}");
            }
        }
    }
}

#[test]
fn plan9port_accepts_its_classic_status_strings() {
    for native in [false, true] {
        let mut shell = Shell::new(Dialect::Plan9Port, "rcrs".into(), vec![]);
        shell.set_structured_data(native);
        for (word, code) in [
            ("0|0", 0),
            ("foo", 1),
            ("|4", 1),
            ("03x", 3),
            ("3|4", 3),
            ("00", 0),
        ] {
            assert_eq!(
                shell.run(format!("status='{}'", word).as_bytes()).unwrap(),
                code
            );
            assert_eq!(shell.variable(b"status").unwrap(), [word]);
        }
    }
}

#[test]
fn temporary_status_preserves_nonlocal_control_flow() {
    for dialect in ["plan9port", "rakitzis"] {
        for native in [false, true] {
            if !native && dialect == "rakitzis" {
                continue;
            }
            let run = |source: &str, flags: &[&str]| {
                common::rcrs_command()
                    .args([
                        "--dialect",
                        dialect,
                        if native {
                            "--structured-data"
                        } else {
                            "--rc-compat"
                        },
                    ])
                    .args(flags)
                    .args(["-c", source])
                    .output()
                    .unwrap()
            };
            let exited = run("status=0 exit 7", &[]);
            assert_eq!(
                exited.status.code(),
                Some(7),
                "{dialect}, {native}: {exited:?}"
            );
            let exited = run("status=0 /usr/bin/false; printf wrong", &["-e"]);
            assert_eq!(exited.status.code(), Some(1), "{exited:?}");
            assert!(exited.stdout.is_empty());
            if native {
                let exited = run("status=0 :parse json bad; printf wrong", &["-e"]);
                assert_eq!(exited.status.code(), Some(1), "{exited:?}");
                assert!(exited.stdout.is_empty());
                let returned = run("fn f { status=0 return 7 }; f || printf recovered", &[]);
                assert!(returned.status.success(), "{returned:?}");
                assert_eq!(returned.stdout, b"recovered");
                let yielded = run("fn f {status=0 yield value}; status=4; f |> :to json", &[]);
                assert!(yielded.status.success(), "{yielded:?}");
                assert_eq!(yielded.stdout, b"\"value\"\n");
            }
        }
    }
}

#[test]
fn classic_rakitzis_status_truth_uses_raw_wait_status() {
    let run = |source: &str| {
        common::rcrs_command()
            .args(["--dialect", "rakitzis", "--rc-compat", "-c", source])
            .output()
            .unwrap()
    };
    for (word, code, diagnostic) in [
        ("''", 0, false),
        ("+3", 1, true),
        ("-1", 1, true),
        ("2147483648", 1, true),
        ("18446744073709551615", 1, true),
        ("4294967296", 0, false),
        ("+core", 0, false),
        ("256", 0, false),
    ] {
        let output = run(&format!("exit {word}"));
        assert_eq!(output.status.code(), Some(code), "{word}: {output:?}");
        assert_eq!(!output.stderr.is_empty(), diagnostic, "{word}: {output:?}");
    }
    for (word, success, visible) in [
        ("256", false, "0"),
        ("+core", false, "0"),
        ("16777216", true, "0"),
        ("4294967296", true, "0"),
        ("''", true, "0"),
        ("257", false, "1"),
    ] {
        let output = run(&format!(
            "fn f {{return {word}}}; f && printf yes; printf '<%s>' $status"
        ));
        let expected = if success {
            "yes<0>".to_owned()
        } else {
            format!("<{visible}>")
        };
        assert_eq!(output.stdout, expected.as_bytes(), "{word}: {output:?}");
        let output = run(&format!(
            "fn f {{return {word}}}; f || printf no; printf '<%s>' $status"
        ));
        let expected = if success {
            format!("<{visible}>")
        } else {
            "no<0>".to_owned()
        };
        // printf resets $status when the right-hand command is selected.
        assert_eq!(output.stdout, expected.as_bytes(), "{word}: {output:?}");
    }
}

#[test]
fn native_rakitzis_status_preserves_full_numeric_value() {
    let mut shell = Shell::new(Dialect::Rakitzis, "rcrs".into(), vec![]);
    shell.set_structured_data(true);
    assert_eq!(shell.run(b"status='' && true").unwrap(), 0);
    assert_eq!(shell.variable(b"status").unwrap(), ["0"]);
    assert_eq!(shell.run(b"status=256 && printf wrong").unwrap(), 256);
    assert_eq!(shell.variable(b"status").unwrap(), ["256"]);
    assert_eq!(shell.run(b"status=(0 256) && printf wrong").unwrap(), 1);
    assert_eq!(shell.variable(b"status").unwrap(), ["0", "256"]);
    shell.run(b"fn f {return 256}").unwrap();
    assert_eq!(shell.run(b"f && printf wrong").unwrap(), 256);
    assert_eq!(shell.run(b"f || true").unwrap(), 0);
    let output = common::rcrs_command()
        .args([
            "--dialect",
            "rakitzis",
            "--structured-data",
            "-c",
            "status=256",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}"); // ABI low byte is zero.
}

#[test]
fn adjacent_argument_groups_are_native_chains_only() {
    for dialect in ["plan9port", "rakitzis"] {
        for mode in ["--structured-data", "--rc-compat"] {
            let output = common::rcrs_command()
                .args(["--dialect", dialect, mode, "-c", "x=(a b); /bin/echo $x(1)(1); /bin/echo $x(2) (1); /bin/echo ordinary,word (1,2)"])
                .output().unwrap();
            assert!(output.status.success(), "{dialect} {mode}: {output:?}");
            let expected = if mode == "--rc-compat" {
                b"a 1\nb 1\nordinary,word 1,2\n".as_slice()
            } else {
                b"a\nb 1\nordinary,word 1,2\n".as_slice()
            };
            assert_eq!(output.stdout, expected, "{dialect} {mode}: {output:?}");
        }
    }
}

#[test]
fn last_pipeline_stage_scope_by_mode() {
    for dialect in ["plan9port", "rakitzis"] {
        for native in [false, true] {
            let run = |source| {
                common::rcrs_command()
                    .args([
                        "--dialect",
                        dialect,
                        if native {
                            "--structured-data"
                        } else {
                            "--rc-compat"
                        },
                        "-c",
                        source,
                    ])
                    .output()
                    .unwrap()
            };
            let local = native || dialect == "plan9port";
            let scope = run("x=old; true | { x=new }; @ { true | { x=isolated } }; echo $x");
            assert!(scope.status.success(), "{scope:?}");
            assert_eq!(scope.stdout, if local { b"new\n" } else { b"old\n" });
            let control = run("true | exit 7; echo continued");
            assert_eq!(control.status.code(), Some(if local { 7 } else { 0 }));
            assert_eq!(
                &control.stdout,
                if local {
                    b"".as_slice()
                } else {
                    b"continued\n"
                }
            );

            if native {
                let values = run(concat!(
                    "v={printf '%s' '{\"port\":443}' | :read json -}; :to json $v; ",
                    "false | :parse json 42; ",
                    "v={false | :parse json 42} || :to json $v; ",
                    "fn f { true | yield {{kept}}; echo wrong }; returned={f}; :to json $returned; ",
                ));
                assert!(values.status.success(), "{values:?}");
                assert_eq!(
                    values.stdout,
                    b"{\"port\":443}\n{\"port\":443}\n[\"kept\"]\n"
                );
            }
        }
    }
}

#[test]
fn local_pipeline_keeps_raw_status_and_restores_nested_descriptors() {
    let output = common::rcrs_command()
        .args([
            "--dialect=plan9port", "--rc-compat", "-c",
            "/bin/sh -c 'exit 3' | { status=ERROR }; printf '[%s]\n' $status; /bin/sh -c 'exit 3' | /bin/sh -c 'exit 5' | /bin/sh -c 'exit 7'; printf '[%s]\n' $status; /bin/sh -c 'printf payload >&2' |[4=2] { /bin/cat <[0=4] }; echo restored",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"[3|ERROR]\n[3|7]\npayloadrestored\n");
}

#[test]
fn local_pipeline_restores_closed_destinations_and_reaps_short_producers() {
    if run_isolated_test(
        "local_pipeline_restores_closed_destinations_and_reaps_short_producers",
        "RCRS_ISOLATED_LOCAL_PIPELINE",
    ) {
        return;
    }
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    let file = std::fs::File::open("/dev/null").unwrap();
    let fd = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 50) };
    assert!(fd >= 50);
    let _owned = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut shell = Shell::new(Dialect::Plan9Port, "rcrs".into(), vec![]);
    shell.set_structured_data(true);
    let source = format!("true |[{fd}=1] {{ true >[{fd}=] }}");
    assert_eq!(shell.run(source.as_bytes()).unwrap(), 0);
    assert_eq!(unsafe { libc::fcntl(fd, libc::F_GETFD) }, libc::FD_CLOEXEC);

    let output = common::rcrs_command()
        .args([
            "--structured-data", "-c",
            "true |[8=1] { true >[8=] }; /bin/sh -c 'test ! -e /dev/fd/8' || exit 8; /usr/bin/yes x | /usr/bin/head -n 1; printf 'restored\n'",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"x\nrestored\n");
}

#[test]
fn classic_signals_report_the_actual_wait_outcome_once() {
    for dialect in ["plan9port", "rakitzis"] {
        for source in [
            "/bin/sh -c 'kill -TERM $$'",
            "/bin/sh -c 'kill -TERM $$' | true",
            "true | /bin/sh -c 'kill -TERM $$'",
        ] {
            let output = common::rcrs_command()
                .args(["--dialect", dialect, "--rc-compat", "-c", source])
                .output()
                .unwrap();
            let diagnostic = String::from_utf8_lossy(&output.stderr);
            if dialect == "plan9port" {
                let (pid, message) = diagnostic.split_once(": ").unwrap();
                assert!(pid.parse::<u32>().is_ok(), "{diagnostic:?}");
                assert_eq!(message, "signal: kill\n");
            } else {
                assert_eq!(diagnostic, "terminated\n");
            }
        }
    }
}

#[test]
fn closed_stdout_substitutions_do_not_clobber_pipe_descriptors() {
    for dialect in ["plan9port", "rakitzis"] {
        let cmd_sub = common::rcrs_command()
            .args([
                &format!("--dialect={dialect}"),
                "-c",
                "{ x=`{echo ok}; ~ $x ok } >[1=]",
            ])
            .output()
            .unwrap();
        assert!(cmd_sub.status.success(), "{dialect} cmd_sub: {cmd_sub:?}");

        let proc_sub = common::rcrs_command()
            .args([
                &format!("--dialect={dialect}"),
                "-c",
                "{ cat <{echo ok} >[1=2] } >[1=] <[0=]",
            ])
            .output()
            .unwrap();
        assert!(
            proc_sub.status.success(),
            "{dialect} proc_sub: {proc_sub:?}"
        );
        assert_eq!(proc_sub.stderr, b"ok\n", "{dialect} proc_sub: {proc_sub:?}");
    }
}

#[test]
fn double_quotes_group_literal_arguments_only_in_native_mode() {
    let script = r#"printf '<%s>\n' "Phase 2" pre"one two"post "" "say ""yes""" "$HOME\path""#;
    for dialect in ["--dialect=plan9port", "--dialect=rakitzis"] {
        let result = common::rcrs_command()
            .args([dialect, "-c", script])
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(
            result.stdout,
            b"<Phase 2>\n<preone twopost>\n<>\n<say \"yes\">\n<$HOME\\path>\n"
        );

        let result = common::rcrs_command()
            .args(["--rc-compat", dialect, "-c", r#"printf '<%s>\n' "Phase 2""#])
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(result.stdout, b"<\"Phase>\n<2\">\n");
    }

    let result = common::rcrs_command()
        .args(["-c", r#"words=(Phase 2); printf '<%s>\n' $"words"#])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"<Phase 2>\n");
}
