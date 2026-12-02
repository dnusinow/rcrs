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
                    yield :fn { vector $local $1 }
                }
                fn invoke {
                    local=changed
                    f=$2
                    copy=$f
                    f=overwritten
                    $copy $1
                }
                fn same { 'eq?' (first second) $1 }
                fn verify { wrap first :| invoke second :| same }
                data test verify
            ",
        )
        .unwrap();
    assert_eq!(shell.status(), 0);
}

#[test]
fn a_failed_dictionary_assignment_preserves_the_previous_binding() {
    let mut shell = shell(Dialect::Rakitzis);
    shell.run(b"x={{key original}}; duplicate=key").unwrap();
    let error = shell
        .run(b"x={{key replacement $duplicate other}}")
        .unwrap_err();
    assert!(error.to_string().contains("duplicate"), "{error}");
    assert_eq!(shell.run(b"~ words{get key $x} original").unwrap(), 0);
}

#[test]
fn ordinary_shell_commands_reject_structures_as_argv() {
    let mut shell = shell(Dialect::Plan9Port);
    assert!(
        shell
            .run(b"echo ((a b) c)")
            .unwrap_err()
            .to_string()
            .contains("structured")
    );
}

#[test]
fn unconsumed_data_is_rejected_in_a_script() {
    let mut shell = shell(Dialect::Rakitzis);
    assert!(
        shell
            .run(b"vector a b")
            .unwrap_err()
            .to_string()
            .contains("unconsumed")
    );
    assert_eq!(shell.status(), 1);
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
        "x=old; fn mutator { x=changed; { x=isolated } >/dev/null; vector answer }; mutator >/dev/null :| emit json; echo $x",
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"[\"answer\"]\nchanged\n");
}

#[test]
fn ordinary_functions_export_and_structured_definitions_stay_local() {
    let output = rakitzis_command(
        "fn regular { echo okay }; fn localdata { x={{key one}} }; fn localread { read json example }; /usr/bin/env",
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
        .args(["--structured-data", "-c", "read json $1 :| emit json"])
        .arg(path)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains(&marker), "{stderr:?}");
    assert!(!stderr.contains("must be valid UTF-8"), "{stderr:?}");
}

#[test]
fn whatis_finds_callable_bindings_in_structured_mode() {
    let output = rakitzis_command(
        "fn named { echo original }; alias=$named; named=other; whatis named alias get",
    );
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("named=other"), "{stdout:?}");
    assert!(stdout.contains("fn alias {echo original}"), "{stdout:?}");
    assert!(stdout.contains("builtin get"), "{stdout:?}");
}
