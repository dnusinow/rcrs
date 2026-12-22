use rcrs::core::{Dialect, Shell, check};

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
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["-c", "echo foo >[1=3] |[0=3] cat"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"foo\n");
}

#[test]
fn rakitzis_exports_a_function_without_losing_nested_scope() {
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_rcrs"))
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
            let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_rcrs"));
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
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_rcrs"))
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
        let result = std::process::Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .current_dir(&dir)
            .arg(format!("--dialect={dialect}"))
            .args(["-c", "cdpath=..; cd ./one; pushd gone && popd"])
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert!(result.stdout.is_empty(), "{result:?}");
        assert!(result.stderr.is_empty(), "{result:?}");
    }
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_rcrs"))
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
            let output = std::process::Command::new(env!("CARGO_BIN_EXE_rcrs"))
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
                let output = std::process::Command::new(env!("CARGO_BIN_EXE_rcrs"))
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
