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
