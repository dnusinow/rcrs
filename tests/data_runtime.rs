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
                f := wrap first
                local=changed
                copy=$f
                f=overwritten
                actual := $copy second
                ~ words{get :[1] $actual} first &&
                ~ words{get :[2] $actual} second
            ",
        )
        .unwrap();
    assert_eq!(shell.status(), 0);
}

#[test]
fn structured_bindings_preserve_previous_value_on_failure() {
    let mut shell = shell(Dialect::Rakitzis);
    shell.run(b"x := :[7]").unwrap();
    assert_ne!(shell.run(b"x := false").unwrap(), 0);
    assert_eq!(shell.run(b"~ words{get :[1] $x} 7").unwrap(), 0);
}

#[test]
fn ordinary_shell_commands_reject_structures_as_argv() {
    let mut shell = shell(Dialect::Plan9Port);
    assert!(
        shell
            .run(b"echo :[a b]")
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
fn a_redirected_value_capture_runs_its_callee_in_process() {
    let output = rakitzis_command(
        "x=old; fn mutator { x=changed; { x=isolated } >/dev/null; vector answer }; result := mutator >/dev/null; echo $x words{get :[1] $result}",
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"changed answer\n");
}

#[test]
fn ordinary_functions_export_and_structured_definitions_stay_local() {
    let output = rakitzis_command(
        "fn regular { echo okay }; fn localdata { x := :[one] }; fn localread { read json example }; /usr/bin/env",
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
        .args(["--structured-data", "-c", "cfg := read json $1"])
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
