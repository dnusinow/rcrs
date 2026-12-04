use rcrs::core::{Dialect, Shell, check};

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
