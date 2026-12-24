use rcrs::core::{Dialect, Shell};

fn shell(dialect: Dialect) -> Shell {
    let mut shell = Shell::new(dialect, "rcrs".into(), vec![]);
    shell.set_structured_data(true);
    shell
}

#[test]
fn lambda_captures_its_arguments_and_binding_once() {
    let mut shell = shell(Dialect::Plan9Port);
    shell
        .run(
            br"
                fn wrap {
                    local=$1
                    yield lam{ :vector $local $1 }
                }
                fn invoke {
                    local=changed
                    f=$2
                    copy=$f
                    f=overwritten
                    $copy $1
                }
                fn same { ':eq?' {{first, second}} $1 }
                fn verify { wrap first |> invoke second |> same }
                ~ *_{verify} true
            ",
        )
        .unwrap();
    assert_eq!(shell.status(), 0);
}

#[test]
fn a_failed_dictionary_assignment_preserves_the_previous_binding() {
    let mut shell = shell(Dialect::Rakitzis);
    shell.run(b"x={{key: original}}; duplicate=key").unwrap();
    assert_eq!(
        shell
            .run(b"x={{key: replacement, $duplicate: other}}")
            .unwrap(),
        1
    );
    assert_eq!(shell.run(b"~ *_{:get key $x} original").unwrap(), 0);
}

#[test]
fn ordinary_shell_commands_accept_nested_argument_sequences() {
    let mut shell = shell(Dialect::Plan9Port);
    assert_eq!(shell.run(b"echo ((a b) c)").unwrap(), 0);
}

#[test]
fn unconsumed_data_is_discarded_in_a_script() {
    let mut shell = shell(Dialect::Rakitzis);
    assert_eq!(shell.run(b":vector a b").unwrap(), 0);
    assert_eq!(shell.take_data_result(), None);
    assert_eq!(shell.status(), 0);
}

fn rakitzis_command(source: &str) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["--dialect=rakitzis", "--structured-data", "-c", source])
        .output()
        .unwrap()
}

#[test]
fn structured_mode_preserves_rakitzis_redirection_isolation() {
    let output = rakitzis_command(
        "x=old; { x=grouped } >/dev/null; fn mutator { x=from-function }; mutator >/dev/null; echo $x",
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"old\n");
}

#[test]
fn a_redirected_data_pipe_stage_runs_its_callee_in_process() {
    let output = rakitzis_command(
        "x=old; fn mutator { x=changed; { x=isolated } >/dev/null; :vector answer }; mutator >/dev/null |> :to json; echo $x",
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"[\"answer\"]\nchanged\n");
}

#[test]
fn ordinary_functions_export_and_structured_definitions_stay_local() {
    let output = rakitzis_command(
        "fn regular { echo okay }; fn localdata { x={{key: one}} }; fn localread { :read json example }; /usr/bin/env",
    );
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.lines().any(|line| line.contains("regular=")),
        "{stdout:?}"
    );
    assert!(!stdout.contains("localdata="));
    assert!(!stdout.contains("localread="));
}

#[test]
fn read_treats_non_utf8_filenames_as_unix_paths() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let marker = format!("rcrs-missing-data-test-{}-", std::process::id());
    let path = std::env::temp_dir().join(OsString::from_vec([marker.as_bytes(), &[0xff]].concat()));
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args(["--structured-data", "-c", ":read json $1 |> :to json"])
        .arg(path)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains(&marker), "{stderr:?}");
    assert!(!stderr.contains("must be valid UTF-8"), "{stderr:?}");
}

#[test]
fn whatis_distinguishes_named_and_variable_callables() {
    let output = rakitzis_command(
        "fn named { echo original }; alias={:ref named}; named=other; whatis named alias :get",
    );
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("named=other"), "{stdout:?}");
    assert!(stdout.contains("fn named {echo original}"), "{stdout:?}");
    assert!(stdout.contains("alias=Function("), "{stdout:?}");
    assert!(!stdout.contains("fn alias"), "{stdout:?}");
    assert!(stdout.contains("builtin :get"), "{stdout:?}");
}

#[test]
fn runtime_failure_can_be_handled() {
    for dialect in ["plan9port", "rakitzis"] {
        let run = |source: &str| {
            std::process::Command::new(env!("CARGO_BIN_EXE_rcrs"))
                .args(["--dialect", dialect, "--structured-data", "-c", source])
                .output()
                .unwrap()
        };
        let recovered = run(":parse json bad || printf recovered");
        assert!(recovered.status.success(), "{dialect}: {recovered:?}");
        assert_eq!(recovered.stdout, b"recovered");
        assert!(!recovered.stderr.is_empty());
        let failed = run(":parse json bad && printf wrong");
        assert_eq!(failed.status.code(), Some(1));
        assert!(failed.stdout.is_empty());
        let failed = run("flag e +; :parse json bad; printf wrong");
        assert_eq!(failed.status.code(), Some(1));
        assert!(failed.stdout.is_empty());
        let recovered = run("flag e +; :parse json bad || printf recovered; printf continued");
        assert!(recovered.status.success(), "{recovered:?}");
        assert_eq!(recovered.stdout, b"recoveredcontinued");
        let failed = run(":parse json bad |> :map lam{ printf wrong; yield $1 }");
        assert_eq!(failed.status.code(), Some(1));
        assert!(failed.stdout.is_empty());
        let syntax = run("printf wrong; ) || printf recovered");
        assert_eq!(syntax.status.code(), Some(1));
        assert!(syntax.stdout.is_empty());
    }
}

#[test]
fn structured_false_null_and_unused_results() {
    use rcrs::data::Value;
    for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
        let mut shell = shell(dialect);
        assert_eq!(
            shell
                .run(b":parse json false; :parse json null; true")
                .unwrap(),
            0
        );
        assert_eq!(shell.take_data_result(), None);
        shell
            .run(b"fn result { :parse json false; :parse json null }")
            .unwrap();
        assert_eq!(
            shell.run_function_value(b"result", vec![]).unwrap(),
            Value::Null
        );
        shell
            .run(b"fn result { :parse json false || :parse json true }")
            .unwrap();
        assert_eq!(
            shell.run_function_value(b"result", vec![]).unwrap(),
            Value::Bool(false)
        );
        shell
            .run(b"fn result { :parse json false && :parse json null }")
            .unwrap();
        assert_eq!(
            shell.run_function_value(b"result", vec![]).unwrap(),
            Value::Null
        );
        shell
            .run(b"fn result { if (:parse json false) { :parse json null } }")
            .unwrap();
        assert_eq!(
            shell.run_function_value(b"result", vec![]).unwrap(),
            Value::Null
        );
        shell
            .run(b"fn result { :parse json false; return }")
            .unwrap();
        assert!(shell.run_function_value(b"result", vec![]).is_err());
        assert_eq!(shell.status(), 0);
        shell.run(b"fn result { yield false; return 8 }").unwrap();
        assert_eq!(
            shell.run_function_value(b"result", vec![]).unwrap(),
            Value::String("false".into())
        );
        assert_eq!(shell.status(), 0);
        shell.set_interactive_data(true);
        shell.run(b":parse json false").unwrap();
        assert_eq!(shell.take_data_result(), Some(Value::Bool(false)));
        shell.run(b":parse json null; :parse json bad").unwrap();
        assert_eq!(shell.take_data_result(), None);
    }
}

#[test]
fn native_failures_propagate_through_callbacks_and_projection_once() {
    for (dialect, option) in [
        (Dialect::Plan9Port, "plan9port"),
        (Dialect::Rakitzis, "rakitzis"),
    ] {
        let run = |source: &str| {
            std::process::Command::new(env!("CARGO_BIN_EXE_rcrs"))
                .args(["--dialect", option, "--structured-data", "-c", source])
                .output()
                .unwrap()
        };
        for source in [
            ":parse json '[1]' |> :map lam{ :parse json bad } || printf recovered",
            "printf '%s' *_{:parse json bad} || printf recovered",
            "if (:parse json bad) { printf wrong }; if not { printf recovered }",
        ] {
            let output = run(source);
            assert!(output.status.success(), "{source}: {output:?}");
            assert_eq!(output.stdout, b"recovered");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(stderr.lines().count(), 1, "{stderr}");
            assert!(stderr.contains("json:"), "{stderr}");
        }
        let failed = run(":parse json '[1]' |> :map lam{ eval ')' } || printf wrong");
        assert_eq!(failed.status.code(), Some(1));
        assert!(failed.stdout.is_empty(), "{failed:?}");
        assert!(!failed.stderr.is_empty());
        let output = run("fn f { yield answer && printf wrong }; f |> :to json");
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"\"answer\"\n");
        let mut shell = shell(dialect);
        shell.run(b"fn f { :parse json bad }").unwrap();
        let error = shell.run_function_value(b"f", vec![]).unwrap_err();
        assert!(error.message.contains("json:"), "{error:?}");
        assert_eq!(shell.status(), 1);
    }
}

#[test]
fn conditions_and_intermediate_commands_do_not_leak_results() {
    use rcrs::data::Value;
    for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
        let mut shell = shell(dialect);
        shell.set_interactive_data(true);
        for source in [
            ":parse json false; true",
            "if (:parse json false) true",
            "! :parse json null",
            ":parse json false && true",
            ":parse json false; :parse json bad",
        ] {
            shell.run(source.as_bytes()).unwrap();
            assert_eq!(shell.take_data_result(), None, "{source}");
        }
        shell.run(b":parse json bad || :parse json null").unwrap();
        assert_eq!(shell.take_data_result(), Some(Value::Null));
        assert_eq!(shell.status(), 0);
    }
}

#[test]
fn recoverable_runtime_diagnostics_follow_stderr_redirections() {
    let directory =
        std::env::temp_dir().join(format!("rcrs-error-redirection-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(directory.clone());
    for dialect in ["plan9port", "rakitzis"] {
        for source in [
            ":parse json bad >[2]diag || printf recovered",
            ":parse json bad >[2]diag |> :to json || printf recovered",
            "true >[2]diag |> :to json || printf recovered",
        ] {
            let output = std::process::Command::new(env!("CARGO_BIN_EXE_rcrs"))
                .current_dir(&directory)
                .args(["--dialect", dialect, "--structured-data", "-c", source])
                .output()
                .unwrap();
            assert!(output.status.success(), "{dialect}: {source}: {output:?}");
            assert_eq!(output.stdout, b"recovered");
            assert!(output.stderr.is_empty(), "{output:?}");
            let stderr = std::fs::read_to_string(directory.join("diag")).unwrap();
            assert_eq!(stderr.lines().count(), 1, "{source}: {stderr}");
            assert!(
                stderr.contains(if source.starts_with(":parse") {
                    "json:"
                } else {
                    "no structured value"
                }),
                "{stderr}"
            );
        }
    }
}

#[test]
fn unpack_function_definition_round_trips_value_and_call_operands() {
    use std::os::unix::ffi::OsStrExt;
    for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
        let mut original = shell(dialect);
        original
            .run(b"fn unpacked { yield {{*{ {{one, {{two}}}} }, *_{:vector three |> :vector}}} }")
            .unwrap();
        let definition = original.function_definition(b"unpacked").unwrap();
        let mut restored = shell(dialect);
        assert_eq!(restored.run(definition.as_bytes()).unwrap(), 0);
        let expected = rcrs::data::parse("json", br#"["one",["two"],"three"]"#).unwrap();
        assert_eq!(
            restored.run_function_value(b"unpacked", vec![]).unwrap(),
            expected
        );
    }
}

#[test]
fn result_groups_consume_successful_data_once_and_preserve_failed_destinations() {
    use rcrs::core::Argument;
    use rcrs::data::Value;
    for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
        let mut sh = shell(dialect);
        assert_eq!(sh.run(b"v=old; false; v={:parse json null}").unwrap(), 0);
        assert!(matches!(
            sh.variable_arguments(b"v").unwrap().as_slice(),
            [Argument::Value(Value::Null)]
        ));
        assert!(sh.take_data_result().is_none());
        assert_eq!(sh.run(b"v={:parse json false}").unwrap(), 0);
        assert!(matches!(
            sh.variable_arguments(b"v").unwrap().as_slice(),
            [Argument::Value(Value::Bool(false))]
        ));
        assert_ne!(
            sh.run(b"v={:get {{ {{key}}, {{missing}} }} {{key: null}}}")
                .unwrap(),
            0
        );
        assert!(matches!(
            sh.variable_arguments(b"v").unwrap().as_slice(),
            [Argument::Value(Value::Bool(false))]
        ));
        assert_ne!(
            sh.run(b"v={:get {{ {{key}}, {{true}} }} fallback {{key: null}}}")
                .unwrap(),
            0
        );
        assert!(matches!(
            sh.variable_arguments(b"v").unwrap().as_slice(),
            [Argument::Value(Value::Bool(false))]
        ));
        assert!(sh.take_data_result().is_none());
        assert_eq!(sh.run(b"true; v=$v({{}})").unwrap(), 0);
        assert!(matches!(
            sh.variable_arguments(b"v").unwrap().as_slice(),
            [Argument::Value(Value::Bool(false))]
        ));
    }
}

#[test]
fn callable_conversion_formats_and_reparses_inside_named_definition() {
    for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
        let mut original = shell(dialect);
        original
            .run(b"fn install { fn selected=lam{ yield $1 }; fn copy={:ref selected} }")
            .unwrap();
        let printed = original.function_definition(b"install").unwrap();
        use std::os::unix::ffi::OsStrExt;
        let mut restored = shell(dialect);
        restored.run(printed.as_bytes()).unwrap();
        restored.run(b"install").unwrap();
        use rcrs::core::Argument;
        use rcrs::data::Value;
        assert_eq!(
            restored
                .run_function_value(b"copy", vec![Argument::Word("word".into())])
                .unwrap(),
            Value::String("word".into())
        );
    }
}
