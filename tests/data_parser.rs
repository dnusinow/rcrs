use rcrs::core::{Dialect, check, syntax::check_with_data};

const DIALECTS: [Dialect; 2] = [Dialect::Plan9Port, Dialect::Rakitzis];

#[test]
fn accepts_collection_assignments_arguments_and_callable_bodies() {
    let source = br#"
ports={{80, 443}}
server={{host: 'localhost', ports: $ports}}
callback=lam{ :read json $1 }
result=**{:get {{server, host}} $server}
:to rcrs {{ {{k: 'a,''b'}}, {{'x,#', '$literal'}} }}
:filter lam{ ':has?' active $1 } {{ {{active: 'yes'}} }} |> :to rcrs
echo '{{braces}}' [ab]* a,b >[2=1]
{{echo nested}}
"#;
    for dialect in DIALECTS {
        check_with_data(source, dialect, true).unwrap();
    }
}

#[test]
fn rejects_malformed_collections() {
    for dialect in DIALECTS {
        for source in [
            b"cfg={{orphan:}}".as_slice(),
            b"cfg={{one, two} }",
            b"cfg=(1 2}",
            b"printf '%s' **{:get (key) $cfg && false}",
            b"echo *{producer; other}",
            b"echo ** {producer}",
            b"echo ***{producer}",
            b"echo *_{producer}",
            b"echo **{producer | cat}",
            b"echo *{producer &}",
            b"echo words{:get name $cfg}",
        ] {
            let error = check_with_data(source, dialect, true).unwrap_err();
            assert!(!error.is_incomplete(), "{source:?}: {error}");
        }
    }
}

#[test]
fn removed_binding_operator_uses_ordinary_lexing() {
    let source = b"cfg := read json settings.json";
    for dialect in DIALECTS {
        assert_eq!(
            check_with_data(source, dialect, true),
            check(source, dialect),
        );
    }
}

#[test]
fn preserves_legacy_grammar_in_classic_mode() {
    let legacy =
        b"_files=(a (b c)); echo $_files :[ab] '{braces}' a,b [xy]* >[2=1]; {{echo nested}}";
    for dialect in DIALECTS {
        assert_eq!(
            check_with_data(legacy, dialect, false),
            check(legacy, dialect)
        );
        check(legacy, dialect).unwrap();
    }
}

#[test]
fn incomplete_collections_can_continue_at_the_prompt() {
    for dialect in DIALECTS {
        for prefix in [
            b"cfg=(1 (2".as_slice(),
            b"cfg={{key: 'partial",
            b"cfg={{host: localhost}",
            b"cfg=lam{",
            b"target=**{:get (key) $cfg",
        ] {
            let error = check_with_data(prefix, dialect, true).unwrap_err();
            assert!(error.is_incomplete(), "{prefix:?}: {error}");
        }

        check_with_data(
            b"cfg={{\n host: localhost,\n ports: {{80,\n443}}\n}}",
            dialect,
            true,
        )
        .unwrap();
    }
}

#[test]
fn existing_plan9port_corpus_passes_without_the_extension() {
    check_with_data(
        include_bytes!("upstream/plan9port/test.rc"),
        Dialect::Plan9Port,
        false,
    )
    .unwrap();
}

#[test]
fn adjacent_unpack_is_contextual_and_accepts_data_pipe_operands() {
    use rcrs::core::syntax::{TokenKind, UnpackMode, lex_with_data};
    for dialect in DIALECTS {
        let source = b"x=*{{{a, b}}}; w=**{{{a, b}}}; y={{**{:vector a:b |> :vector}}}; z='**{literal}'; ~ ** **";
        check_with_data(source, dialect, true).unwrap();
        let tokens = lex_with_data(source, dialect, true).unwrap();
        assert_eq!(
            tokens
                .iter()
                .filter_map(|token| match token.kind {
                    TokenKind::Unpack(mode) => Some(mode),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            [
                UnpackMode::OneLevel,
                UnpackMode::Recursive,
                UnpackMode::Recursive
            ]
        );
        assert!(
            lex_with_data(b"echo **{producer}", dialect, false)
                .unwrap()
                .iter()
                .all(|token| !matches!(token.kind, TokenKind::Unpack(_)))
        );
    }
}

#[test]
fn nested_value_headed_unpack_calls_parse_without_reparsing_their_prefix() {
    let mut operand = String::from(":vector x");
    for _ in 0..26 {
        operand = format!("*{{{operand} other}}");
    }
    let source = format!("echo {operand}");
    for dialect in DIALECTS {
        check_with_data(source.as_bytes(), dialect, true).unwrap();
    }
}

#[test]
fn rakitzis_redirected_structured_command_executes_non_scalar_arguments() {
    use std::process::Command;

    let path = std::env::temp_dir().join(format!(
        "rcrs-rakitzis-redirect-{}.json",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("RCRS_DIALECT", "rakitzis")
        .args([
            "--clean",
            "-c",
            ":to json {{a: 1, b: {{2, 3}}}} > $1; cat $1",
        ])
        .arg(&path)
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&path);
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "status={:?} stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "{\"a\":1,\"b\":[2,3]}\n"
    );
}
