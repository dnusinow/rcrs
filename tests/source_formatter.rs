use rcrs::core::{Dialect, source_format::format_source};

#[test]
fn empty_and_normalized_sources_have_no_edits() {
    for source in [b"".as_slice(), b"echo one two\n"] {
        let formatted = format_source(source, Dialect::Plan9Port, true).unwrap();
        assert_eq!(formatted.bytes, source);
        assert!(formatted.edits.is_empty());
    }
}

#[test]
fn normalizes_word_gaps_without_changing_literal_or_comment_bytes() {
    let source = b"echo   'a*'\t\tbad\xff    # keep \xfe\n";
    for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
        for structured_data in [false, true] {
            let formatted = format_source(source, dialect, structured_data).unwrap();
            assert_eq!(formatted.bytes, b"echo 'a*' bad\xff    # keep \xfe\n");

            let mut rebuilt = source.to_vec();
            for edit in formatted.edits.iter().rev() {
                rebuilt.splice(edit.range.clone(), edit.replacement.iter().copied());
            }
            assert_eq!(rebuilt, formatted.bytes);
            assert_eq!(formatted.map_offset(5), 5);
            assert_eq!(formatted.map_offset(6), 5);
            assert_eq!(formatted.map_offset(7), 5);
            assert_eq!(formatted.map_offset(14), 11);
            assert_eq!(formatted.map_offset(source.len()), rebuilt.len());

            let second = format_source(&rebuilt, dialect, structured_data).unwrap();
            assert!(second.edits.is_empty());
        }
    }
}

#[test]
fn incomplete_source_retains_parser_diagnostic() {
    let source = b"fn f { echo missing";
    let error = format_source(source, Dialect::Plan9Port, true).unwrap_err();
    assert!(error.is_incomplete());
    assert_eq!(error.span, source.len()..source.len());
}

#[test]
fn retains_passive_profile_and_queued_here_documents() {
    let source = b"config  preferences {{version: 2}}\r\necho    args <<'ONE' <<TWO\r\none\xff\nONE\nsecond\nTWO\necho   done\r\n";
    let formatted = format_source(source, Dialect::Plan9Port, true).unwrap();
    assert_eq!(
        formatted.bytes,
        b"config  preferences {{version: 2}}\r\necho args <<'ONE' <<TWO\r\none\xff\nONE\nsecond\nTWO\necho done\r\n"
    );
}

#[test]
fn command_and_block_layout_fixtures() {
    macro_rules! fixture {
        ($name:literal) => {
            (
                $name,
                include_bytes!(concat!("fixtures/formatter/", $name, ".in.rc")).as_slice(),
                include_bytes!(concat!("fixtures/formatter/", $name, ".out.rc")).as_slice(),
            )
        };
    }
    for (name, source, expected) in [
        fixture!("function"),
        fixture!("conditional"),
        fixture!("one-line"),
        fixture!("scoped"),
        fixture!("switch"),
        fixture!("empty"),
        fixture!("paragraphs"),
        fixture!("mixed"),
        fixture!("protected"),
        fixture!("profile"),
    ] {
        let formatted = format_source(source, Dialect::Plan9Port, true)
            .unwrap_or_else(|error| panic!("{name}: {}", error.message));
        assert_eq!(
            String::from_utf8_lossy(&formatted.bytes),
            String::from_utf8_lossy(expected),
            "{name}"
        );
        assert_eq!(formatted.bytes, expected, "{name}");
        let second = format_source(&formatted.bytes, Dialect::Plan9Port, true).unwrap();
        assert!(second.edits.is_empty(), "{name}");
    }
}

#[test]
fn preserves_here_document_introducing_line() {
    let source = b"fn f { cat <<EOF; echo   ok\nbody\nEOF\n}\n";
    let formatted = format_source(source, Dialect::Plan9Port, true).unwrap();
    assert_eq!(
        formatted.bytes,
        b"fn f {\n    cat <<EOF; echo ok\nbody\nEOF\n}\n"
    );
    assert!(
        format_source(&formatted.bytes, Dialect::Plan9Port, true)
            .unwrap()
            .edits
            .is_empty()
    );
}

#[test]
fn ignores_opaque_line_endings_and_preserves_a_final_continuation() {
    let source = b"fn f {\r\necho `{echo first\necho second}\r\n}\r\n";
    let formatted = format_source(source, Dialect::Plan9Port, true).unwrap();
    assert_eq!(
        formatted.bytes,
        b"fn f {\r\n    echo `{echo first\necho second}\r\n}\r\n"
    );
    let continuation = b"echo a \\\n  ";
    assert!(
        format_source(continuation, Dialect::Plan9Port, true)
            .unwrap()
            .edits
            .is_empty()
    );
}

#[test]
fn preserves_inline_lambdas_and_expands_a_nested_block_in_one_pass() {
    let source = b"x=lam{echo ok}; y=lam{ { echo nested } }\n";
    let formatted = format_source(source, Dialect::Plan9Port, true).unwrap();
    assert_eq!(
        formatted.bytes,
        b"x=lam{ echo ok }; y=lam{\n    {\n        echo nested\n    }\n}\n"
    );
    assert!(
        format_source(&formatted.bytes, Dialect::Plan9Port, true)
            .unwrap()
            .edits
            .is_empty()
    );
}

#[test]
fn preserves_literal_carriage_return_at_end_of_comment_in_mixed_layout() {
    let source = b"# x\r\r\necho   y\n";
    assert_stable_layout(source, b"# x\r\r\necho y\n");
}

#[test]
fn preserves_a_trailing_comment_after_consecutive_semicolons() {
    assert_stable_layout(
        b"fn f { echo a; ; # comment\n echo b\n}",
        b"fn f {\n    echo a; ; # comment\n    echo b\n}\n",
    );
}

#[test]
fn keeps_a_literal_backslash_separated_from_the_layout_newline() {
    assert_stable_layout(b"fn f { echo hi \\  \n }", b"fn f {\n    echo hi \\ \n}\n");
    assert_stable_layout(b"echo hi \\", b"echo hi \\");
}

fn assert_stable_layout(source: &[u8], expected: &[u8]) {
    let formatted = format_source(source, Dialect::Plan9Port, true).unwrap();
    assert_eq!(formatted.bytes, expected);
    let second = format_source(expected, Dialect::Plan9Port, true).unwrap();
    assert!(second.edits.is_empty());
}
