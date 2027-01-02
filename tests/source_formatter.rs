mod common;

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
        fixture!("pipeline"),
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
fn indents_multiline_unbraced_control_bodies() {
    assert_stable_layout(
        b"fn f {\nfor (id in $ids)\nif (~ $id found)\n# body\nyield yes else\nyield no\necho sibling\nwhile (ready)\nif not\necho retry\nif (ready)\n{ echo braced }\necho done\n}",
        b"fn f {\n    for (id in $ids)\n        if (~ $id found)\n            # body\n            yield yes else\n            yield no\n    echo sibling\n    while (ready)\n        if not\n            echo retry\n    if (ready)\n    {\n        echo braced\n    }\n    echo done\n}\n",
    );
}

#[test]
fn expands_background_separated_statements_and_keeps_comments_attached() {
    assert_stable_layout(
        b"echo lam{ echo a & echo b }\nfn f { echo c & echo d & # keep\necho e }\necho lam{ echo f & }\n",
        b"echo lam{\n    echo a &\n    echo b\n}\nfn f {\n    echo c &\n    echo d & # keep\n    echo e\n}\necho lam{ echo f & }\n",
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

#[test]
fn wraps_at_display_columns() {
    for (word, columns) in [("x", 1), ("界", 2), ("e\u{301}", 1)] {
        let word = format!("{}{}", "x".repeat(83 - columns), word);
        let compact = format!("echo {word} | echo done\n");
        assert_stable_layout(compact.as_bytes(), compact.as_bytes());
        let long = format!("echo {word}x | echo done\n");
        let wrapped = format!("echo {word}x |\n    echo done\n");
        assert_stable_layout(long.as_bytes(), wrapped.as_bytes());
    }
}

#[test]
fn lays_out_vertical_collections_and_mixed_pipes() {
    assert_stable_layout(
        b":get x {{\n x : {{one,two}},y: false,\n}} |> cat >output | cat\n",
        b":get x {{\n    x: {{one, two}},\n    y: false,\n}} |> cat >output | cat\n",
    );
    assert_stable_layout(
        b":get x |>\ncat >output | cat\n",
        b":get x |>\n    cat >output |\n    cat\n",
    );
    assert_stable_layout(b"echo (one two three)\n", b"echo (one two three)\n");
}

#[test]
fn bundled_native_scripts_reach_a_fixed_point() {
    use std::{fs, path::Path};

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut paths = vec![root.join("examples/rcrc")];
    for folder in [
        "src/completion/catalog",
        "examples/menus",
        "examples/themes",
        "plugins/rcrs/skills/writing-rcrs/examples",
    ] {
        paths.extend(
            fs::read_dir(root.join(folder))
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| path.extension().is_some_and(|extension| extension == "rc")),
        );
    }
    paths.sort();
    let mut errors = Vec::new();
    for path in paths {
        let source = fs::read(&path).unwrap();
        for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
            let result = format_source(&source, dialect, true)
                .and_then(|first| format_source(&first.bytes, dialect, true));
            let name = path.strip_prefix(root).unwrap().display();
            match result {
                Ok(second) if second.edits.is_empty() => {}
                Ok(_) => errors.push(format!("{name} ({dialect:?} native): unstable layout")),
                Err(error) => errors.push(format!(
                    "{name} ({dialect:?} native) at {:?}: {}",
                    error.span, error.message
                )),
            }
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn trusted_formats_preserve_argv_stdout_status_and_redirects() {
    use std::fs;

    let root = std::env::temp_dir().join(format!("rcrs-formatter-effects-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let result = std::panic::catch_unwind(|| {
        let native = b"fn show { /usr/bin/printf '<%s>\\n' 'a b' '' '*' }; show | /bin/cat; /usr/bin/printf '%s' 'file contents' >artifact; exit 7\n";
        let classic = b"fn show { /usr/bin/printf '<%s>\\n' 'a b' '' '*' }; show |\n /bin/cat; /usr/bin/printf '%s' 'file contents' >artifact; exit 7\n";
        for (name, dialect, structured, source) in [
            (
                "native-plan9port",
                Dialect::Plan9Port,
                true,
                native.as_slice(),
            ),
            (
                "native-rakitzis",
                Dialect::Rakitzis,
                true,
                native.as_slice(),
            ),
            (
                "classic-plan9port",
                Dialect::Plan9Port,
                false,
                classic.as_slice(),
            ),
            (
                "classic-rakitzis",
                Dialect::Rakitzis,
                false,
                classic.as_slice(),
            ),
        ] {
            let formatted = format_source(source, dialect, structured).unwrap();
            assert!(!formatted.edits.is_empty(), "{name}");
            assert!(
                format_source(&formatted.bytes, dialect, structured)
                    .unwrap()
                    .edits
                    .is_empty(),
                "{name}"
            );

            for (suffix, script) in [("before", source), ("after", &formatted.bytes)] {
                let cwd = root.join(format!("{name}-{suffix}"));
                fs::create_dir(&cwd).unwrap();
                fs::write(cwd.join("script"), script).unwrap();
                let dialect_name = match dialect {
                    Dialect::Plan9Port => "plan9port",
                    Dialect::Rakitzis => "rakitzis",
                };
                let mut command = common::rcrs_command();
                command
                    .current_dir(&cwd)
                    .env("HOME", &cwd)
                    .env("XDG_CONFIG_HOME", &cwd)
                    .args(["--dialect", dialect_name]);
                if !structured {
                    command.arg("--rc-compat");
                }
                let output = command.arg("script").output().unwrap();
                assert_eq!(output.status.code(), Some(7), "{name}: {output:?}");
                assert_eq!(output.stdout, b"<a b>\n<>\n<*>\n", "{name}");
                assert!(output.stderr.is_empty(), "{name}: {output:?}");
                assert_eq!(
                    fs::read(cwd.join("artifact")).unwrap(),
                    b"file contents",
                    "{name}"
                );
            }
        }
    });
    fs::remove_dir_all(root).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[test]
fn wraps_nested_callbacks_and_keeps_comments_at_their_stages() {
    assert_stable_layout(
        b"run |> # trailing\n# stage comment\nnext |> finish\n",
        b"run |> # trailing\n    # stage comment\n    next |>\n    finish\n",
    );
    let word = "x".repeat(90);
    let source = format!("call lam{{:get x {{{{a:{{{{one,two}}}},b:'{word}',}}}}}}\n");
    let expected = format!(
        "call lam{{\n    :get x {{{{\n        a: {{{{one, two}}}},\n        b: '{word}',\n    }}}}\n}}\n"
    );
    assert_stable_layout(source.as_bytes(), expected.as_bytes());
}

#[test]
fn preserves_pending_here_documents_when_a_chain_would_wrap() {
    let word = "x".repeat(100);
    let source = format!("cat <<'ONE' <<TWO | echo   {word}\r\na\nONE\nb\nTWO\necho   end\n");
    let expected = format!("cat <<'ONE' <<TWO | echo {word}\r\na\nONE\nb\nTWO\necho end\n");
    assert_stable_layout(source.as_bytes(), expected.as_bytes());
}

#[test]
fn counts_invalid_bytes_as_single_display_columns() {
    let mut word = vec![b'x'; 82];
    word.push(0xff);
    let [compact, long, wrapped] = [
        b" | echo done\n".as_slice(),
        b"x | echo done\n",
        b"x |\n    echo done\n",
    ]
    .map(|tail| [b"echo ", word.as_slice(), tail].concat());
    assert_stable_layout(&compact, &compact);
    assert_stable_layout(&long, &wrapped);
}

#[test]
fn wraps_a_long_pipeline_before_a_multiline_stage() {
    let word = "x".repeat(96);
    let source = format!("echo {word} | cat | {{echo a; echo b}}\n");
    let expected =
        format!("echo {word} |\n    cat |\n    {{\n        echo a\n        echo b\n    }}\n");
    assert_stable_layout(source.as_bytes(), expected.as_bytes());
}

#[test]
fn normalizes_collection_punctuation_across_bare_newlines() {
    assert_stable_layout(b"echo {{\n:\n}}\n", b"echo {{\n    :\n}}\n");
    assert_stable_layout(b"echo {{a\n,b}}\n", b"echo {{\n    a,\n    b\n}}\n");
    assert_stable_layout(
        b"echo {{a\n:\nb,c:d}}\n",
        b"echo {{\n    a: b,\n    c: d\n}}\n",
    );
    assert_stable_layout(
        b"echo {{a: # keep \n b # trailing\n, c: \\\nd}}\n",
        b"echo {{\n    a: # keep \n    b # trailing\n    ,\n    c: \\\nd\n}}\n",
    );
}

#[test]
fn preserves_double_quoted_literal_bytes_and_concatenation() {
    let source = b"echo  pre\"one  two\"post  \"say \"\"yes\"\"\"\n";
    for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
        let formatted = format_source(source, dialect, true).unwrap();
        assert_eq!(
            formatted.bytes,
            b"echo pre\"one  two\"post \"say \"\"yes\"\"\"\n"
        );
        assert!(
            format_source(&formatted.bytes, dialect, true)
                .unwrap()
                .edits
                .is_empty()
        );
    }
}
