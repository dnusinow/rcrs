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
